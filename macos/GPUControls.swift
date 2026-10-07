import AppKit
import CoreText

/// AppKit provides event routing, IME and accessibility, but never page pixels.
/// All geometry below is in this flipped view's local point coordinates.
final class GPUTextInput: NSView, NSTextInputClient {
    var nodeID: UInt64 = 0
    var inputType = "text"
    var multiple = false
    var readOnly = false { didSet { if readOnly { cancelComposition() }; refreshCaretActivity() } }
    var disabled = false {
        didSet {
            if disabled { cancelComposition(); if isFocused { window?.makeFirstResponder(nil) } }
            setAccessibilityEnabled(!disabled)
            refreshCaretActivity()
        }
    }
    var font: NSFont = .systemFont(ofSize: 16) { didSet { invalidateText() } }
    var style: PageTextStyle? {
        didSet {
            if let style { font = style.font }
            else { invalidateText() }
        }
    }
    /// The engine supplies border + padding insets. The default preserves the
    /// standalone responder's legacy geometry when no document style is used.
    var contentInsets = NSEdgeInsets(top: 2, left: 6, bottom: 2, right: 6) {
        didSet { invalidateText() }
    }
    var onChange: ((String) -> Bool)?
    var onEnter: ((String) -> Void)?
    var onInvalidate: (() -> Void)?
    var onReject: (() -> Void)?
    private var text = ""
    private var committed = ""
    private var selection = NSRange(location: 0, length: 0)
    private var anchor = 0
    private var marked = NSRange(location: NSNotFound, length: 0)
    private var compositionOriginal: EditState?
    private var cachedLine: CTLine?
    private var blink: Timer?
    private var observers: [NSObjectProtocol] = []
    private let edits = UndoManager()
    private var dispatchingChange = false
    private var textInputContext: NSTextInputContext?
    private(set) var horizontalOffset: CGFloat = 0
    private(set) var caretVisible = true

    private struct EditState {
        let text: String
        let selection: NSRange
    }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setAccessibilityElement(true)
        setAccessibilityRole(.textField)
        focusRingType = .none
        edits.groupsByEvent = false
        edits.levelsOfUndo = 64
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
    deinit {
        blink?.invalidate()
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
    }
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override var acceptsFirstResponder: Bool { !disabled }
    override var canBecomeKeyView: Bool { !disabled && !isHiddenOrHasHiddenAncestor && bounds.width > 0 && bounds.height > 0 }
    override var undoManager: UndoManager? { edits }
    override var inputContext: NSTextInputContext? {
        if textInputContext == nil { textInputContext = NSTextInputContext(client: self) }
        return textInputContext
    }
    override func draw(_ dirtyRect: NSRect) {} // Sole painter is wgpu.
    var isFocused: Bool { window?.firstResponder === self }
    var stringValue: String {
        get { committed }
        set { updateValue(newValue) }
    }
    /// The displayed string includes uncommitted IME text.
    var displayValue: String { text }
    var textLine: CTLine {
        if let cachedLine { return cachedLine }
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: style?.attributes(font: font) ?? [.font: font]))
        cachedLine = line
        return line
    }
    var textClipRect: NSRect {
        let left = min(bounds.width, max(0, contentInsets.left))
        let top = min(bounds.height, max(0, contentInsets.top))
        return NSRect(x: bounds.minX + left, y: bounds.minY + top,
                      width: max(0, bounds.width - left - max(0, contentInsets.right)),
                      height: max(0, bounds.height - top - max(0, contentInsets.bottom)))
    }
    var textOrigin: CGPoint {
        var ascent: CGFloat = 0
        var descent: CGFloat = 0
        _ = CTLineGetTypographicBounds(textLine, &ascent, &descent, nil)
        if ascent + descent == 0 { ascent = font.ascender; descent = -font.descender }
        let alignment = style?.singleLineOffset(line: textLine, width: max(1, textClipRect.width - 1)) ?? 0
        return CGPoint(x: textClipRect.minX + alignment - horizontalOffset,
                       y: textClipRect.minY + (textClipRect.height - ascent - descent) / 2 + ascent)
    }
    private var lineHeight: CGFloat { max(1, font.ascender - font.descender) }
    private var activeIndex: Int { selection.length > 0 && anchor == NSMaxRange(selection) ? selection.location : NSMaxRange(selection) }
    var caretRect: NSRect {
        let x = textOrigin.x + CTLineGetOffsetForStringIndex(textLine, activeIndex, nil)
        return NSRect(x: x, y: textOrigin.y - font.ascender, width: 1, height: lineHeight)
    }
    func selectionRects() -> [NSRect] { rangeRects(selection) }
    func markedRects() -> [NSRect] { hasMarkedText() ? rangeRects(marked) : [] }

    /// Each bidi run contributes its own selection interval. This also uses
    /// CoreText's ligature caret offsets rather than estimating character widths.
    private func rangeRects(_ range: NSRange) -> [NSRect] {
        guard range.location != NSNotFound, range.length > 0 else { return [] }
        var rectangles: [NSRect] = []
        for run in CTLineGetGlyphRuns(textLine) as! [CTRun] {
            let runRange = CTRunGetStringRange(run)
            let overlap = NSIntersectionRange(range, NSRange(location: runRange.location, length: runRange.length))
            guard overlap.length > 0 else { continue }
            let count = CTRunGetGlyphCount(run)
            var positions = [CGPoint](repeating: .zero, count: count)
            var advances = [CGSize](repeating: .zero, count: count)
            CTRunGetPositions(run, CFRange(location: 0, length: 0), &positions)
            CTRunGetAdvances(run, CFRange(location: 0, length: 0), &advances)
            let runMin = positions.map(\.x).min() ?? 0
            let runMax = zip(positions, advances).map { $0.x + $1.width }.max() ?? runMin
            func runOffset(_ index: Int) -> CGFloat {
                var secondary: CGFloat = 0
                let primary = CTLineGetOffsetForStringIndex(textLine, index, &secondary)
                if primary >= runMin - 0.01 && primary <= runMax + 0.01 { return primary }
                return min(runMax, max(runMin, secondary))
            }
            let start = runOffset(overlap.location)
            let end = runOffset(NSMaxRange(overlap))
            rectangles.append(NSRect(x: textOrigin.x + min(start, end), y: textOrigin.y - font.ascender,
                                     width: abs(end - start), height: lineHeight))
        }
        return rectangles
    }

    /// Model changes preserve focus/selection, and cannot clobber active IME.
    func updateValue(_ value: String) {
        guard !dispatchingChange, !hasMarkedText(), Self.valid(value), value != committed else { return }
        committed = value
        text = value
        selection = bounded(selection)
        anchor = min(anchor, text.utf16.count)
        edits.removeAllActions()
        invalidateText()
        NSAccessibility.post(element: self, notification: .valueChanged)
    }

    static func valid(_ value: String) -> Bool { !value.contains("\0") && value.utf8.count <= 8192 }
    private static func insertion(_ value: Any) -> String {
        let string = (value as? NSAttributedString)?.string ?? (value as? String) ?? ""
        return string.replacingOccurrences(of: "\r", with: "").replacingOccurrences(of: "\n", with: "")
    }
    private func bounded(_ range: NSRange) -> NSRange {
        let ns = text as NSString
        let start = min(range.location == NSNotFound ? selection.location : range.location, ns.length)
        let length = min(range.length, ns.length - start)
        if length == 0 {
            let boundary = start < ns.length ? ns.rangeOfComposedCharacterSequence(at: start).location : start
            return NSRange(location: boundary, length: 0)
        }
        return ns.rangeOfComposedCharacterSequences(for: NSRange(location: start, length: length))
    }
    private func changeSelection(_ range: NSRange, resetAnchor: Bool = true) {
        selection = bounded(range)
        if resetAnchor { anchor = selection.location }
        resetCaret()
        ensureCaretVisible()
        inputContext?.invalidateCharacterCoordinates()
        NSAccessibility.post(element: self, notification: .selectedTextChanged)
        onInvalidate?()
    }
    func setSelection(_ range: NSRange) { changeSelection(range) }
    private func invalidateText() {
        cachedLine = nil
        ensureCaretVisible()
        inputContext?.invalidateCharacterCoordinates()
        resetCaret()
        onInvalidate?()
    }
    private func ensureCaretVisible() {
        let width = max(1, textClipRect.width - 1)
        let x = CTLineGetOffsetForStringIndex(textLine, activeIndex, nil)
        if x - horizontalOffset > width { horizontalOffset = x - width }
        if x - horizontalOffset < 0 { horizontalOffset = x }
        let lineWidth = CGFloat(CTLineGetTypographicBounds(textLine, nil, nil, nil))
        horizontalOffset = max(0, min(horizontalOffset, max(0, lineWidth - width)))
    }
    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        ensureCaretVisible()
        inputContext?.invalidateCharacterCoordinates()
        onInvalidate?()
    }

    private func registerUndo(_ state: EditState) {
        if !edits.isUndoing && !edits.isRedoing { edits.beginUndoGrouping() }
        edits.registerUndo(withTarget: self) { target in target.restore(state) }
        if !edits.isUndoing && !edits.isRedoing { edits.endUndoGrouping() }
    }
    private func restore(_ state: EditState) {
        guard !disabled, !readOnly else { return }
        let old = EditState(text: committed, selection: selection)
        _ = accept(state.text, selection: state.selection, before: old)
    }
    private func notifyChange(_ value: String) -> Bool {
        dispatchingChange = true
        defer { dispatchingChange = false }
        return onChange?(value) != false
    }
    @discardableResult private func accept(_ candidate: String, selection newSelection: NSRange, before: EditState) -> Bool {
        let candidate = sanitizedInputValue(candidate, type: inputType, multiple: multiple)
        guard !disabled, !readOnly else { return false }
        guard Self.valid(candidate), notifyChange(candidate) else { onReject?(); return false }
        if before.text != candidate { registerUndo(before) }
        text = candidate; committed = candidate
        marked = NSRange(location: NSNotFound, length: 0); compositionOriginal = nil
        selection = bounded(newSelection); anchor = selection.location
        invalidateText()
        NSAccessibility.post(element: self, notification: .valueChanged)
        NSAccessibility.post(element: self, notification: .selectedTextChanged)
        return true
    }
    private func replace(_ replacement: String, range: NSRange) {
        guard !disabled, !readOnly else { return }
        let range = bounded(range)
        let before = compositionOriginal ?? EditState(text: committed, selection: selection)
        let candidate = (text as NSString).replacingCharacters(in: range, with: replacement)
        let newSelection = NSRange(location: range.location + replacement.utf16.count, length: 0)
        if !accept(candidate, selection: newSelection, before: before), hasMarkedText() { cancelComposition() }
    }

    // MARK: NSTextInputClient
    func hasMarkedText() -> Bool { marked.location != NSNotFound }
    func markedRange() -> NSRange { marked }
    func selectedRange() -> NSRange { selection }
    func validAttributesForMarkedText() -> [NSAttributedString.Key] { [.underlineStyle, .markedClauseSegment] }
    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? {
        guard range.location != NSNotFound, range.location <= text.utf16.count else { return nil }
        let actual = bounded(range)
        actualRange?.pointee = actual
        return NSAttributedString(string: (text as NSString).substring(with: actual), attributes: style?.attributes(font: font) ?? [.font: font])
    }
    func insertText(_ string: Any, replacementRange: NSRange) {
        let target = replacementRange.location != NSNotFound ? replacementRange : (hasMarkedText() ? marked : selection)
        replace(Self.insertion(string), range: target)
    }
    func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        guard !disabled, !readOnly else { return }
        let inserted = Self.insertion(string)
        let target = bounded(replacementRange.location != NSNotFound ? replacementRange : (hasMarkedText() ? marked : selection))
        let candidate = (text as NSString).replacingCharacters(in: target, with: inserted)
        guard Self.valid(candidate) else { onReject?(); return }
        if compositionOriginal == nil { compositionOriginal = EditState(text: committed, selection: selection) }
        text = candidate
        marked = NSRange(location: target.location, length: inserted.utf16.count)
        let localStart = min(selectedRange.location == NSNotFound ? 0 : selectedRange.location, inserted.utf16.count)
        selection = bounded(NSRange(location: target.location + localStart, length: min(selectedRange.length, inserted.utf16.count - localStart)))
        anchor = selection.location
        invalidateText()
    }
    func unmarkText() {
        guard let before = compositionOriginal else { return }
        if !accept(text, selection: selection, before: before) { cancelComposition() }
    }
    private func cancelComposition() {
        guard let original = compositionOriginal else { return }
        text = original.text; committed = original.text; selection = original.selection
        marked = NSRange(location: NSNotFound, length: 0); compositionOriginal = nil
        anchor = selection.location
        invalidateText()
    }
    func characterIndex(for point: NSPoint) -> Int {
        guard let window else { return selection.location }
        return index(at: convert(window.convertPoint(fromScreen: point), from: nil))
    }
    private func index(at point: NSPoint) -> Int {
        let index = CTLineGetStringIndexForPosition(textLine, CGPoint(x: point.x - textOrigin.x, y: 0))
        if index == kCFNotFound { return point.x < textOrigin.x ? 0 : text.utf16.count }
        return bounded(NSRange(location: index, length: 0)).location
    }
    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        let actual = bounded(range)
        actualRange?.pointee = actual
        let rect: NSRect
        if let first = rangeRects(actual).first { rect = first }
        else {
            let x = textOrigin.x + CTLineGetOffsetForStringIndex(textLine, actual.location, nil)
            rect = NSRect(x: x, y: textOrigin.y - font.ascender, width: 1, height: lineHeight)
        }
        return window?.convertToScreen(convert(rect, to: nil)) ?? .zero
    }
    override func doCommand(by selector: Selector) {
        if responds(to: selector) { perform(selector, with: nil) }
    }
    override func keyDown(with event: NSEvent) { interpretKeyEvents([event]) }
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard isFocused, event.modifierFlags.contains(.command), let key = event.charactersIgnoringModifiers?.lowercased() else { return false }
        switch key {
        case "a": selectAll(nil)
        case "c": copy(nil)
        case "x": cut(nil)
        case "v": paste(nil)
        case "z": event.modifierFlags.contains(.shift) ? redo(nil) : undo(nil)
        default: return false
        }
        return true
    }
    override func insertNewline(_ sender: Any?) { unmarkText(); onEnter?(committed) }
    override func insertTab(_ sender: Any?) { unmarkText(); window?.selectNextKeyView(self) }
    override func insertBacktab(_ sender: Any?) { unmarkText(); window?.selectPreviousKeyView(self) }
    override func cancelOperation(_ sender: Any?) {
        if hasMarkedText() { cancelComposition(); inputContext?.discardMarkedText() }
    }
    override func selectAll(_ sender: Any?) { changeSelection(NSRange(location: 0, length: text.utf16.count)) }
    @objc func copy(_ sender: Any?) { copySelection(to: .general) }
    @objc func cut(_ sender: Any?) {
        guard !disabled, !readOnly, selection.length > 0 else { return }
        copySelection(to: .general)
        replace("", range: selection)
    }
    @objc func paste(_ sender: Any?) { paste(from: .general) }
    @objc func undo(_ sender: Any?) { cancelComposition(); edits.undo() }
    @objc func redo(_ sender: Any?) { cancelComposition(); edits.redo() }
    private func copySelection(to pasteboard: NSPasteboard) {
        guard selection.length > 0 else { return }
        pasteboard.clearContents()
        pasteboard.setString((text as NSString).substring(with: selection), forType: .string)
    }
    private func paste(from pasteboard: NSPasteboard) {
        if let value = pasteboard.string(forType: .string) { insertText(value, replacementRange: NSRange(location: NSNotFound, length: 0)) }
    }
    override func deleteBackward(_ sender: Any?) {
        if selection.length > 0 { replace("", range: selection) }
        else if selection.location > 0 { replace("", range: (text as NSString).rangeOfComposedCharacterSequence(at: selection.location - 1)) }
    }
    override func deleteForward(_ sender: Any?) {
        if selection.length > 0 { replace("", range: selection) }
        else if selection.location < text.utf16.count { replace("", range: (text as NSString).rangeOfComposedCharacterSequence(at: selection.location)) }
    }
    override func deleteWordBackward(_ sender: Any?) {
        if selection.length > 0 { replace("", range: selection); return }
        let start = wordBoundary(selection.location, direction: -1)
        replace("", range: NSRange(location: start, length: selection.location - start))
    }
    override func deleteWordForward(_ sender: Any?) {
        if selection.length > 0 { replace("", range: selection); return }
        let end = wordBoundary(selection.location, direction: 1)
        replace("", range: NSRange(location: selection.location, length: end - selection.location))
    }
    override func deleteToBeginningOfLine(_ sender: Any?) {
        replace("", range: NSRange(location: 0, length: NSMaxRange(selection)))
    }
    override func deleteToEndOfLine(_ sender: Any?) {
        replace("", range: NSRange(location: selection.location, length: text.utf16.count - selection.location))
    }
    private func wordBoundary(_ start: Int, direction: Int) -> Int {
        let ns = text as NSString
        var index = start
        var crossedWord = false
        while direction < 0 ? index > 0 : index < ns.length {
            let range = ns.rangeOfComposedCharacterSequence(at: direction < 0 ? index - 1 : index)
            let isWord = ns.substring(with: range).unicodeScalars.contains { CharacterSet.alphanumerics.contains($0) || $0 == "_" }
            if crossedWord && !isWord { break }
            crossedWord = crossedWord || isWord
            index = direction < 0 ? range.location : NSMaxRange(range)
        }
        return index
    }
    private func visualDestination(from current: Int, direction: Int) -> Int {
        let currentX = CTLineGetOffsetForStringIndex(textLine, current, nil)
        let ns = text as NSString
        var best = current
        var distance = CGFloat.infinity
        var candidate = 0
        while candidate <= ns.length {
            let x = CTLineGetOffsetForStringIndex(textLine, candidate, nil)
            let delta = (x - currentX) * CGFloat(direction)
            if delta > 0.01 && delta < distance { best = candidate; distance = delta }
            if candidate == ns.length { break }
            candidate = NSMaxRange(ns.rangeOfComposedCharacterSequence(at: candidate))
        }
        return best
    }
    private func move(_ direction: Int, extending: Bool, word: Bool = false, edge: Bool = false, visual: Bool = true) {
        unmarkText()
        let active = activeIndex
        var destination = active
        if edge { destination = direction < 0 ? 0 : text.utf16.count }
        else if !extending && selection.length > 0 && !word {
            let start = CTLineGetOffsetForStringIndex(textLine, selection.location, nil)
            let end = CTLineGetOffsetForStringIndex(textLine, NSMaxRange(selection), nil)
            destination = (direction < 0) == (start < end) ? selection.location : NSMaxRange(selection)
        }
        else if word { destination = wordBoundary(active, direction: direction) }
        else if visual { destination = visualDestination(from: active, direction: direction) }
        else if direction < 0 && active > 0 { destination = (text as NSString).rangeOfComposedCharacterSequence(at: active - 1).location }
        else if direction > 0 && active < text.utf16.count { destination = NSMaxRange((text as NSString).rangeOfComposedCharacterSequence(at: active)) }
        if extending {
            changeSelection(NSRange(location: min(anchor, destination), length: abs(destination - anchor)), resetAnchor: false)
        } else { changeSelection(NSRange(location: destination, length: 0)) }
    }
    override func moveLeft(_ sender: Any?) { move(-1, extending: false) }
    override func moveRight(_ sender: Any?) { move(1, extending: false) }
    override func moveLeftAndModifySelection(_ sender: Any?) { move(-1, extending: true) }
    override func moveRightAndModifySelection(_ sender: Any?) { move(1, extending: true) }
    override func moveBackward(_ sender: Any?) { move(-1, extending: false, visual: false) }
    override func moveForward(_ sender: Any?) { move(1, extending: false, visual: false) }
    override func moveBackwardAndModifySelection(_ sender: Any?) { move(-1, extending: true, visual: false) }
    override func moveForwardAndModifySelection(_ sender: Any?) { move(1, extending: true, visual: false) }
    override func moveWordLeft(_ sender: Any?) { move(-1, extending: false, word: true) }
    override func moveWordRight(_ sender: Any?) { move(1, extending: false, word: true) }
    override func moveWordLeftAndModifySelection(_ sender: Any?) { move(-1, extending: true, word: true) }
    override func moveWordRightAndModifySelection(_ sender: Any?) { move(1, extending: true, word: true) }
    override func moveToBeginningOfLine(_ sender: Any?) { move(-1, extending: false, edge: true) }
    override func moveToEndOfLine(_ sender: Any?) { move(1, extending: false, edge: true) }
    override func moveToBeginningOfLineAndModifySelection(_ sender: Any?) { move(-1, extending: true, edge: true) }
    override func moveToEndOfLineAndModifySelection(_ sender: Any?) { move(1, extending: true, edge: true) }
    override func moveToBeginningOfDocument(_ sender: Any?) { moveToBeginningOfLine(sender) }
    override func moveToEndOfDocument(_ sender: Any?) { moveToEndOfLine(sender) }
    override func moveToBeginningOfDocumentAndModifySelection(_ sender: Any?) { moveToBeginningOfLineAndModifySelection(sender) }
    override func moveToEndOfDocumentAndModifySelection(_ sender: Any?) { moveToEndOfLineAndModifySelection(sender) }

    override func mouseDown(with event: NSEvent) {
        guard !disabled else { return }
        window?.makeFirstResponder(self)
        unmarkText()
        let clicked = index(at: convert(event.locationInWindow, from: nil))
        if event.clickCount >= 3 { selectAll(nil) }
        else if event.clickCount == 2 {
            let start = wordBoundary(clicked, direction: -1)
            let end = wordBoundary(clicked, direction: 1)
            changeSelection(NSRange(location: start, length: end - start))
        } else if event.modifierFlags.contains(.shift) {
            changeSelection(NSRange(location: min(anchor, clicked), length: abs(clicked - anchor)), resetAnchor: false)
        } else { changeSelection(NSRange(location: clicked, length: 0)) }
    }
    override func mouseDragged(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        if point.x < textClipRect.minX { horizontalOffset = max(0, horizontalOffset - 12) }
        if point.x > textClipRect.maxX { horizontalOffset += 12 }
        let current = index(at: point)
        changeSelection(NSRange(location: min(anchor, current), length: abs(current - anchor)), resetAnchor: false)
    }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .iBeam) }
    override func becomeFirstResponder() -> Bool {
        guard !disabled else { return false }
        scrollToVisible(bounds)
        resetCaret(); onInvalidate?()
        // AppKit sets window.firstResponder after this method returns.
        DispatchQueue.main.async { [weak self] in self?.refreshCaretActivity() }
        return true
    }
    override func resignFirstResponder() -> Bool {
        unmarkText(); blink?.invalidate(); blink = nil; caretVisible = false; onInvalidate?()
        return true
    }
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        observers.removeAll()
        if let window {
            for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification, NSWindow.didMiniaturizeNotification,
                         NSWindow.didDeminiaturizeNotification, NSWindow.didChangeOcclusionStateNotification] {
                observers.append(NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in self?.refreshCaretActivity() })
            }
            observers.append(NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
                self?.refreshCaretActivity(); self?.inputContext?.invalidateCharacterCoordinates()
            })
        }
        refreshCaretActivity()
    }
    private func resetCaret() { caretVisible = true; blink?.invalidate(); blink = nil; refreshCaretActivity() }
    /// Call after clipping/visibility changes; no timer exists for an idle page.
    func refreshCaretActivity() {
        let active = !disabled && !readOnly && isFocused && selection.length == 0 && window?.isKeyWindow == true && window?.isMiniaturized == false
            && !isHiddenOrHasHiddenAncestor && !visibleRect.intersection(textClipRect).isEmpty
            && window?.occlusionState.contains(.visible) == true
        if !active {
            let changed = caretVisible
            blink?.invalidate(); blink = nil; caretVisible = false
            if changed { onInvalidate?() }
            return
        }
        if blink == nil {
            caretVisible = true
            let timer = Timer(timeInterval: 0.55, repeats: true) { [weak self] _ in
                guard let self else { return }
                self.caretVisible.toggle(); self.onInvalidate?()
            }
            blink = timer
            RunLoop.main.add(timer, forMode: .common)
        }
    }
    func shutdown() {
        blink?.invalidate(); blink = nil
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        observers.removeAll(); edits.removeAllActions()
        textInputContext?.discardMarkedText(); textInputContext = nil
        onChange = nil; onEnter = nil; onInvalidate = nil; onReject = nil
    }

    override func accessibilityValue() -> Any? { text }
    override func setAccessibilityValue(_ value: Any?) {
        guard let value = value as? String else { return }
        replace(value, range: NSRange(location: 0, length: text.utf16.count))
    }
    override func accessibilitySelectedText() -> String? { (text as NSString).substring(with: selection) }
    override func accessibilitySelectedTextRange() -> NSRange { selection }
    override func setAccessibilitySelectedTextRange(_ range: NSRange) { changeSelection(range) }
    override func accessibilityNumberOfCharacters() -> Int { text.utf16.count }
    override func accessibilityInsertionPointLineNumber() -> Int { 0 }
    override func accessibilityRange(forLine line: Int) -> NSRange { line == 0 ? NSRange(location: 0, length: text.utf16.count) : NSRange(location: NSNotFound, length: 0) }
    override func accessibilityLine(for index: Int) -> Int { index <= text.utf16.count ? 0 : NSNotFound }
    override func accessibilityVisibleCharacterRange() -> NSRange {
        let start = index(at: NSPoint(x: textClipRect.minX, y: 0))
        let end = index(at: NSPoint(x: textClipRect.maxX, y: 0))
        return NSRange(location: min(start, end), length: abs(end - start))
    }
    override func accessibilityFrame(for range: NSRange) -> NSRect { firstRect(forCharacterRange: range, actualRange: nil) }
    override func accessibilityString(for range: NSRange) -> String? { attributedSubstring(forProposedRange: range, actualRange: nil)?.string }
    /// Uses a private pasteboard; never overwrites the user's clipboard.
    static func runSemanticChecks() -> [[String: Any]] {
        let input = GPUTextInput(frame: NSRect(x: 0, y: 0, width: 120, height: 32))
        var results: [[String: Any]] = []
        var changes: [String] = []
        input.onChange = { changes.append($0); return true }
        func check(_ name: String, _ value: Bool) { results.append(["name": name, "passed": value]) }
        let unspecified = NSRange(location: NSNotFound, length: 0)
        input.updateValue("A👨‍👩‍👧‍👦e\u{301}Z")
        input.moveToEndOfLine(nil); input.deleteBackward(nil); input.deleteBackward(nil)
        check("gpu_input_composed_delete", input.stringValue == "A👨‍👩‍👧‍👦")
        input.deleteBackward(nil)
        check("gpu_input_emoji_cluster_delete", input.stringValue == "A")
        input.undo(nil)
        check("gpu_input_undo", input.stringValue == "A👨‍👩‍👧‍👦")
        input.redo(nil)
        check("gpu_input_redo", input.stringValue == "A")
        input.selectAll(nil)
        input.setMarkedText("に", selectedRange: NSRange(location: 1, length: 0), replacementRange: unspecified)
        input.updateValue("ignored")
        check("gpu_input_marked_preserves_model", input.stringValue == "A" && input.displayValue == "に" && input.hasMarkedText())
        input.insertText("日本", replacementRange: unspecified)
        check("gpu_input_marked_commit", input.stringValue == "日本" && !input.hasMarkedText())
        input.undo(nil)
        check("gpu_input_composition_single_undo", input.stringValue == "A")
        input.redo(nil)
        input.setMarkedText("語", selectedRange: NSRange(location: 1, length: 0), replacementRange: unspecified)
        input.cancelOperation(nil)
        check("gpu_input_marked_cancel", input.stringValue == "日本" && input.displayValue == "日本")
        input.selectAll(nil)
        let before = changes.count
        input.insertText(String(repeating: "é", count: 4097), replacementRange: unspecified)
        input.insertText("bad\0input", replacementRange: unspecified)
        check("gpu_input_atomic_utf8_and_nul_limits", input.stringValue == "日本" && changes.count == before)
        input.onChange = { _ in false }
        input.insertText("denied", replacementRange: unspecified)
        check("gpu_input_host_rejection_is_atomic", input.stringValue == "日本")
        input.onChange = { changes.append($0); return true }
        let board = NSPasteboard(name: NSPasteboard.Name("Mantle.input-test.\(UUID().uuidString)"))
        input.copySelection(to: board)
        input.updateValue(""); input.paste(from: board)
        check("gpu_input_private_clipboard", input.stringValue == "日本")
        board.releaseGlobally()
        input.updateValue("abc def")
        input.moveToEndOfLine(nil); input.moveWordLeftAndModifySelection(nil)
        check("gpu_input_word_selection", input.accessibilitySelectedText() == "def")
        input.updateValue("ab")
        check("gpu_input_model_selection_clamped", NSMaxRange(input.selectedRange()) <= 2)
        input.moveToEndOfLine(nil); input.moveLeftAndModifySelection(nil); input.moveLeftAndModifySelection(nil)
        check("gpu_input_shift_anchor", input.selectedRange() == NSRange(location: 0, length: 2))
        input.moveRightAndModifySelection(nil)
        check("gpu_input_shift_reverses", input.accessibilitySelectedText() == "b")
        input.updateValue("אבגד"); input.setSelection(NSRange(location: 0, length: 0))
        let rightX = input.caretRect.minX
        input.moveLeft(nil)
        check("gpu_input_rtl_visual_left", input.caretRect.minX < rightX && input.selectedRange().location > 0)
        input.updateValue("e\u{301}👩🏽‍💻z"); input.setSelection(NSRange(location: 1, length: 1))
        check("gpu_input_utf16_selection_cluster_safe", input.selectedRange() == NSRange(location: 0, length: 2))
        input.updateValue("old"); input.selectAll(nil)
        input.onChange = { candidate in input.updateValue(candidate); return true }
        input.insertText("new", replacementRange: unspecified); input.undo(nil); input.redo(nil)
        check("gpu_input_reentrant_model_undo", input.stringValue == "new")
        input.onChange = { changes.append($0); return true }
        input.updateValue(""); input.insertText(String(repeating: "é", count: 4096), replacementRange: unspecified)
        check("gpu_input_exact_utf8_limit", input.stringValue.utf8.count == 8192)
        input.updateValue("same"); input.moveToEndOfLine(nil)
        let eventsBeforeMark = changes.count
        input.setMarkedText("x", selectedRange: NSRange(location: 1, length: 0), replacementRange: unspecified)
        input.onChange = { _ in false }; input.unmarkText()
        check("gpu_input_rejected_composition_restores", input.stringValue == "same" && input.displayValue == "same" && changes.count == eventsBeforeMark && !input.hasMarkedText())
        input.onChange = { changes.append($0); return true }
        input.selectAll(nil)
        input.insertText("a\nb\tc", replacementRange: unspecified)
        check("gpu_input_single_line_paste", input.stringValue == "ab\tc")
        input.inputType = "email"; input.multiple = true; input.selectAll(nil)
        input.insertText("  a@b.test , c@d.test  ", replacementRange: unspecified)
        check("gpu_input_email_list_sanitized", input.stringValue == "a@b.test,c@d.test" && changes.last == input.stringValue)
        input.inputType = "text"; input.updateValue(" old "); input.selectAll(nil)
        input.insertText("new", replacementRange: unspecified); input.inputType = "email"; input.undo(nil)
        check("gpu_input_undo_after_type_change_sanitized", input.stringValue == "old" && changes.last == "old")
        input.redo(nil)
        check("gpu_input_redo_after_type_change", input.stringValue == "new")
        input.updateValue("a@b.test,c@d.test")
        input.readOnly = true; input.selectAll(nil); input.insertText("blocked", replacementRange: unspecified)
        input.setMarkedText("blocked", selectedRange: NSRange(location: 0, length: 0), replacementRange: unspecified)
        check("gpu_input_readonly_selectable_not_editable", input.accessibilitySelectedText() == "a@b.test,c@d.test" && !input.hasMarkedText())
        input.readOnly = false; input.disabled = true; input.insertText("blocked", replacementRange: unspecified)
        check("gpu_input_disabled_not_focusable_or_editable", !input.acceptsFirstResponder && !input.canBecomeKeyView && input.stringValue == "a@b.test,c@d.test")
        input.disabled = false; input.inputType = "text"; input.multiple = false
        input.updateValue(String(repeating: "W", count: 40)); input.moveToEndOfLine(nil)
        check("gpu_input_horizontal_scroll", input.horizontalOffset > 0 && input.caretRect.minX <= input.textClipRect.maxX)
        input.setFrameSize(NSSize(width: 80, height: 32))
        check("gpu_input_resize_keeps_caret_visible", input.caretRect.minX >= input.textClipRect.minX && input.caretRect.minX <= input.textClipRect.maxX)
        let window = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 200, height: 100), styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: 200, height: 100))
        let document = GPUActionControl(frame: NSRect(x: 0, y: 0, width: 200, height: 1000))
        scroll.documentView = document; window.contentView = scroll
        document.addSubview(input); input.frame.origin = NSPoint(x: 10, y: 60)
        let first = input.firstRect(forCharacterRange: input.selectedRange(), actualRange: nil)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: 30))
        let second = input.firstRect(forCharacterRange: input.selectedRange(), actualRange: nil)
        check("gpu_input_ime_rect_tracks_scroll", abs(second.minY - first.minY - 30) < 0.01)
        let midpoint = NSPoint(x: second.midX, y: second.midY)
        check("gpu_input_screen_character_hit_test", input.characterIndex(for: midpoint) == input.selectedRange().location)
        input.removeFromSuperview(); window.close()
        input.shutdown()
        check("gpu_input_idle_has_no_timer", input.blink == nil)
        let checkbox = GPUActionControl(frame: NSRect(x: 0, y: 0, width: 20, height: 20))
        checkbox.isCheckbox = true
        checkbox.setAccessibilityRole(.checkBox)
        checkbox.onActivate = { [weak checkbox] in checkbox?.checked.toggle() }
        let down = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
            windowNumber: 0, context: nil, characters: " ", charactersIgnoringModifiers: " ", isARepeat: false, keyCode: 49)!
        let up = NSEvent.keyEvent(with: .keyUp, location: .zero, modifierFlags: [], timestamp: 0,
            windowNumber: 0, context: nil, characters: " ", charactersIgnoringModifiers: " ", isARepeat: false, keyCode: 49)!
        checkbox.keyDown(with: down)
        check("gpu_checkbox_space_waits_for_release", checkbox.isPressed && !checkbox.checked)
        checkbox.keyUp(with: up)
        check("gpu_checkbox_space_and_accessibility_value", checkbox.checked && !checkbox.isPressed
            && (checkbox.accessibilityValue() as? NSNumber)?.boolValue == true)
        _ = checkbox.accessibilityPerformPress()
        check("gpu_checkbox_accessibility_activation", !checkbox.checked)
        return results
    }
}

/// Nonpainting button/link responder. The owner submits its visuals to wgpu.
final class GPUActionControl: NSView {
    var disabled = false { didSet { setAccessibilityEnabled(!disabled); if disabled { isPressed = false } } }
    var nodeID: UInt64 = 0
    var title = ""
    var font: NSFont = .systemFont(ofSize: 16)
    var isCheckbox = false
    var checked = false {
        didSet {
            if checked != oldValue { NSAccessibility.post(element: self, notification: .valueChanged) }
        }
    }
    var onActivate: (() -> Void)?
    var onActivateAt: ((CGPoint) -> Void)?
    var onInvalidate: (() -> Void)?
    private(set) var isPressed = false
    private var trackingClick = false
    var isFocused: Bool { window?.firstResponder === self }
    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setAccessibilityElement(true); setAccessibilityRole(.button); focusRingType = .none
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override var acceptsFirstResponder: Bool { !disabled }
    override var canBecomeKeyView: Bool { !disabled && !isHiddenOrHasHiddenAncestor && bounds.width > 0 && bounds.height > 0 }
    override func draw(_ dirtyRect: NSRect) {}
    override func mouseDown(with event: NSEvent) { guard !disabled else { return }; window?.makeFirstResponder(self); trackingClick = true; isPressed = true; onInvalidate?() }
    override func mouseDragged(with event: NSEvent) { isPressed = bounds.contains(convert(event.locationInWindow, from: nil)); onInvalidate?() }
    override func mouseUp(with event: NSEvent) {
        let activate = !disabled && trackingClick && bounds.contains(convert(event.locationInWindow, from: nil))
        trackingClick = false; isPressed = false; onInvalidate?()
        if activate {
            if let onActivateAt { onActivateAt(convert(event.locationInWindow, from: nil)) }
            else { onActivate?() }
        }
    }
    func performClick(_ sender: Any?) { if !disabled { onActivate?() } }
    override func keyDown(with event: NSEvent) {
        guard !disabled else { return }
        if event.charactersIgnoringModifiers == " " { isPressed = true; onInvalidate?() }
        else if event.keyCode == 36 || event.keyCode == 76 { onActivate?() }
        else if event.keyCode == 48 {
            if event.modifierFlags.contains(.shift) { window?.selectPreviousKeyView(self) }
            else { window?.selectNextKeyView(self) }
        } else { super.keyDown(with: event) }
    }
    override func keyUp(with event: NSEvent) {
        guard !disabled else { return }
        if event.charactersIgnoringModifiers == " " && isPressed { isPressed = false; onInvalidate?(); onActivate?() }
        else { super.keyUp(with: event) }
    }
    override func becomeFirstResponder() -> Bool { guard !disabled else { return false }; scrollToVisible(bounds); onInvalidate?(); return true }
    override func resignFirstResponder() -> Bool { isPressed = false; onInvalidate?(); return true }
    override func accessibilityPerformPress() -> Bool { guard !disabled else { return false }; onActivate?(); return true }
    override func accessibilityValue() -> Any? { isCheckbox ? NSNumber(value: checked) : nil }
    override func resetCursorRects() { addCursorRect(bounds, cursor: .pointingHand) }
}
