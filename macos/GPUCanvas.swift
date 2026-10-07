import AppKit
import CoreText
import QuartzCore

struct GPUImageTile {
    let id: UInt64
    let region: CGRect
    let uv: CGRect
}

private final class ControlClip: NSView {
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {}
}

final class Canvas: NSView {
    weak var browser: Browser?
    private(set) var scene: Scene?
    private(set) var images: [String: [GPUImageTile]] = [:]
    private(set) var controls: [UInt64: NSView] = [:]
    private var wrappers: [UInt64: ControlClip] = [:]
    private var itemsByID: [UInt64: PaintItem] = [:]
    private var actionTextRects: [UInt64: CGRect] = [:]
    private let surface = GPUView(frame: .zero)
    private var renderer: GPURenderer?
    private var glyphs: GPUTextCache?
    private var scheduled = false
    private var animationOnlyInvalidation = false
    private var observedUnchangedSkips = 0
    private let offscreenTest = CommandLine.arguments.contains("--offscreen-test") || CommandLine.arguments.contains("--offscreen")
    private(set) var lastError: String?
    private var observers: [NSObjectProtocol] = []
    private var animationTimer: Timer?
    private var animationElapsed = 0.0
    private var animationSeconds: Double { spatialAnimationTime(animationElapsed) }
    private var animationStamp: Double?
    override var isFlipped: Bool { true }
    override func draw(_ dirtyRect: NSRect) {}
    override init(frame: NSRect) {
        super.init(frame: frame)
        addSubview(surface)
        surface.onInvalidate = { [weak self] in self?.invalidate() }
        for name in [NSWindow.didChangeOcclusionStateNotification, NSWindow.didChangeBackingPropertiesNotification, NSWindow.didExposeNotification, NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] notification in
                guard let self, notification.object as? NSWindow === self.window else { return }
                self.invalidate()
            })
        }
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
    deinit {
        animationTimer?.invalidate()
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        glyphs = nil
        renderer = nil // The retained surface/layer is released after the renderer.
    }
    func clear() {
        suspendAnimation(); animationElapsed = 0
        window?.makeFirstResponder(nil)
        for input in controls.values.compactMap({ $0 as? GPUTextInput }) { input.shutdown() }
        controls.removeAll()
        for wrapper in wrappers.values { wrapper.removeFromSuperview() }
        wrappers.removeAll(); itemsByID.removeAll(); actionTextRects.removeAll()
        for tile in images.values.flatMap({ $0 }) { renderer?.remove(id: tile.id) }
        images.removeAll(); glyphs?.reset(); scene = nil; lastError = nil
        setAccessibilityChildren([])
        invalidate()
    }
    private func prepareRenderer() throws -> GPURenderer {
        if let renderer { return renderer }
        let created = try GPURenderer(layer: offscreenTest ? nil : surface.metalLayer)
        renderer = created
        glyphs = GPUTextCache(renderer: created)
        return created
    }
    func installImage(_ image: CGImage, url: String) throws {
        let renderer = try prepareRenderer()
        let width = image.width, height = image.height
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        let okay = bytes.withUnsafeMutableBytes { storage -> Bool in
            guard let context = CGContext(data: storage.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard okay else { throw GPUFailure(message: "Could not decode PNG pixels") }
        for index in stride(from: 0, to: bytes.count, by: 4) {
            let alpha = Int(bytes[index + 3])
            if alpha > 0 && alpha < 255 {
                for channel in 0..<3 { bytes[index + channel] = UInt8(min(255, (Int(bytes[index + channel]) * 255 + alpha / 2) / alpha)) }
            }
        }
        // Pixel admission is independent of aspect ratio. Tile skinny PNGs that
        // exceed the GPU texture side limit; one-pixel gutters preserve filtering.
        var tiles: [GPUImageTile] = []
        do {
            for y in stride(from: 0, to: height, by: 8190) {
                for x in stride(from: 0, to: width, by: 8190) {
                    let right = min(width, x + 8190), bottom = min(height, y + 8190)
                    let leftSample = max(0, x - 1), topSample = max(0, y - 1)
                    let sampleWidth = min(width, right + 1) - leftSample
                    let sampleHeight = min(height, bottom + 1) - topSample
                    var pixels = [UInt8](); pixels.reserveCapacity(sampleWidth * sampleHeight * 4)
                    for row in topSample..<(topSample + sampleHeight) {
                        let start = (row * width + leftSample) * 4
                        pixels.append(contentsOf: bytes[start..<(start + sampleWidth * 4)])
                    }
                    let id = renderer.allocateTextureID()
                    try renderer.upload(id: id, width: sampleWidth, height: sampleHeight, kind: 2, bytes: pixels)
                    tiles.append(GPUImageTile(id: id,
                        region: CGRect(x: Double(x) / Double(width), y: Double(y) / Double(height), width: Double(right - x) / Double(width), height: Double(bottom - y) / Double(height)),
                        uv: CGRect(x: Double(x - leftSample) / Double(sampleWidth), y: Double(y - topSample) / Double(sampleHeight), width: Double(right - x) / Double(sampleWidth), height: Double(bottom - y) / Double(sampleHeight))))
                }
            }
        } catch {
            for tile in tiles { renderer.remove(id: tile.id) }
            throw error
        }
        if let previous = images.updateValue(tiles, forKey: url) {
            for tile in previous { renderer.remove(id: tile.id) }
        }
        invalidate()
    }
    private static func isAction(_ item: PaintItem) -> Bool {
        item.clickable || ["button", "link", "input", "checkbox"].contains(item.kind)
    }
    private func pointerTarget(at point: CGPoint) -> PaintItem? {
        scene?.items.reversed().first { item in
            item.rect.contains(point) && (item.clippingRect?.contains(point) ?? true)
        }
    }
    private func activate(_ item: PaintItem) {
        guard item.disabled != true else { return }
        browser?.sendEvent(item.id, "click", "", "")
        if item.kind == "link", !item.href.isEmpty { browser?.navigate(item.href) }
    }
    func install(_ scene: Scene, viewport: NSSize) {
        self.scene = scene
        frame.size = NSSize(width: max(1, viewport.width), height: max(viewport.height, CGFloat(scene.contentHeight)))
        let actionItems = scene.items.filter { Self.isAction($0) && $0.kind != "text" }
        itemsByID = Dictionary(actionItems.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        actionTextRects.removeAll(keepingCapacity: true)
        for id in Array(controls.keys) where itemsByID[id] == nil {
            if window?.firstResponder === controls[id] { window?.makeFirstResponder(self) }
            (controls[id] as? GPUTextInput)?.shutdown()
            controls.removeValue(forKey: id)?.removeFromSuperview()
            wrappers.removeValue(forKey: id)?.removeFromSuperview()
        }
        for item in actionItems {
            if let existing = controls[item.id], (existing is GPUTextInput) != (item.kind == "input") {
                if window?.firstResponder === existing { window?.makeFirstResponder(self) }
                (existing as? GPUTextInput)?.shutdown()
                controls.removeValue(forKey: item.id)?.removeFromSuperview()
                wrappers.removeValue(forKey: item.id)?.removeFromSuperview()
            }
            let view: NSView
            if let existing = controls[item.id] { view = existing }
            else {
                if item.kind == "input" {
                    let input = GPUTextInput(frame: .zero)
                    input.nodeID = item.id
                    input.onChange = { [weak self] value in
                        guard let self else { return false }
                        return self.browser?.sendEvent(item.id, "input", value, "") == true
                    }
                    input.onEnter = { [weak self] value in self?.browser?.sendEvent(item.id, "keydown", value, "Enter") }
                    input.onInvalidate = { [weak self] in self?.invalidate() }
                    input.onReject = { [weak self] in self?.browser?.inputRejected() }
                    view = input
                } else {
                    let action = GPUActionControl(frame: .zero)
                    action.nodeID = item.id
                    action.onActivate = { [weak self] in
                        guard let self, let current = self.itemsByID[item.id] else { return }
                        self.activate(current)
                    }
                    action.onActivateAt = { [weak self, weak action] point in
                        guard let self, let action,
                              let target = self.pointerTarget(at: self.convert(point, from: action)) else { return }
                        self.activate(target)
                    }
                    action.onInvalidate = { [weak self] in self?.invalidate() }
                    view = action
                }
                controls[item.id] = view
                let wrapper = ControlClip()
                wrapper.clipsToBounds = true
                wrappers[item.id] = wrapper
                addSubview(wrapper)
                wrapper.addSubview(view)
            }
            if let wrapper = wrappers[item.id] { addSubview(wrapper, positioned: .above, relativeTo: nil) }
            let visible = item.clippingRect.map { item.rect.intersection($0) } ?? item.rect
            let rectangle = visible.isEmpty || visible.isNull ? NSRect(origin: item.rect.origin, size: .zero) : visible
            wrappers[item.id]?.frame = rectangle
            wrappers[item.id]?.isHidden = rectangle.isEmpty
            view.frame = NSRect(x: item.x - rectangle.minX, y: item.y - rectangle.minY, width: max(0, item.width), height: max(0, item.height))
            if let input = view as? GPUTextInput {
                input.inputType = item.inputType ?? "text"
                input.multiple = item.multiple == true
                input.readOnly = item.readOnly == true
                input.disabled = item.disabled == true
                input.style = item.textStyle
                let content = item.textRect
                input.contentInsets = NSEdgeInsets(top: max(0, content.minY - item.y), left: max(0, content.minX - item.x),
                    bottom: max(0, item.rect.maxY - content.maxY), right: max(0, item.rect.maxX - content.maxX))
                input.updateValue(item.text)
                input.setAccessibilityLabel(item.label ?? "Text input")
                input.setAccessibilityPlaceholderValue(item.placeholder ?? "")
                input.setAccessibilityHelp(item.required == true ? "Required" : nil)
                input.refreshCaretActivity()
            } else if let action = view as? GPUActionControl {
                action.disabled = item.disabled == true
                if action.disabled && action.isFocused { window?.makeFirstResponder(nil) }
                let style = item.textStyle
                action.font = style.font
                action.title = item.text
                if ["button", "link"].contains(item.kind) {
                    let content = item.textRect
                    let measured = style.measure(text: item.text, maxWidth: content.width)
                    actionTextRects[item.id] = CGRect(x: content.minX, y: content.minY + max(0, (content.height - measured.height) / 2), width: content.width, height: measured.height)
                }
                action.isCheckbox = item.kind == "checkbox"
                action.checked = item.checked
                action.setAccessibilityRole(item.kind == "checkbox" ? .checkBox : (item.kind == "link" ? .link : .button))
                action.setAccessibilityLabel(item.label ?? item.text)
            }
        }
        let ordered = actionItems.compactMap { controls[$0.id] }
        for pair in zip(ordered, ordered.dropFirst()) { pair.0.nextKeyView = pair.1 }
        ordered.last?.nextKeyView = browser?.address
        browser?.address.nextKeyView = ordered.first
        updateAccessibility()
        invalidate()
    }
    private func updateAccessibility() {
        guard let scene else { return }
        setAccessibilityRole(.group)
        setAccessibilityLabel(scene.title.isEmpty ? "Document" : scene.title)
        var exposedActions = Set<UInt64>()
        let entries: [Any] = scene.items.compactMap { item -> Any? in
            if let control = controls[item.id], Self.isAction(item) {
                return exposedActions.insert(item.id).inserted ? control : nil
            }
            guard item.kind == "text", !item.text.isEmpty else { return nil }
            let element = NSAccessibilityElement()
            element.setAccessibilityRole(.staticText); element.setAccessibilityLabel(item.text)
            element.setAccessibilityParent(self)
            if let window { element.setAccessibilityFrame(window.convertToScreen(convert(item.rect, to: nil))) }
            return element
        }
        setAccessibilityChildren(entries)
    }
    func invalidate(animationOnly: Bool = false) {
        if scheduled { animationOnlyInvalidation = animationOnlyInvalidation && animationOnly; return }
        animationOnlyInvalidation = animationOnly
        scheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.scheduled = false
            let animationOnly = self.animationOnlyInvalidation
            self.animationOnlyInvalidation = false
            self.renderNow(animationOnly: animationOnly)
        }
    }
    private func suspendAnimation() {
        animationTimer?.invalidate(); animationTimer = nil; animationStamp = nil
    }
    private static func textInkBounds(_ bounds: CGRect, fontSize: CGFloat) -> CGRect {
        bounds.insetBy(dx: -fontSize, dy: -fontSize * 2)
    }
    private static func visibleAnimatedText(kind: String, animated: Bool, text: String,
                                            bounds: CGRect, fontSize: CGFloat, clip: CGRect?, viewport: CGRect) -> Bool {
        guard animated, ["text", "button", "link", "input"].contains(kind), !text.isEmpty else { return false }
        let ink = kind == "text" ? textInkBounds(bounds, fontSize: fontSize) : bounds
        let visible = ink.intersection(clip ?? viewport).intersection(viewport)
        return !visible.isNull && !visible.isEmpty
    }
    static func runAnimationVisibilityChecks() -> [[String: Any]] {
        let viewport = CGRect(x: 0, y: 0, width: 100, height: 100)
        let visible = CGRect(x: 10, y: 10, width: 30, height: 20)
        func shown(_ kind: String, _ text: String = "Text", bounds: CGRect? = nil, clip: CGRect? = nil, animated: Bool = true) -> Bool {
            visibleAnimatedText(kind: kind, animated: animated, text: text, bounds: bounds ?? visible,
                                fontSize: 10, clip: clip, viewport: viewport)
        }
        return [
            ["name": "animation_ignores_inherited_container_and_image_styles", "passed": !shown("box") && !shown("image")],
            ["name": "animation_suspends_fully_clipped_text", "passed": !shown("text", clip: CGRect(x: 200, y: 200, width: 20, height: 20))],
            ["name": "animation_suspends_offscreen_and_empty_content", "passed": !shown("text", bounds: CGRect(x: 0, y: 200, width: 30, height: 20)) && !shown("input", "") && !shown("link", "")],
            ["name": "animation_preserves_visible_overflow_ink", "passed": shown("text", bounds: CGRect(x: 10, y: 110, width: 30, height: 10))],
            ["name": "animation_uses_control_text_bounds", "passed": shown("button") && shown("input") && !shown("input", bounds: CGRect(x: 10, y: 130, width: 30, height: 20))],
            ["name": "animation_requires_effect_and_nonempty_clip", "passed": !shown("text", animated: false) && !shown("text", clip: .zero)]
        ]
    }
    private func updateAnimation(viewport: CGRect) {
        guard !offscreenTest, window?.isKeyWindow == true, NSApp.isActive else { suspendAnimation(); return }
        let visibleAnimation = scene?.items.contains { item in
            let input = controls[item.id] as? GPUTextInput
            let bounds: CGRect
            if item.kind == "text" { bounds = item.rect }
            else if item.kind == "input", let input {
                bounds = input.textClipRect.offsetBy(dx: item.x, dy: item.y)
            } else { bounds = actionTextRects[item.id] ?? item.textRect }
            let clip = ["button", "link"].contains(item.kind) ? (item.clippingRect ?? viewport).intersection(item.rect) : item.clippingRect
            return Self.visibleAnimatedText(kind: item.kind, animated: item.animatedWeight,
                text: input?.displayValue ?? item.text, bounds: bounds, fontSize: item.fontSize,
                clip: clip, viewport: viewport)
        } == true
        guard visibleAnimation else { suspendAnimation(); return }
        let now = ProcessInfo.processInfo.systemUptime
        if let previous = animationStamp { animationElapsed += max(0, now - previous) }
        animationStamp = now
        animationTimer?.invalidate()
        animationTimer = Timer.scheduledTimer(withTimeInterval: spatialAnimationTickInterval, repeats: false) { [weak self] _ in self?.invalidate(animationOnly: true) }
    }
    @discardableResult
    func renderNow(scaleOverride: CGFloat? = nil, effectTimeOverride: Double? = nil, animationOnly: Bool = false) -> Bool {
        guard let browser, let window else { return false }
        guard offscreenTest || (window.isVisible && window.occlusionState.contains(.visible)) else { suspendAnimation(); return false }
        let viewport = browser.scroll.contentView.bounds
        guard viewport.width > 0, viewport.height > 0 else { suspendAnimation(); return false }
        updateAnimation(viewport: viewport)
        if surface.frame != viewport {
            CATransaction.begin(); CATransaction.setDisableActions(true)
            surface.frame = viewport
            CATransaction.commit()
            updateAccessibility()
            for input in controls.values.compactMap({ $0 as? GPUTextInput }) { input.refreshCaretActivity() }
        }
        let scale = scaleOverride ?? (offscreenTest ? 2 : window.backingScaleFactor)
        surface.metalLayer.contentsScale = scale
        do {
            let renderer = try prepareRenderer()
            guard let glyphs else { return false }
            if scene != nil, try !browser.beginSpatialFrame(viewport: viewport, seconds: effectTimeOverride ?? animationSeconds) {
                suspendAnimation()
                return false // Keep the last valid image until the queued layout installs.
            }
            glyphs.beginFrame(scale: scale)
            var commands: [MantleGpuCommand] = []
            for item in scene?.items ?? [] {
                let visibleBounds = item.kind == "text" ? Self.textInkBounds(item.rect, fontSize: item.fontSize) : item.rect
                guard visibleBounds.intersects(viewport) else { continue }
                let clip = (item.clippingRect ?? viewport).intersection(viewport)
                guard !clip.isEmpty, !clip.isNull else { continue }
                let weightProvider: (([CGPoint]) throws -> [CGFloat])? = item.spatialWeight ? { points in
                    try browser.spatialWeights(node: item.id, points: points)
                } : nil
                if ["box", "button", "input", "checkbox"].contains(item.kind) {
                    commands.append(gpuCommand(rect: item.rect, clip: clip, color: item.background, border: item.borderColor, borderWidth: item.borderWidth, radius: item.radius))
                }
                if item.kind == "text" {
                    try glyphs.append(text: item.text, font: item.textStyle.font, rect: item.rect, clip: clip, color: item.color, scale: scale, style: item.textStyle, weightProvider: weightProvider, commands: &commands)
                } else if item.kind == "image" {
                    if let tiles = images[item.src] {
                        for tile in tiles {
                            let rect = CGRect(x: item.x + tile.region.minX * item.width, y: item.y + tile.region.minY * item.height, width: tile.region.width * item.width, height: tile.region.height * item.height)
                            var command = gpuCommand(rect: rect, clip: clip, color: [1,1,1,1], texture: tile.id, kind: 2)
                            command.u0 = Float(tile.uv.minX); command.u1 = Float(tile.uv.maxX)
                            command.v0 = Float(tile.uv.minY); command.v1 = Float(tile.uv.maxY)
                            commands.append(command)
                        }
                    }
                    else { commands.append(gpuCommand(rect: item.rect, clip: clip, color: [0.94,0.94,0.94,1])) }
                } else if item.kind == "checkbox" {
                    if item.checked {
                        commands.append(gpuCommand(rect: item.rect.insetBy(dx: 2, dy: 2), clip: clip,
                            color: [0.12, 0.43, 0.9, 1], radius: max(1, item.radius - 1)))
                        try glyphs.append(text: "✓", font: .systemFont(ofSize: max(8, item.height - 3), weight: .bold),
                            rect: item.rect.insetBy(dx: 2, dy: 1), clip: clip.intersection(item.rect),
                            color: [1, 1, 1, 1], scale: scale, commands: &commands)
                    }
                } else if let input = controls[item.id] as? GPUTextInput, item.kind == "input" {
                    let origin = item.rect.origin
                    let localClip = input.textClipRect.offsetBy(dx: origin.x, dy: origin.y).intersection(clip)
                    guard !localClip.isEmpty, !localClip.isNull else { continue }
                    if input.isFocused {
                        commands.append(gpuCommand(rect: item.rect.insetBy(dx: -2, dy: -2), clip: clip, color: [0,0,0,0], border: [0.24,0.52,0.94,0.8], borderWidth: 2, radius: max(3, item.radius)))
                        for selection in input.selectionRects() { commands.append(gpuCommand(rect: selection.offsetBy(dx: origin.x, dy: origin.y), clip: localClip, color: [0.35,0.65,1,0.45])) }
                    }
                    if input.displayValue.isEmpty, let placeholder = item.placeholder, !placeholder.isEmpty {
                        let line = CTLineCreateWithAttributedString(NSAttributedString(string: placeholder, attributes: item.textStyle.attributes))
                        let offset = item.textStyle.singleLineOffset(line: line, width: max(1, input.textClipRect.width - 1))
                        try glyphs.append(line: line, baseline: CGPoint(x: origin.x + input.textClipRect.minX + offset, y: origin.y + input.textOrigin.y), clip: localClip, color: [0.45,0.45,0.45,1], scale: scale, sourceText: placeholder, commands: &commands)
                    } else {
                        try glyphs.append(line: input.textLine, baseline: CGPoint(x: origin.x + input.textOrigin.x, y: origin.y + input.textOrigin.y), clip: localClip, color: item.color, scale: scale, sourceText: input.displayValue, weightProvider: weightProvider, commands: &commands)
                    }
                    for marked in input.markedRects() {
                        let underline = CGRect(x: marked.minX + origin.x, y: marked.maxY + origin.y - 1, width: marked.width, height: 1)
                        commands.append(gpuCommand(rect: underline, clip: localClip, color: item.color))
                    }
                    if input.isFocused && input.caretVisible { commands.append(gpuCommand(rect: input.caretRect.offsetBy(dx: origin.x, dy: origin.y), clip: localClip, color: item.color)) }
                } else if let action = controls[item.id] as? GPUActionControl, ["button", "link"].contains(item.kind) {
                    let style = item.textStyle
                    let textRect = actionTextRects[item.id] ?? item.textRect
                    if action.isPressed { commands.append(gpuCommand(rect: item.rect, clip: clip, color: [0,0,0,0.08], radius: item.radius)) }
                    try glyphs.append(text: item.text, font: action.font, rect: textRect, clip: clip.intersection(item.rect), color: item.color, scale: scale, style: style, weightProvider: weightProvider, commands: &commands)
                    if action.isFocused { commands.append(gpuCommand(rect: item.rect, clip: clip, color: [0,0,0,0], border: [0.24,0.52,0.94,1], borderWidth: 2, radius: max(3, item.radius))) }
                }
                if let action = controls[item.id] as? GPUActionControl,
                   !["text", "button", "link"].contains(item.kind) {
                    if action.isPressed { commands.append(gpuCommand(rect: item.rect, clip: clip, color: [0, 0, 0, 0.08], radius: item.radius)) }
                    if action.isFocused { commands.append(gpuCommand(rect: item.rect, clip: clip,
                        color: [0, 0, 0, 0], border: [0.24, 0.52, 0.94, 1], borderWidth: 2, radius: max(3, item.radius))) }
                }
            }
            try glyphs.endFrame()
            let submitted = try renderer.render(commands, viewport: viewport, scale: scale, skipUnchanged: animationOnly)
            lastError = nil
            if submitted && scene != nil { browser.didPaint() }
            if submitted { return true }
            // Native rendering distinguishes an unchanged animation frame from
            // temporary surface unavailability through this monotonic counter.
            // Query it only after a skipped animation, not on submitted frames.
            if animationOnly, let skipped = renderer.statistics["unchanged_skips"] as? Int,
               skipped > observedUnchangedSkips {
                observedUnchangedSkips = skipped
                return true
            }
            return false
        } catch {
            suspendAnimation()
            // A rejected new scene must not leave pixels from the old document.
            if let renderer { _ = try? renderer.render([], viewport: viewport, scale: scale) }
            lastError = error.localizedDescription
            browser.gpuFailed(error.localizedDescription)
            return false
        }
    }
    var statistics: [String: Any] { ["renderer": renderer?.statistics ?? [:], "text": glyphs?.statistics ?? [:], "effects": browser?.spatialStatistics ?? [:],
        "logicalClockHz": spatialAnimationUpdatesPerSecond, "animationSeconds": animationSeconds] }
    func cacheChecks() -> [[String: Any]] {
        guard let renderer else { return [["name": "glyph_cache_gpu_available", "passed": false]] }
        return GPUTextCache.runCacheChecks(renderer: renderer)
    }
    func capturePNG(to url: URL, scale: CGFloat? = nil, effectTimeOverride: Double? = nil) throws {
        let current = renderNow(scaleOverride: scale, effectTimeOverride: effectTimeOverride)
        if let lastError { throw GPUFailure(message: lastError) }
        guard current else { throw GPUFailure(message: "GPU capture requires a current frame; layout or surface presentation is pending") }
        guard let renderer else { throw GPUFailure(message: "GPU renderer has not initialized") }
        try renderer.capturePNG(to: url)
    }
    override func mouseDown(with event: NSEvent) { window?.makeFirstResponder(self); invalidate() }
    override var acceptsFirstResponder: Bool { true }
}
