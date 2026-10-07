import UIKit
import CoreText
import QuartzCore

private struct IOSImageTile {
    let id: UInt64
    let region: CGRect
    let uv: CGRect
}

/// Fixed-size aggregates keep the optional cadence probe independent of its
/// callback rate. These are callback/submission timings, not presentation proof.
private struct IOSCadenceIntervals {
    private var count = 0
    private var total = 0.0
    private var minimum = Double.infinity
    private var maximum = 0.0
    private let thresholds = [0.001, 0.005, 0.009, 0.013, 0.018, 0.025, 0.035]
    private var buckets = [Int](repeating: 0, count: 8)
    mutating func record(_ seconds: Double) {
        guard seconds.isFinite, seconds >= 0 else { return }
        count += 1
        total += seconds
        minimum = min(minimum, seconds)
        maximum = max(maximum, seconds)
        buckets[thresholds.firstIndex(where: { seconds <= $0 }) ?? thresholds.count] += 1
    }
    var report: [String: Any] {
        ["count": count, "totalMs": total * 1000, "meanMs": count > 0 ? total * 1000 / Double(count) : 0,
         "minimumMs": count > 0 ? minimum * 1000 : 0, "maximumMs": maximum * 1000,
         "bucketUpperBoundsMs": [1, 5, 9, 13, 18, 25, 35], "bucketCounts": buckets]
    }
}

private final class IOSFrameCadence {
    let started = CACurrentMediaTime()
    let rendererBefore: [String: Any]
    let textBefore: [String: Any]
    var callbacks = 0
    var callbackIntervals = IOSCadenceIntervals()
    var displayTimestampIntervals = IOSCadenceIntervals()
    var targetPeriods = IOSCadenceIntervals()
    var nominalDurations = IOSCadenceIntervals()
    var renderWall = IOSCadenceIntervals()
    var rendererCallWall = IOSCadenceIntervals()
    var drawableAcquisitionWall = IOSCadenceIntervals()
    var drawableAcquisitionFailures = 0
    var fontVariationWall = IOSCadenceIntervals()
    var outlineFlattenWall = IOSCadenceIntervals()
    var outlineUploadWall = IOSCadenceIntervals()
    var spatialEvaluationWall = IOSCadenceIntervals()
    var spatialPreparationWall = IOSCadenceIntervals()
    var outlinePreflightWall = IOSCadenceIntervals()
    var outlineEvictionWall = IOSCadenceIntervals()
    private var firstCallback: Double?
    private var lastCallback: Double?
    private var lastDisplayTimestamp: Double?
    private var lateCallbacks = 0
    private var requestedMinimum: Float = 0
    private var requestedMaximum: Float = 0
    private var requestedPreferred: Float = 0
    init(renderer: [String: Any], text: [String: Any]) { rendererBefore = renderer; textBefore = text }
    func callback(_ link: CADisplayLink) {
        let now = CACurrentMediaTime()
        callbacks += 1
        if let previous = lastCallback { callbackIntervals.record(now - previous) }
        if let previous = lastDisplayTimestamp { displayTimestampIntervals.record(link.timestamp - previous) }
        if firstCallback == nil { firstCallback = now }
        lastCallback = now
        lastDisplayTimestamp = link.timestamp
        targetPeriods.record(link.targetTimestamp - link.timestamp)
        nominalDurations.record(link.duration)
        if now > link.targetTimestamp { lateCallbacks += 1 }
        requestedMinimum = link.preferredFrameRateRange.minimum
        requestedMaximum = link.preferredFrameRateRange.maximum
        requestedPreferred = link.preferredFrameRateRange.preferred ?? 0 // Zero denotes no explicit preference.
    }
    func finish(renderer: [String: Any], text: [String: Any]) -> [String: Any] {
        let elapsed = max(0, CACurrentMediaTime() - started)
        func delta(_ field: String) -> UInt64 {
            let before = (rendererBefore[field] as? NSNumber)?.uint64Value ?? 0
            let after = (renderer[field] as? NSNumber)?.uint64Value ?? 0
            return after >= before ? after - before : 0
        }
        let callbackSpan = max(0, (lastCallback ?? 0) - (firstCallback ?? 0))
        let textDeltas = Dictionary(uniqueKeysWithValues:
            ["outlineCacheHits", "outlineCacheMisses", "outlineUploads", "outlineEvictions"].map { key in
                let before = (textBefore[key] as? NSNumber)?.uint64Value ?? 0
                let after = (text[key] as? NSNumber)?.uint64Value ?? 0
                return (key, after >= before ? after - before : 0)
            })
        return ["elapsedSeconds": elapsed, "callbacks": callbacks,
            "callbackWallHz": callbackSpan > 0 ? Double(max(0, callbacks - 1)) / callbackSpan : 0,
            "callbackIntervals": callbackIntervals.report, "displayTimestampIntervals": displayTimestampIntervals.report,
            "targetTimestampPeriods": targetPeriods.report, "nominalLinkDurations": nominalDurations.report,
            "callbacksAfterTarget": lateCallbacks,
            "requestedMinimumHz": requestedMinimum, "requestedMaximumHz": requestedMaximum, "requestedPreferredHz": requestedPreferred,
            "renderWall": renderWall.report, "rendererCallWall": rendererCallWall.report,
            "drawableAcquisitionWall": drawableAcquisitionWall.report,
            "drawableAcquisitionFailures": drawableAcquisitionFailures,
            "fontVariationWall": fontVariationWall.report, "outlineFlattenWall": outlineFlattenWall.report,
            "outlineUploadWall": outlineUploadWall.report,
            "spatialEvaluationWall": spatialEvaluationWall.report, "spatialPreparationWall": spatialPreparationWall.report,
            "outlinePreflightWall": outlinePreflightWall.report, "outlineEvictionWall": outlineEvictionWall.report,
            "textCacheDeltas": textDeltas, "textCacheBefore": textBefore, "textCacheAfter": text,
            "rendererSubmissions": delta("submissions"), "rendererUnchangedSkips": delta("unchanged_skips"),
            "rendererSubmissionHz": elapsed > 0 ? Double(delta("submissions")) / elapsed : 0]
    }
}

/// A weak display-link target prevents CADisplayLink from retaining the canvas.
private final class IOSAnimationTarget: NSObject {
    weak var canvas: IOSCanvas?
    @objc func tick(_ link: CADisplayLink) { canvas?.displayTick(link) }
}

private final class IOSPageAccessibilityElement: UIAccessibilityElement {
    weak var canvas: IOSCanvas?
    var nodeID: UInt64 = 0
    override func accessibilityActivate() -> Bool {
        canvas?.activate(nodeID: nodeID) ?? false
    }
}

/// The scroll document retains full-height input/accessibility geometry. Its
/// painting surface is a fixed viewport sibling of UIScrollView, so UIKit never
/// moves an old drawable independently of the document offset baked into it.
final class IOSCanvas: UIView, UIGestureRecognizerDelegate {
    weak var browser: IOSBrowser?
    private(set) var scene: Scene?
    private var imageTiles: [String: [IOSImageTile]] = [:]
    var images: Set<String> { Set(imageTiles.keys) }
    private(set) var lastError: String?
    private let surface = GPUView(frame: .zero)
    var paintingSurface: UIView { surface }
    private(set) var lastRenderedViewport = CGRect.zero
    var hasPendingRedraw: Bool { scheduled }
    var hasDisplayLink: Bool { displayLink != nil }
    private var renderer: GPURenderer?
    private var glyphs: GPUTextCache?
    private var actionTextRects: [UInt64: CGRect] = [:]
    private var scheduled = false
    private var animationOnlyInvalidation = false
    private var animatedContentVisible = false
    private var nativeScrollLifecycleActive = false
    private(set) var displayLinkStarts: UInt64 = 0
    private(set) var displayLinkStops: UInt64 = 0
    private(set) var idleDisplayTicks: UInt64 = 0
    private var observedUnchangedSkips = 0
    private var observers: [NSObjectProtocol] = []
    private let animationTarget = IOSAnimationTarget()
    private var displayLink: CADisplayLink?
    private var frameCadence: IOSFrameCadence?
    private var animationElapsed = 0.0
    private var animationStamp: Double?
    private var animationSeconds: Double { spatialAnimationTime(animationElapsed) }
    private var memoryWarnings = 0
    private(set) var inputs: [UInt64: IOSGPUTextInput] = [:]

    override init(frame: CGRect = .zero) {
        super.init(frame: frame)
        backgroundColor = .clear
        isOpaque = false
        isAccessibilityElement = false
        accessibilityContainerType = .semanticGroup
        surface.onInvalidate = { [weak self] in self?.invalidate() }
        animationTarget.canvas = self
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        tap.cancelsTouchesInView = false
        tap.delegate = self
        addGestureRecognizer(tap)
        for name in [UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                self?.suspendAnimation()
                self?.suspendInputActivity()
            })
        }
        for name in [UIApplication.didBecomeActiveNotification, UIScene.didActivateNotification] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                self?.invalidate()
            })
        }
        observers.append(NotificationCenter.default.addObserver(forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: .main) { [weak self] _ in
            guard let self else { return }
            self.memoryWarnings += 1
            // Drop raster, outline and shaping caches together. Bounded image
            // source bytes remain with Rust for device reconstruction.
            self.glyphs?.reset()
            self.invalidate()
        })
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
    deinit {
        displayLink?.invalidate()
        for observer in observers { NotificationCenter.default.removeObserver(observer) }
        glyphs = nil
        renderer = nil // Destroy Rust resources before releasing the retained layer.
    }
    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil { suspendAnimation() }
        invalidate()
    }
    override var isHidden: Bool {
        didSet {
            surface.isHidden = isHidden
            if isHidden { suspendAnimation() }
            else { invalidate() }
        }
    }

    func clear() {
        suspendAnimation()
        for input in inputs.values { input.shutdown(); input.removeFromSuperview() }
        inputs.removeAll()
        animationElapsed = 0
        for tile in imageTiles.values.flatMap({ $0 }) { renderer?.remove(id: tile.id) }
        imageTiles.removeAll()
        glyphs?.reset()
        actionTextRects.removeAll()
        scene = nil
        lastError = nil
        accessibilityElements = []
        invalidate()
    }

    private func prepareRenderer() throws -> GPURenderer {
        if let renderer { return renderer }
        // Device/limit failures remain visible errors; there is no native painter
        // fallback on iPhone or Simulator.
        let created = try GPURenderer(layer: surface.metalLayer)
        renderer = created
        glyphs = GPUTextCache(renderer: created)
        return created
    }

    func installImage(_ image: CGImage, url: String) throws {
        let width = image.width, height = image.height
        guard width > 0, height > 0, width <= 4_000_000 / height else {
            throw GPUFailure(message: "PNG exceeds the 4,000,000 pixel admission limit")
        }
        let renderer = try prepareRenderer()
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        let decoded = bytes.withUnsafeMutableBytes { storage -> Bool in
            guard let context = CGContext(data: storage.baseAddress, width: width, height: height,
                bitsPerComponent: 8, bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard decoded else { throw GPUFailure(message: "Could not decode PNG pixels") }
        for index in stride(from: 0, to: bytes.count, by: 4) {
            let alpha = Int(bytes[index + 3])
            if alpha > 0 && alpha < 255 {
                for channel in 0..<3 {
                    bytes[index + channel] = UInt8(min(255, (Int(bytes[index + channel]) * 255 + alpha / 2) / alpha))
                }
            }
        }
        var tiles: [IOSImageTile] = []
        do {
            // Preserve the macOS PNG admission rule even for skinny images wider
            // than Metal's required 8192 side limit. Gutters retain linear filtering.
            for y in stride(from: 0, to: height, by: 8190) {
                for x in stride(from: 0, to: width, by: 8190) {
                    let right = min(width, x + 8190), bottom = min(height, y + 8190)
                    let leftSample = max(0, x - 1), topSample = max(0, y - 1)
                    let sampleWidth = min(width, right + 1) - leftSample
                    let sampleHeight = min(height, bottom + 1) - topSample
                    var pixels: [UInt8] = []
                    pixels.reserveCapacity(sampleWidth * sampleHeight * 4)
                    for row in topSample..<(topSample + sampleHeight) {
                        let start = (row * width + leftSample) * 4
                        pixels.append(contentsOf: bytes[start..<(start + sampleWidth * 4)])
                    }
                    let id = renderer.allocateTextureID()
                    try renderer.upload(id: id, width: sampleWidth, height: sampleHeight, kind: 2, bytes: pixels)
                    tiles.append(IOSImageTile(id: id,
                        region: CGRect(x: Double(x) / Double(width), y: Double(y) / Double(height),
                            width: Double(right - x) / Double(width), height: Double(bottom - y) / Double(height)),
                        uv: CGRect(x: Double(x - leftSample) / Double(sampleWidth), y: Double(y - topSample) / Double(sampleHeight),
                            width: Double(right - x) / Double(sampleWidth), height: Double(bottom - y) / Double(sampleHeight))))
                }
            }
        } catch {
            for tile in tiles { renderer.remove(id: tile.id) }
            throw error
        }
        if let previous = imageTiles.updateValue(tiles, forKey: url) {
            for tile in previous { renderer.remove(id: tile.id) }
        }
        invalidate()
    }

    func install(_ scene: Scene, viewport: CGSize) {
        self.scene = scene
        frame.size = CGSize(width: max(1, viewport.width), height: max(viewport.height, scene.contentHeight))
        actionTextRects.removeAll(keepingCapacity: true)
        for item in scene.items where ["button", "link"].contains(item.kind) {
            let content = item.textRect
            let measured = item.textStyle.measure(text: item.text, maxWidth: content.width)
            actionTextRects[item.id] = CGRect(x: content.minX, y: content.minY + max(0, (content.height - measured.height) / 2),
                width: content.width, height: measured.height)
        }
        installInputs(scene)
        updateAccessibility()
        invalidate()
    }

    private func installInputs(_ scene: Scene) {
        let inputItems = scene.items.filter { $0.kind == "input" }
        let retained = Set(inputItems.map(\.id))
        for id in inputs.keys.filter({ !retained.contains($0) }) {
            inputs[id]?.shutdown(); inputs.removeValue(forKey: id)?.removeFromSuperview()
        }
        for item in inputItems {
            let input: IOSGPUTextInput
            if let existing = inputs[item.id] { input = existing }
            else {
                input = IOSGPUTextInput(frame: item.rect)
                input.nodeID = item.id
                input.onChange = { [weak self] value in self?.browser?.sendEvent(item.id, "input", value, "") == true }
                input.onEnter = { [weak self] value in _ = self?.browser?.sendEvent(item.id, "keydown", value, "Enter") }
                input.onInvalidate = { [weak self] in self?.invalidate() }
                input.onFocus = { [weak self, weak input] in
                    guard let self, let input else { return }
                    self.browser?.revealInput(input.frame.insetBy(dx: 0, dy: -12))
                }
                input.onTraverse = { [weak self] backwards in self?.traverseInput(from: item.id, backwards: backwards) }
                input.isVisibleAndActive = { [weak self, weak input] in
                    guard let self, let input, self.isVisibleAndActive, let scroll = self.browser?.scroll else { return false }
                    let viewport = scroll.bounds.inset(by: UIEdgeInsets(top: 0, left: 0, bottom: scroll.contentInset.bottom, right: 0))
                    return input.frame.intersects(viewport)
                }
                inputs[item.id] = input
                addSubview(input)
            }
            input.frame = item.rect
            input.textClipRect = item.textRect.offsetBy(dx: -item.x, dy: -item.y)
            input.visibleClip = (item.clippingRect ?? item.rect).intersection(item.rect).offsetBy(dx: -item.x, dy: -item.y)
            input.style = item.textStyle
            input.placeholder = item.placeholder ?? ""
            input.configure(type: item.inputType ?? "text", readOnly: item.readOnly == true,
                disabled: item.disabled == true, multiple: item.multiple == true)
            input.updateValue(item.text)
            input.accessibilityLabel = item.label ?? (item.placeholder?.isEmpty == false ? item.placeholder : "Text input")
            input.refreshCaretActivity()
        }
    }
    @discardableResult func focusInput(_ id: UInt64) -> Bool { inputs[id]?.becomeFirstResponder() ?? false }
    private func traverseInput(from id: UInt64, backwards: Bool) {
        let ordered = scene?.items.filter { $0.kind == "input" && $0.disabled != true }.map(\.id) ?? []
        guard let current = ordered.firstIndex(of: id), !ordered.isEmpty else { return }
        let next = (current + (backwards ? ordered.count - 1 : 1)) % ordered.count
        _ = focusInput(ordered[next])
    }
    func suspendInputActivity() { for input in inputs.values { input.suspendCaret() } }
    func revealFocusedInput() {
        if let input = inputs.values.first(where: \.isFirstResponder) {
            browser?.revealInput(input.frame.insetBy(dx: 0, dy: -12))
        }
    }

    private static func isAction(_ item: PaintItem) -> Bool {
        item.clickable || ["button", "link", "input", "checkbox"].contains(item.kind)
    }
    private func updateAccessibility() {
        guard let scene else { accessibilityElements = []; return }
        accessibilityLabel = scene.title.isEmpty ? "Document" : scene.title
        var exposedActions = Set<UInt64>()
        accessibilityElements = scene.items.compactMap { item -> Any? in
            guard Self.isAction(item) || ["text", "image"].contains(item.kind) else { return nil }
            guard !item.text.isEmpty || !(item.label ?? "").isEmpty || ["input", "checkbox"].contains(item.kind) else { return nil }
            if Self.isAction(item), !exposedActions.insert(item.id).inserted { return nil }
            let visible = item.clippingRect.map { item.rect.intersection($0) } ?? item.rect
            guard !visible.isNull, !visible.isEmpty else { return nil }
            if item.kind == "input", let input = inputs[item.id] { return input }
            let element = IOSPageAccessibilityElement(accessibilityContainer: self)
            element.canvas = self
            element.nodeID = item.id
            // UIKit maps these document coordinates through UIScrollView into
            // screen coordinates, including its current content offset.
            element.accessibilityFrameInContainerSpace = visible
            element.accessibilityLabel = item.label ?? item.text
            switch item.kind {
            case "checkbox":
                element.accessibilityTraits = item.checked ? [.button, .selected] : .button
                element.accessibilityValue = item.checked ? "Checked" : "Unchecked"
                element.accessibilityHint = "Double-tap to toggle."
            case "button": element.accessibilityTraits = .button
            case "link": element.accessibilityTraits = .link
            case "image": element.accessibilityTraits = .image
            default: element.accessibilityTraits = item.clickable ? .button : .staticText
            }
            return element
        }
    }

    /// Points are in document coordinates; UIKit gesture conversion already
    /// accounts for scrolling. Backing scale is solely a GPU raster concern.
    func hitItem(at point: CGPoint) -> PaintItem? {
        guard let scene, scene.items.contains(where: { item in
            Self.isAction(item)
                && item.rect.contains(point)
                && (item.clippingRect?.contains(point) ?? true)
        }) else { return nil }
        return scene.items.reversed().first { item in
            item.rect.contains(point) && (item.clippingRect?.contains(point) ?? true)
        }
    }
    @objc private func tapped(_ recognizer: UITapGestureRecognizer) {
        guard recognizer.state == .ended else { return }
        handlePageTap(at: recognizer.location(in: self))
    }
    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        // Input taps and selection belong to the input's own recognizers. A
        // parent tap must not compete with them or dismiss their keyboard.
        var target = touch.view
        while let view = target, view !== self {
            if view is IOSGPUTextInput { return false }
            target = view.superview
        }
        return true
    }
    func handlePageTap(at point: CGPoint) {
        let item = hitItem(at: point)
        if let item, item.kind == "input", item.disabled != true { return }
        // Resolve the target before resigning: committing marked text can
        // update layout. Blank document space must dismiss editing too.
        if let item, item.disabled != true { browser?.activate(item) }
        else { browser?.dismissKeyboard() }
    }
    @discardableResult
    fileprivate func activate(nodeID: UInt64) -> Bool {
        guard let item = scene?.items.last(where: { $0.id == nodeID && Self.isAction($0) }),
              let browser else { return false }
        browser.activate(item)
        return true
    }

    func invalidate(animationOnly: Bool = false) {
        animationOnlyInvalidation = scheduled ? animationOnlyInvalidation && animationOnly : animationOnly
        scheduled = true
        requestDisplayLink()
    }
    private var nativeScrolling: Bool {
        guard let scroll = browser?.scroll else { return nativeScrollLifecycleActive }
        return nativeScrollLifecycleActive || scroll.isTracking || scroll.isDragging || scroll.isDecelerating
    }
    func beginNativeScrolling() {
        nativeScrollLifecycleActive = true
        requestDisplayLink()
    }
    func endNativeScrolling() {
        nativeScrollLifecycleActive = false
        // Preserve the final native offset even if its end callback precedes a
        // final didScroll notification. A clean end needs no extra submission.
        if let scroll = browser?.scroll, lastRenderedViewport != scroll.bounds { invalidate() }
        if !scheduled && !animatedContentVisible && !nativeScrolling { stopDisplayLink() }
    }
    private func requestDisplayLink() {
        guard displayLink == nil, isVisibleAndActive else { return }
        let link = CADisplayLink(target: animationTarget, selector: #selector(IOSAnimationTarget.tick(_:)))
        let maximum = Float(window?.screen.maximumFramesPerSecond ?? 60)
        link.preferredFrameRateRange = CAFrameRateRange(minimum: min(30, maximum), maximum: maximum, preferred: maximum)
        // Scrolling uses tracking mode. One common-mode callback consumes the
        // latest offset, regardless of how many scroll notifications arrived.
        link.add(to: .main, forMode: .common)
        displayLink = link
        displayLinkStarts &+= 1
    }
    fileprivate func displayTick(_ link: CADisplayLink) {
        frameCadence?.callback(link)
        guard isVisibleAndActive else { suspendAnimation(); return }
        guard scheduled || animatedContentVisible else {
            idleDisplayTicks &+= 1
            if !nativeScrolling { stopDisplayLink() }
            return
        }
        let animationOnly = !scheduled || animationOnlyInvalidation
        renderNow(animationOnly: animationOnly)
        if !scheduled && !animatedContentVisible && !nativeScrolling { stopDisplayLink() }
    }
    private func stopDisplayLink() {
        if displayLink != nil { displayLinkStops &+= 1 }
        displayLink?.invalidate()
        displayLink = nil
    }
    func suspendAnimation() {
        stopDisplayLink()
        animatedContentVisible = false
        nativeScrollLifecycleActive = false
        animationStamp = nil
    }
    private var isVisibleAndActive: Bool {
        guard browser?.isAppActive == true, let window, !window.isHidden, UIApplication.shared.applicationState == .active,
              window.windowScene?.activationState == .foregroundActive else { return false }
        var ancestor: UIView? = self
        while let view = ancestor {
            if view.isHidden || view.alpha <= 0 { return false }
            ancestor = view.superview
        }
        return true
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
    private func updateAnimation(viewport: CGRect) {
        let visibleAnimation = scene?.items.contains { item in
            let bounds = item.kind == "text" ? item.rect : (actionTextRects[item.id] ?? item.textRect)
            let clip = item.kind == "text" ? item.clippingRect : (item.clippingRect ?? viewport).intersection(item.rect)
            return Self.visibleAnimatedText(kind: item.kind, animated: item.animatedWeight, text: item.text,
                bounds: bounds, fontSize: item.fontSize, clip: clip, viewport: viewport)
        } == true
        guard isVisibleAndActive, visibleAnimation else {
            animatedContentVisible = false
            animationStamp = nil
            if !scheduled && !nativeScrolling { stopDisplayLink() }
            return
        }
        animatedContentVisible = true
        let now = CACurrentMediaTime()
        // The logical clock follows active elapsed time even when a slow frame
        // misses several display refreshes. Suspension clears the timestamp.
        if let previous = animationStamp { animationElapsed += max(0, now - previous) }
        animationStamp = now
        requestDisplayLink()
    }

    @discardableResult
    func renderNow(scaleOverride: CGFloat? = nil, effectTimeOverride: Double? = nil, animationOnly: Bool = false) -> Bool {
        let cadence = frameCadence
        let renderStarted = cadence == nil ? 0 : CACurrentMediaTime()
        defer { if let cadence { cadence.renderWall.record(CACurrentMediaTime() - renderStarted) } }
        // Explicit capture/render calls also consume a queued invalidation, so
        // a stale display callback cannot submit the same static frame again.
        scheduled = false
        animationOnlyInvalidation = false
        guard let browser, isVisibleAndActive else { suspendAnimation(); suspendInputActivity(); return false }
        let viewport = browser.scroll.bounds
        guard viewport.width > 0, viewport.height > 0 else { suspendAnimation(); return false }
        updateAnimation(viewport: viewport)
        for input in inputs.values { input.refreshCaretActivity() }
        // Auto Layout pins the surface to the scroll view's viewport in its
        // parent. Only the GPU transform receives the document scroll offset.
        let scale = scaleOverride ?? window?.screen.scale ?? UIScreen.main.scale
        if surface.contentScaleFactor != scale { surface.contentScaleFactor = scale }
        if surface.metalLayer.contentsScale != scale { surface.metalLayer.contentsScale = scale }
        do {
            let renderer = try prepareRenderer()
            guard let glyphs else { return false }
            if scene != nil, try !browser.beginSpatialFrame(viewport: viewport, seconds: effectTimeOverride ?? animationSeconds) {
                suspendAnimation()
                return false // A queued engine layout will install the current scene.
            }
            glyphs.beginFrame(scale: scale)
            var commands: [MantleGpuCommand] = []
            for item in scene?.items ?? [] {
                let visibleBounds = item.kind == "text" ? Self.textInkBounds(item.rect, fontSize: item.fontSize) : item.rect
                guard visibleBounds.intersects(viewport) else { continue }
                let clip = (item.clippingRect ?? viewport).intersection(viewport)
                guard !clip.isNull, !clip.isEmpty else { continue }
                let weights: (([CGPoint]) throws -> [CGFloat])? = item.spatialWeight ? { points in
                    try browser.spatialWeights(node: item.id, points: points)
                } : nil
                if ["box", "button", "input", "checkbox"].contains(item.kind) {
                    commands.append(gpuCommand(rect: item.rect, clip: clip, color: item.background,
                        border: item.borderColor, borderWidth: item.borderWidth, radius: item.radius))
                }
                switch item.kind {
                case "text":
                    try glyphs.append(text: item.text, font: item.textStyle.font, rect: item.rect, clip: clip,
                        color: item.color, scale: scale, style: item.textStyle, weightProvider: weights, commands: &commands)
                case "image":
                    if let tiles = imageTiles[item.src] {
                        for tile in tiles {
                            let rect = CGRect(x: item.x + tile.region.minX * item.width, y: item.y + tile.region.minY * item.height,
                                width: tile.region.width * item.width, height: tile.region.height * item.height)
                            var command = gpuCommand(rect: rect, clip: clip, color: [1, 1, 1, 1], texture: tile.id, kind: 2)
                            command.u0 = Float(tile.uv.minX); command.u1 = Float(tile.uv.maxX)
                            command.v0 = Float(tile.uv.minY); command.v1 = Float(tile.uv.maxY)
                            commands.append(command)
                        }
                    } else {
                        commands.append(gpuCommand(rect: item.rect, clip: clip, color: [0.94, 0.94, 0.94, 1]))
                    }
                case "checkbox":
                    if item.checked {
                        commands.append(gpuCommand(rect: item.rect.insetBy(dx: 2, dy: 2), clip: clip,
                            color: [0.12, 0.43, 0.9, 1], radius: max(1, item.radius - 1)))
                        try glyphs.append(text: "✓", font: .systemFont(ofSize: max(8, item.height - 3), weight: .bold),
                            rect: item.rect.insetBy(dx: 2, dy: 1), clip: clip.intersection(item.rect),
                            color: [1, 1, 1, 1], scale: scale, commands: &commands)
                    }
                case "button", "link":
                    let textClip = clip.intersection(item.rect)
                    guard !textClip.isNull, !textClip.isEmpty else { continue }
                    try glyphs.append(text: item.text, font: item.textStyle.font,
                        rect: actionTextRects[item.id] ?? item.textRect, clip: textClip, color: item.color,
                        scale: scale, style: item.textStyle, weightProvider: weights, commands: &commands)
                case "input":
                    guard let input = inputs[item.id] else { continue }
                    let textClip = clip.intersection(item.textRect).intersection(item.rect)
                    guard !textClip.isNull, !textClip.isEmpty else { continue }
                    let origin = item.rect.origin
                    if input.isFirstResponder {
                        commands.append(gpuCommand(rect: item.rect, clip: clip, color: [0, 0, 0, 0],
                            border: [0.24, 0.52, 0.94, 0.8], borderWidth: 2, radius: max(3, item.radius)))
                        for rect in input.selectionRects() {
                            commands.append(gpuCommand(rect: rect.offsetBy(dx: origin.x, dy: origin.y), clip: textClip, color: [0.35, 0.65, 1, 0.45]))
                        }
                    }
                    let color = input.isPlaceholder ? [item.color[0], item.color[1], item.color[2], item.color[3] * 0.5] : item.color
                    try glyphs.append(line: input.paintLine,
                        baseline: CGPoint(x: origin.x + input.paintOrigin.x, y: origin.y + input.paintOrigin.y),
                        clip: textClip, color: color, scale: scale, sourceText: input.paintText,
                        weightProvider: weights, commands: &commands)
                    for rect in input.markedRects() {
                        commands.append(gpuCommand(rect: CGRect(x: rect.minX + origin.x, y: rect.maxY + origin.y - 1,
                            width: rect.width, height: 1), clip: textClip, color: item.color))
                    }
                    if input.isFirstResponder && input.caretVisible && !input.readOnly && !input.disabled {
                        commands.append(gpuCommand(rect: input.caretRect.offsetBy(dx: origin.x, dy: origin.y), clip: textClip, color: item.color))
                    }
                default: break
                }
            }
            try glyphs.endFrame()
            if let cadence {
                let stages = glyphs.frameWorkMilliseconds
                cadence.fontVariationWall.record(stages.fontVariation / 1000)
                cadence.outlineFlattenWall.record(stages.outlineFlatten / 1000)
                cadence.outlineUploadWall.record(stages.outlineUpload / 1000)
                cadence.spatialEvaluationWall.record(stages.spatialEvaluation / 1000)
                cadence.spatialPreparationWall.record(stages.spatialPreparation / 1000)
                cadence.outlinePreflightWall.record(stages.outlinePreflight / 1000)
                cadence.outlineEvictionWall.record(stages.outlineEviction / 1000)
            }
            let rendererStarted = cadence == nil ? 0 : CACurrentMediaTime()
            let submitted = try renderer.render(commands, viewport: viewport, scale: scale, skipUnchanged: animationOnly)
            if let cadence { cadence.rendererCallWall.record(CACurrentMediaTime() - rendererStarted) }
            lastError = nil
            if submitted {
                lastRenderedViewport = viewport
                if scene != nil { browser.didPaint() }
            }
            if submitted { return true }
            if animationOnly, let skipped = renderer.statistics["unchanged_skips"] as? Int,
               skipped > observedUnchangedSkips {
                observedUnchangedSkips = skipped
                return true
            }
            return false
        } catch {
            suspendAnimation()
            if let renderer { _ = try? renderer.render([], viewport: viewport, scale: scale) }
            lastError = error.localizedDescription
            browser.gpuFailed(error.localizedDescription)
            return false
        }
    }

    func beginFrameCadence() {
        let cadence = IOSFrameCadence(renderer: renderer?.statistics ?? [:], text: glyphs?.statistics ?? [:])
        frameCadence = cadence
        surface.onDrawableAcquisition = { [weak cadence] seconds, acquired in
            cadence?.drawableAcquisitionWall.record(seconds)
            if !acquired { cadence?.drawableAcquisitionFailures += 1 }
        }
    }
    var diagnosticDrawableCount: Int { surface.metalLayer.maximumDrawableCount }
    var diagnosticDrawablePixelSize: CGSize { surface.metalLayer.drawableSize }
    @discardableResult func setDiagnosticDrawableCount(_ count: Int) -> Bool {
        guard count == 2 || count == 3 else { return false }
        surface.metalLayer.maximumDrawableCount = count
        return surface.metalLayer.maximumDrawableCount == count
    }
    func endFrameCadence() -> [String: Any] {
        surface.onDrawableAcquisition = nil
        let result = frameCadence?.finish(renderer: renderer?.statistics ?? [:], text: glyphs?.statistics ?? [:]) ?? [:]
        frameCadence = nil
        return result
    }

    var statistics: [String: Any] {
        let inputPainting = inputs.values.map { $0.nativePaintingReport }
        return ["renderer": renderer?.statistics ?? [:], "text": glyphs?.statistics ?? [:],
         "effects": browser?.spatialStatistics ?? [:], "animationActive": animatedContentVisible && displayLink != nil,
         "displayLinkActive": displayLink != nil, "redrawPending": scheduled,
         "nativeScrollActive": nativeScrolling, "displayLinkStarts": displayLinkStarts,
         "displayLinkStops": displayLinkStops, "idleDisplayTicks": idleDisplayTicks,
         "renderedScrollX": lastRenderedViewport.minX, "renderedScrollY": lastRenderedViewport.minY,
         "logicalClockHz": spatialAnimationUpdatesPerSecond, "animationSeconds": animationSeconds, "memoryWarnings": memoryWarnings,
         "surfaceWidth": surface.bounds.width, "surfaceHeight": surface.bounds.height,
         "documentHeight": bounds.height, "inputResponders": inputs.count,
         "nativePageTextPainters": inputPainting.reduce(0) { $0 + $1.textPainters },
         "nativePageBackingLayers": inputPainting.reduce(0) { $0 + $1.backingLayers }]
    }
    func cacheChecks() -> [[String: Any]] {
        guard let renderer else { return [["name": "glyph_cache_gpu_available", "passed": false]] }
        return GPUTextCache.runCacheChecks(renderer: renderer)
    }
    private func currentRenderer(scale: CGFloat? = nil, seconds: Double? = nil) throws -> GPURenderer {
        let current = renderNow(scaleOverride: scale, effectTimeOverride: seconds)
        if let lastError { throw GPUFailure(message: lastError) }
        guard current, let renderer else {
            throw GPUFailure(message: "GPU capture requires a current frame; layout or surface presentation is pending")
        }
        return renderer
    }
    func capture(scale: CGFloat? = nil, effectTimeOverride: Double? = nil) throws -> (Int, Int, [UInt8]) {
        try currentRenderer(scale: scale, seconds: effectTimeOverride).capture()
    }
    func capturePNG(to url: URL, scale: CGFloat? = nil, effectTimeOverride: Double? = nil) throws {
        try currentRenderer(scale: scale, seconds: effectTimeOverride).capturePNG(to: url)
    }
    static func runAnimationVisibilityChecks() -> [[String: Any]] {
        let viewport = CGRect(x: 0, y: 100, width: 100, height: 100)
        let visible = CGRect(x: 10, y: 110, width: 30, height: 20)
        func shown(_ kind: String, _ text: String = "Text", bounds: CGRect? = nil, clip: CGRect? = nil) -> Bool {
            visibleAnimatedText(kind: kind, animated: true, text: text, bounds: bounds ?? visible,
                fontSize: 10, clip: clip, viewport: viewport)
        }
        return [
            ["name": "ios_animation_ignores_inherited_boxes", "passed": !shown("box") && !shown("image")],
            ["name": "ios_animation_honors_document_clip", "passed": !shown("text", clip: CGRect(x: 0, y: 0, width: 100, height: 50))],
            ["name": "ios_animation_ignores_empty_and_offscreen_text", "passed": !shown("input", "") && !shown("link", bounds: CGRect(x: 0, y: 500, width: 20, height: 20))],
            ["name": "ios_animation_includes_visible_ink_overflow", "passed": shown("text", bounds: CGRect(x: 10, y: 205, width: 30, height: 10))],
            ["name": "ios_animation_uses_scrolled_viewport", "passed": shown("button") && !shown("button", bounds: CGRect(x: 10, y: 10, width: 30, height: 20))]
        ]
    }
}

private final class IOSInputPosition: UITextPosition {
    let index: Int
    init(_ index: Int) { self.index = index; super.init() }
}
private final class IOSInputRange: UITextRange {
    let value: NSRange
    init(_ value: NSRange) { self.value = value; super.init() }
    override var start: UITextPosition { IOSInputPosition(value.location) }
    override var end: UITextPosition { IOSInputPosition(NSMaxRange(value)) }
    override var isEmpty: Bool { value.length == 0 }
}
private final class IOSInputSelectionRect: UITextSelectionRect {
    private let bounds: CGRect
    private let begins: Bool
    private let ends: Bool
    private let rtl: Bool
    init(_ bounds: CGRect, begins: Bool, ends: Bool, rtl: Bool) {
        self.bounds = bounds; self.begins = begins; self.ends = ends; self.rtl = rtl
        super.init()
    }
    override var rect: CGRect { bounds }
    override var writingDirection: NSWritingDirection { rtl ? .rightToLeft : .leftToRight }
    override var containsStart: Bool { begins }
    override var containsEnd: Bool { ends }
    override var isVertical: Bool { false }
}

// Responder views provide geometry and editing services only. Even an explicit
// display request must not ask UIKit to allocate a CPU-painted backing image.
private final class IOSInputLayer: CALayer {
    override func display() {}
}

/// UIKit owns input services and UTF-16 positions; CoreText supplies every
/// geometric answer. This responder never draws and installs no native caret,
/// selection interaction, text field or text view over the Metal surface.
final class IOSGPUTextInput: UIView, UITextInput, UIEditMenuInteractionDelegate {
    override class var layerClass: AnyClass { IOSInputLayer.self }
    var nodeID: UInt64 = 0
    var style: PageTextStyle? { didSet { if oldValue != style { cachedLine = nil; cachedPaintLine = nil } } }
    var textClipRect = CGRect.zero
    var visibleClip = CGRect.zero
    var inputType = "text"
    var multiple = false
    var readOnly = false
    var disabled = false
    var placeholder = "" { didSet { if oldValue != placeholder { cachedPaintLine = nil } } }
    var onChange: ((String) -> Bool)?
    var onEnter: ((String) -> Void)?
    var onFocus: (() -> Void)?
    var onTraverse: ((Bool) -> Void)?
    var onInvalidate: (() -> Void)?
    var isVisibleAndActive: (() -> Bool)?
    private(set) var value = ""
    private(set) var displayValue = "" { didSet { cachedLine = nil; cachedPaintLine = nil } }
    private var cachedLine: CTLine?
    private var cachedPaintLine: CTLine?
    private(set) var selection = NSRange(location: 0, length: 0)
    private var marked: NSRange?
    private struct State { let text: String; let selection: NSRange }
    private var compositionOriginal: State?
    private var anchor = 0
    private var dispatching = false
    private var blink: Timer?
    private(set) var caretVisible = true
    private(set) var horizontalOffset: CGFloat = 0
    private let edits = UndoManager()
    private lazy var readonlyKeyboard = UIView(frame: .zero)
    private lazy var menu = UIEditMenuInteraction(delegate: self)
    weak var inputDelegate: UITextInputDelegate?
    lazy var tokenizer: UITextInputTokenizer = UITextInputStringTokenizer(textInput: self)
    var markedTextStyle: [NSAttributedString.Key: Any]?
    var selectionAffinity: UITextStorageDirection = .forward
    var keyboardType: UIKeyboardType = .default
    var autocapitalizationType: UITextAutocapitalizationType = .sentences
    var autocorrectionType: UITextAutocorrectionType = .default
    var spellCheckingType: UITextSpellCheckingType = .default
    var smartQuotesType: UITextSmartQuotesType = .default
    var smartDashesType: UITextSmartDashesType = .default
    var smartInsertDeleteType: UITextSmartInsertDeleteType = .no
    var returnKeyType: UIReturnKeyType = .done
    var enablesReturnKeyAutomatically = false
    var isSecureTextEntry = false
    var textContentType: UITextContentType?
    override var inputView: UIView? { readOnly ? readonlyKeyboard : nil }
    override var undoManager: UndoManager? { edits }
    override var canBecomeFirstResponder: Bool { !disabled && !isHidden && !bounds.isEmpty }
    // Do not override draw(_:). Even an empty override opts into UIKit's
    // raster backing; this view supplies input geometry, never page pixels.
    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .clear; isOpaque = false; isAccessibilityElement = true
        edits.groupsByEvent = false; edits.levelsOfUndo = 32
        addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(tapped(_:))))
        let drag = UILongPressGestureRecognizer(target: self, action: #selector(selected(_:)))
        drag.minimumPressDuration = 0.35
        addGestureRecognizer(drag)
        addInteraction(menu)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
    deinit { blink?.invalidate() }
    /// Inspect real UIKit/Core Animation objects; transparent raster backing is
    /// reported separately from a native text painter. No document text is read.
    var nativePaintingReport: (textPainters: Int, backingLayers: Int, details: String) {
        var textPainters = 0
        var backingLayers = 0
        var descriptions: [String] = []
        var views: [UIView] = [self]
        var viewCount = 0
        while let view = views.popLast() {
            viewCount += 1
            if view is UILabel || view is UITextField || view is UITextView { textPainters += 1 }
            if viewCount <= 16 {
                descriptions.append("view=\(String(reflecting: type(of: view))) subviews=\(view.subviews.count) hidden=\(view.isHidden)")
            }
            views.append(contentsOf: view.subviews.reversed())
        }
        var layers: [CALayer] = [layer]
        var layerCount = 0
        while let inspected = layers.popLast() {
            layerCount += 1
            if inspected is CATextLayer { textPainters += 1 }
            if inspected.contents != nil { backingLayers += 1 }
            if layerCount <= 16 {
                let contents = inspected.contents.map { String(reflecting: type(of: $0)) } ?? "nil"
                descriptions.append("layer=\(String(reflecting: type(of: inspected))) contents=\(contents) sublayers=\(inspected.sublayers?.count ?? 0)")
            }
            layers.append(contentsOf: (inspected.sublayers ?? []).reversed())
        }
        return (textPainters, backingLayers,
            "node=\(nodeID) firstResponder=\(isFirstResponder) views=\(viewCount) layers=\(layerCount); " + descriptions.joined(separator: "; "))
    }
    override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
        !disabled && visibleClip.contains(point) && super.point(inside: point, with: event)
    }
    override func becomeFirstResponder() -> Bool {
        guard canBecomeFirstResponder else { return false }
        let accepted = super.becomeFirstResponder()
        if accepted { onFocus?(); resetCaret(); onInvalidate?() }
        return accepted
    }
    override func resignFirstResponder() -> Bool {
        unmarkText()
        let accepted = super.resignFirstResponder()
        if accepted { suspendCaret(); menu.dismissMenu(); onInvalidate?() }
        return accepted
    }
    override func accessibilityActivate() -> Bool { becomeFirstResponder() }
    override var accessibilityValue: String? {
        get { value }
        set {} // Document values change through committed input events only.
    }
    override var accessibilityFrame: CGRect {
        get { UIAccessibility.convertToScreenCoordinates(visibleClip, in: self) }
        set {} // Layout and the current scroll transform own screen geometry.
    }
    func configure(type: String, readOnly: Bool, disabled: Bool, multiple: Bool) {
        let changed = inputType != type || self.readOnly != readOnly || self.disabled != disabled
        inputType = type; self.readOnly = readOnly; self.disabled = disabled; self.multiple = multiple
        switch type {
        case "email": keyboardType = .emailAddress; textContentType = .emailAddress
        case "url": keyboardType = .URL; textContentType = .URL
        case "tel": keyboardType = .phonePad; textContentType = .telephoneNumber
        case "search": keyboardType = .webSearch; textContentType = nil
        default: keyboardType = .default; textContentType = nil
        }
        let natural = type == "text" || type == "search"
        autocapitalizationType = natural ? .sentences : .none
        autocorrectionType = natural ? .default : .no
        spellCheckingType = natural ? .default : .no
        smartQuotesType = natural ? .default : .no
        smartDashesType = natural ? .default : .no
        returnKeyType = type == "search" ? .search : .done
        accessibilityTraits = disabled ? .notEnabled : []
        accessibilityHint = disabled ? "Disabled." : readOnly ? "Read only. Select text to copy." : "Double-tap to edit."
        if changed {
            if readOnly || disabled { cancelComposition() }
            if disabled { _ = resignFirstResponder() }
            else if isFirstResponder { reloadInputViews() }
        }
        refreshCaretActivity()
    }
    static func valid(_ value: String) -> Bool { !value.contains("\0") && value.utf8.count <= 8192 }
    private var count: Int { displayValue.utf16.count }
    private var font: UIFont { style?.font ?? .systemFont(ofSize: 16) }
    var isPlaceholder: Bool { displayValue.isEmpty && !placeholder.isEmpty }
    var paintText: String { isPlaceholder ? placeholder : displayValue }
    var textLine: CTLine {
        if let cachedLine { return cachedLine }
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: displayValue,
            attributes: style?.attributes ?? [.font: font]))
        cachedLine = line
        return line
    }
    var paintLine: CTLine {
        if !isPlaceholder { return textLine }
        if let cachedPaintLine { return cachedPaintLine }
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: placeholder,
            attributes: style?.attributes ?? [.font: font]))
        cachedPaintLine = line
        return line
    }
    var textOrigin: CGPoint { lineOrigin(textLine) }
    var paintOrigin: CGPoint { lineOrigin(paintLine) }
    private func lineOrigin(_ line: CTLine) -> CGPoint {
        var ascent: CGFloat = 0, descent: CGFloat = 0
        _ = CTLineGetTypographicBounds(line, &ascent, &descent, nil)
        if ascent + descent == 0 { ascent = font.ascender; descent = -font.descender }
        let offset = style?.singleLineOffset(line: line, width: max(1, textClipRect.width - 1)) ?? 0
        return CGPoint(x: textClipRect.minX + offset - horizontalOffset,
            y: textClipRect.minY + (textClipRect.height - ascent - descent) / 2 + ascent)
    }
    private var activeIndex: Int { selection.length > 0 && anchor == NSMaxRange(selection) ? selection.location : NSMaxRange(selection) }
    var caretRect: CGRect { caretRect(for: IOSInputPosition(activeIndex)) }
    func selectionRects() -> [CGRect] { rectangles(selection) }
    func markedRects() -> [CGRect] { marked.map(rectangles) ?? [] }
    private func bounded(_ range: NSRange) -> NSRange {
        let start = min(count, max(0, range.location == NSNotFound ? count : range.location))
        return NSRange(location: start, length: min(max(0, range.length), count - start))
    }
    private func characterBoundary(_ index: Int, forward: Bool = false) -> Int {
        let index = min(count, max(0, index))
        if index == 0 || index == count { return index }
        let range = (displayValue as NSString).rangeOfComposedCharacterSequence(at: index)
        if range.location == index { return index }
        return forward ? NSMaxRange(range) : range.location
    }
    private func editRange(_ range: NSRange) -> NSRange {
        let range = bounded(range)
        let start = characterBoundary(range.location)
        let end = characterBoundary(NSMaxRange(range), forward: range.length > 0)
        return NSRange(location: start, length: end - start)
    }
    func updateValue(_ newValue: String) {
        guard !dispatching, marked == nil, Self.valid(newValue), newValue != value else { return }
        inputDelegate?.textWillChange(self); inputDelegate?.selectionWillChange(self)
        displayValue = newValue; value = newValue; marked = nil; compositionOriginal = nil
        selection = bounded(selection); anchor = selection.location
        edits.removeAllActions()
        inputDelegate?.selectionDidChange(self); inputDelegate?.textDidChange(self)
        changedGeometry()
    }
    private func select(_ range: NSRange, resetAnchor: Bool = true) {
        inputDelegate?.selectionWillChange(self)
        selection = bounded(range)
        if resetAnchor { anchor = selection.location }
        inputDelegate?.selectionDidChange(self)
        changedGeometry()
    }
    private func changedGeometry() {
        let width = max(1, textClipRect.width - 1)
        let x = CTLineGetOffsetForStringIndex(textLine, activeIndex, nil)
        if x - horizontalOffset > width { horizontalOffset = x - width }
        if x - horizontalOffset < 0 { horizontalOffset = x }
        let lineWidth = CGFloat(CTLineGetTypographicBounds(textLine, nil, nil, nil))
        horizontalOffset = max(0, min(horizontalOffset, max(0, lineWidth - width)))
        resetCaret(); onInvalidate?()
    }
    override func layoutSubviews() { super.layoutSubviews(); changedGeometry() }
    private func registerUndo(_ state: State) {
        if !edits.isUndoing && !edits.isRedoing { edits.beginUndoGrouping() }
        edits.registerUndo(withTarget: self) { target in target.restore(state) }
        if !edits.isUndoing && !edits.isRedoing { edits.endUndoGrouping() }
    }
    private func restore(_ state: State) {
        guard !readOnly, !disabled else { return }
        let before = State(text: value, selection: selection)
        _ = accept(state.text, selection: state.selection, before: before)
    }
    @discardableResult private func accept(_ text: String, selection next: NSRange, before: State) -> Bool {
        guard !readOnly, !disabled else { return false }
        let candidate = sanitizedInputValue(text, type: inputType, multiple: multiple)
        guard Self.valid(candidate) else { return false }
        dispatching = true
        let accepted = onChange?(candidate) != false
        dispatching = false
        guard accepted else { return false }
        inputDelegate?.textWillChange(self); inputDelegate?.selectionWillChange(self)
        if before.text != candidate { registerUndo(before) }
        value = candidate; displayValue = candidate; marked = nil; compositionOriginal = nil
        selection = bounded(next); anchor = selection.location
        inputDelegate?.selectionDidChange(self); inputDelegate?.textDidChange(self)
        changedGeometry()
        return true
    }
    private func replace(_ range: NSRange, text: String) {
        guard !readOnly, !disabled else { return }
        let range = editRange(range)
        let before = compositionOriginal ?? State(text: value, selection: selection)
        let candidate = (displayValue as NSString).replacingCharacters(in: range, with: text)
        if !accept(candidate, selection: NSRange(location: range.location + text.utf16.count, length: 0), before: before) {
            cancelComposition()
        }
    }
    var hasText: Bool { !displayValue.isEmpty }
    func insertText(_ text: String) {
        guard !readOnly, !disabled else { return }
        if text == "\n" || text == "\r" { unmarkText(); onEnter?(value); return }
        replace(marked ?? selection, text: text)
    }
    func deleteBackward() {
        guard !readOnly, !disabled else { return }
        if let marked { replace(marked, text: "") }
        else if selection.length > 0 { replace(selection, text: "") }
        else if selection.location > 0 {
            replace((displayValue as NSString).rangeOfComposedCharacterSequence(at: selection.location - 1), text: "")
        }
    }
    func text(in range: UITextRange) -> String? {
        guard let range = range as? IOSInputRange else { return nil }
        return (displayValue as NSString).substring(with: bounded(range.value))
    }
    func replace(_ range: UITextRange, withText text: String) {
        guard let range = range as? IOSInputRange else { return }
        replace(range.value, text: text)
    }
    var selectedTextRange: UITextRange? {
        get { IOSInputRange(selection) }
        set { if let range = newValue as? IOSInputRange { select(range.value) } }
    }
    var markedTextRange: UITextRange? { marked.map(IOSInputRange.init) }
    func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
        guard !readOnly, !disabled else { return }
        guard let markedText else { cancelComposition(); return }
        guard Self.valid(markedText) else { return }
        let replacement = editRange(marked ?? selection)
        let candidate = (displayValue as NSString).replacingCharacters(in: replacement, with: markedText)
        guard Self.valid(candidate) else { return }
        if compositionOriginal == nil { compositionOriginal = State(text: value, selection: selection) }
        inputDelegate?.textWillChange(self); inputDelegate?.selectionWillChange(self)
        displayValue = candidate
        marked = NSRange(location: replacement.location, length: markedText.utf16.count)
        let start = min(markedText.utf16.count, max(0, selectedRange.location == NSNotFound ? markedText.utf16.count : selectedRange.location))
        selection = NSRange(location: replacement.location + start, length: min(max(0, selectedRange.length), markedText.utf16.count - start))
        anchor = selection.location
        inputDelegate?.selectionDidChange(self); inputDelegate?.textDidChange(self)
        changedGeometry()
    }
    func unmarkText() {
        guard let before = compositionOriginal else { return }
        if !accept(displayValue, selection: selection, before: before) { cancelComposition() }
    }
    func cancelComposition() {
        guard let before = compositionOriginal else { return }
        inputDelegate?.textWillChange(self); inputDelegate?.selectionWillChange(self)
        displayValue = before.text; value = before.text; marked = nil; compositionOriginal = nil
        selection = bounded(before.selection); anchor = selection.location
        inputDelegate?.selectionDidChange(self); inputDelegate?.textDidChange(self)
        changedGeometry()
    }
    var beginningOfDocument: UITextPosition { IOSInputPosition(0) }
    var endOfDocument: UITextPosition { IOSInputPosition(count) }
    func textRange(from fromPosition: UITextPosition, to toPosition: UITextPosition) -> UITextRange? {
        guard let start = fromPosition as? IOSInputPosition, let end = toPosition as? IOSInputPosition else { return nil }
        return IOSInputRange(bounded(NSRange(location: min(start.index, end.index), length: abs(end.index - start.index))))
    }
    func position(from position: UITextPosition, offset: Int) -> UITextPosition? {
        guard let position = position as? IOSInputPosition else { return nil }
        let (index, overflow) = position.index.addingReportingOverflow(offset)
        return !overflow && (0...count).contains(index) ? IOSInputPosition(index) : nil
    }
    func position(from position: UITextPosition, in direction: UITextLayoutDirection, offset: Int) -> UITextPosition? {
        guard let position = position as? IOSInputPosition else { return nil }
        if direction == .up { return beginningOfDocument }
        if direction == .down { return endOfDocument }
        var index = position.index
        let distance = min(UInt(count + 1), offset.magnitude)
        let sign = (direction == .left ? -1 : 1) * (offset < 0 ? -1 : 1)
        for _ in 0..<distance { index = visualDestination(index, direction: sign) }
        return IOSInputPosition(index)
    }
    func compare(_ position: UITextPosition, to other: UITextPosition) -> ComparisonResult {
        let left = (position as? IOSInputPosition)?.index ?? 0, right = (other as? IOSInputPosition)?.index ?? 0
        return left == right ? .orderedSame : left < right ? .orderedAscending : .orderedDescending
    }
    func offset(from: UITextPosition, to toPosition: UITextPosition) -> Int {
        ((toPosition as? IOSInputPosition)?.index ?? 0) - ((from as? IOSInputPosition)?.index ?? 0)
    }
    func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection) -> UITextPosition? {
        guard let range = range as? IOSInputRange else { return nil }
        let start = CTLineGetOffsetForStringIndex(textLine, range.value.location, nil)
        let end = CTLineGetOffsetForStringIndex(textLine, NSMaxRange(range.value), nil)
        if direction == .up { return range.start }; if direction == .down { return range.end }
        return (direction == .left) == (start <= end) ? range.start : range.end
    }
    func characterRange(byExtending position: UITextPosition, in direction: UITextLayoutDirection) -> UITextRange? {
        guard let point = position as? IOSInputPosition else { return nil }
        guard let end = self.position(from: position, in: direction, offset: 1) as? IOSInputPosition else { return nil }
        return IOSInputRange(NSRange(location: min(point.index, end.index), length: abs(end.index - point.index)))
    }
    func baseWritingDirection(for position: UITextPosition, in direction: UITextStorageDirection) -> NSWritingDirection {
        style?.direction == "rtl" ? .rightToLeft : .leftToRight
    }
    func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {
        guard writingDirection != .natural else { return }
        let prior = style ?? PageTextStyle(size: 16, bold: false)
        style = PageTextStyle(size: prior.size, bold: prior.bold, families: prior.families, align: prior.align,
            direction: writingDirection == .rightToLeft ? "rtl" : "ltr", lineHeight: prior.lineHeight,
            weight: prior.weight, variations: prior.variations, spatialWeight: prior.spatialWeight)
        changedGeometry()
    }
    func firstRect(for range: UITextRange) -> CGRect {
        guard let range = range as? IOSInputRange else { return .zero }
        return rectangles(bounded(range.value)).first ?? caretRect(for: range.start)
    }
    func caretRect(for position: UITextPosition) -> CGRect {
        let index = min(count, max(0, (position as? IOSInputPosition)?.index ?? 0))
        return CGRect(x: textOrigin.x + CTLineGetOffsetForStringIndex(textLine, index, nil),
            y: textOrigin.y - font.ascender, width: 1, height: max(1, font.ascender - font.descender))
    }
    func selectionRects(for range: UITextRange) -> [UITextSelectionRect] {
        guard let range = range as? IOSInputRange else { return [] }
        let rects = rectangles(bounded(range.value))
        return rects.enumerated().map { IOSInputSelectionRect($0.element, begins: $0.offset == 0,
            ends: $0.offset == rects.count - 1, rtl: style?.direction == "rtl") }
    }
    func closestPosition(to point: CGPoint) -> UITextPosition? {
        let relative = CGPoint(x: point.x - textOrigin.x, y: 0)
        let raw = CTLineGetStringIndexForPosition(textLine, relative)
        let index = raw == kCFNotFound ? (relative.x <= 0 ? 0 : count) : raw
        return IOSInputPosition(characterBoundary(index))
    }
    func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? {
        guard let range = range as? IOSInputRange, let position = closestPosition(to: point) as? IOSInputPosition else { return nil }
        let bounded = bounded(range.value)
        return IOSInputPosition(min(NSMaxRange(bounded), max(bounded.location, position.index)))
    }
    func characterRange(at point: CGPoint) -> UITextRange? {
        guard let position = closestPosition(to: point) as? IOSInputPosition else { return nil }
        if position.index == count { return IOSInputRange(NSRange(location: count, length: 0)) }
        return IOSInputRange((displayValue as NSString).rangeOfComposedCharacterSequence(at: position.index))
    }
    private func rectangles(_ range: NSRange) -> [CGRect] {
        guard range.length > 0 else { return [] }
        var rectangles: [CGRect] = []
        let line = textLine
        for run in CTLineGetGlyphRuns(line) as! [CTRun] {
            let raw = CTRunGetStringRange(run)
            let overlap = NSIntersectionRange(range, NSRange(location: raw.location, length: raw.length))
            guard overlap.length > 0 else { continue }
            var positions = [CGPoint](repeating: .zero, count: CTRunGetGlyphCount(run))
            var advances = [CGSize](repeating: .zero, count: positions.count)
            CTRunGetPositions(run, CFRange(location: 0, length: 0), &positions)
            CTRunGetAdvances(run, CFRange(location: 0, length: 0), &advances)
            let low = positions.map(\.x).min() ?? 0
            let high = zip(positions, advances).map { $0.x + $1.width }.max() ?? low
            func offset(_ index: Int) -> CGFloat {
                var secondary: CGFloat = 0
                let primary = CTLineGetOffsetForStringIndex(line, index, &secondary)
                return min(high, max(low, primary >= low - 0.01 && primary <= high + 0.01 ? primary : secondary))
            }
            let start = offset(overlap.location), end = offset(NSMaxRange(overlap))
            rectangles.append(CGRect(x: textOrigin.x + min(start, end), y: textOrigin.y - font.ascender,
                width: abs(end - start), height: max(1, font.ascender - font.descender)))
        }
        return rectangles
    }
    private func visualDestination(_ current: Int, direction: Int) -> Int {
        let line = textLine, x = CTLineGetOffsetForStringIndex(textLine, current, nil)
        var chosen = current, distance = CGFloat.infinity, index = 0
        while index <= count {
            let delta = (CTLineGetOffsetForStringIndex(line, index, nil) - x) * CGFloat(direction)
            if delta > 0.01 && delta < distance { chosen = index; distance = delta }
            if index == count { break }
            index = NSMaxRange((displayValue as NSString).rangeOfComposedCharacterSequence(at: index))
        }
        return chosen
    }
    @objc private func tapped(_ tap: UITapGestureRecognizer) {
        guard let position = closestPosition(to: tap.location(in: self)) as? IOSInputPosition else { return }
        _ = becomeFirstResponder(); unmarkText(); select(NSRange(location: position.index, length: 0))
    }
    @objc private func selected(_ gesture: UILongPressGestureRecognizer) {
        guard let position = closestPosition(to: gesture.location(in: self)) as? IOSInputPosition else { return }
        if gesture.state == .began {
            _ = becomeFirstResponder(); unmarkText(); anchor = position.index
            select(NSRange(location: position.index, length: 0), resetAnchor: false)
        } else if gesture.state == .changed {
            select(NSRange(location: min(anchor, position.index), length: abs(anchor - position.index)), resetAnchor: false)
        } else if gesture.state == .ended {
            menu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: gesture.location(in: self)))
        }
    }
    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(moveKey(_:)) { return !disabled }
        if action == #selector(undoEdit(_:)) { return !readOnly && !disabled && edits.canUndo }
        if action == #selector(redoEdit(_:)) { return !readOnly && !disabled && edits.canRedo }
        if action == #selector(copy(_:)) { return selection.length > 0 }
        if action == #selector(cut(_:)) { return !readOnly && !disabled && selection.length > 0 }
        if action == #selector(paste(_:)) { return !readOnly && !disabled && UIPasteboard.general.hasStrings }
        if action == #selector(selectAll(_:)) { return hasText }
        return false
    }
    private func copySelection(to pasteboard: UIPasteboard) {
        if selection.length > 0 { pasteboard.string = (displayValue as NSString).substring(with: selection) }
    }
    private func paste(from pasteboard: UIPasteboard) {
        if let text = pasteboard.string { insertText(text) }
    }
    override func copy(_ sender: Any?) { copySelection(to: .general) }
    override func cut(_ sender: Any?) { if !readOnly && !disabled { copy(sender); replace(selection, text: "") } }
    override func paste(_ sender: Any?) { paste(from: .general) }
    override func selectAll(_ sender: Any?) { unmarkText(); select(NSRange(location: 0, length: count)) }
    @objc private func undoEdit(_ sender: Any?) { cancelComposition(); edits.undo() }
    @objc private func redoEdit(_ sender: Any?) { cancelComposition(); edits.redo() }
    @objc private func moveKey(_ command: UIKeyCommand) {
        if command.input == UIKeyCommand.inputEscape { cancelComposition(); _ = resignFirstResponder(); return }
        unmarkText()
        if command.input == "\t" { onTraverse?(command.modifierFlags.contains(.shift)); return }
        let destination = visualDestination(activeIndex, direction: command.input == UIKeyCommand.inputLeftArrow ? -1 : 1)
        if command.modifierFlags.contains(.shift) {
            select(NSRange(location: min(anchor, destination), length: abs(anchor - destination)), resetAnchor: false)
        } else { select(NSRange(location: destination, length: 0)) }
    }
    override var keyCommands: [UIKeyCommand]? {
        var commands = [UIKeyCommand(input: "z", modifierFlags: .command, action: #selector(undoEdit(_:))),
            UIKeyCommand(input: "z", modifierFlags: [.command, .shift], action: #selector(redoEdit(_:))),
            UIKeyCommand(input: UIKeyCommand.inputEscape, modifierFlags: [], action: #selector(moveKey(_:)))]
        for input in [UIKeyCommand.inputLeftArrow, UIKeyCommand.inputRightArrow, "\t"] {
            for flags: UIKeyModifierFlags in [[], .shift] { commands.append(UIKeyCommand(input: input, modifierFlags: flags, action: #selector(moveKey(_:)))) }
        }
        return commands
    }
    func editMenuInteraction(_ interaction: UIEditMenuInteraction, menuFor configuration: UIEditMenuConfiguration, suggestedActions: [UIMenuElement]) -> UIMenu? {
        var actions: [UIMenuElement] = []
        if selection.length > 0 { actions.append(UIAction(title: "Copy") { [weak self] _ in self?.copy(nil) }) }
        if !readOnly && !disabled {
            if selection.length > 0 { actions.append(UIAction(title: "Cut") { [weak self] _ in self?.cut(nil) }) }
            actions.append(UIAction(title: "Paste") { [weak self] _ in self?.paste(nil) })
        }
        if hasText { actions.append(UIAction(title: "Select All") { [weak self] _ in self?.selectAll(nil) }) }
        return UIMenu(children: actions)
    }
    func refreshCaretActivity() {
        let active = isFirstResponder && !readOnly && !disabled && isVisibleAndActive?() == true
        if !active { suspendCaret(); return }
        guard blink == nil else { return }
        caretVisible = true
        let timer = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in
            guard let self else { return }
            guard self.isVisibleAndActive?() == true, self.isFirstResponder else { self.suspendCaret(); return }
            self.caretVisible.toggle(); self.onInvalidate?()
        }
        RunLoop.main.add(timer, forMode: .common); blink = timer
    }
    private func resetCaret() { caretVisible = true; refreshCaretActivity() }
    func suspendCaret() { blink?.invalidate(); blink = nil; caretVisible = true }
    func shutdown() {
        cancelComposition(); _ = resignFirstResponder(); suspendCaret(); menu.dismissMenu()
        edits.removeAllActions(); onChange = nil; onEnter = nil; onFocus = nil; onTraverse = nil; onInvalidate = nil
    }
    /// Runs on the physical-device harness. This validates responder semantics;
    /// it does not substitute for typing with the software keyboard and real IMEs.
    static func runSemanticChecks() -> [[String: Any]] {
        var results: [[String: Any]] = []
        func check(_ name: String, _ passed: Bool, details: String? = nil) {
            var result: [String: Any] = ["name": name, "passed": passed]
            if let details { result["details"] = details }
            results.append(result)
        }
        let field = IOSGPUTextInput(frame: CGRect(x: 0, y: 0, width: 160, height: 40))
        field.textClipRect = CGRect(x: 6, y: 4, width: 148, height: 32)
        field.visibleClip = field.bounds
        field.isVisibleAndActive = { false }
        var changes: [String] = []
        field.onChange = { changes.append($0); return true }
        for (kind, keyboard) in [("email", UIKeyboardType.emailAddress), ("url", .URL), ("tel", .phonePad), ("search", .webSearch), ("text", .default)] {
            field.configure(type: kind, readOnly: false, disabled: false, multiple: false)
            check("ios_\(kind)_keyboard_trait", field.keyboardType == keyboard)
        }
        field.insertText("A👩‍👩‍👧‍👦")
        field.deleteBackward()
        check("ios_input_composed_character_delete", field.value == "A")
        field.selectAll(nil); field.insertText("Reykjavík")
        field.undoEdit(nil); let undone = field.value
        field.redoEdit(nil)
        check("ios_input_undo_redo", undone == "A" && field.value == "Reykjavík")
        check("ios_input_hardware_actions_are_enabled", field.canPerformAction(#selector(moveKey(_:)), withSender: nil)
            && field.canPerformAction(#selector(undoEdit(_:)), withSender: nil))
        field.updateValue("A😀B")
        let range = field.textRange(from: IOSInputPosition(1), to: IOSInputPosition(3))!
        check("ios_input_utf16_range", field.text(in: range) == "😀" && field.offset(from: range.start, to: range.end) == 2)
        field.selectedTextRange = range; field.replace(range, withText: "é")
        check("ios_input_utf16_replace", field.value == "AéB")
        field.selectAll(nil); let countBeforeComposition = changes.count
        field.setMarkedText("東京", selectedRange: NSRange(location: 2, length: 0))
        field.updateValue("stale model")
        check("ios_input_marked_text_not_committed_or_overwritten", field.value == "AéB" && field.displayValue == "東京" && changes.count == countBeforeComposition)
        field.unmarkText()
        check("ios_input_marked_text_commit", field.value == "東京" && field.markedTextRange == nil && changes.count == countBeforeComposition + 1)
        field.selectAll(nil); field.setMarkedText("仮", selectedRange: NSRange(location: 1, length: 0)); field.cancelComposition()
        check("ios_input_marked_text_cancel", field.value == "東京" && field.displayValue == "東京" && field.markedTextRange == nil)
        field.onChange = { _ in false }
        field.selectAll(nil); field.insertText("rejected")
        field.setMarkedText("仮", selectedRange: NSRange(location: 1, length: 0)); field.unmarkText()
        check("ios_input_rejected_commit_restores_state", field.value == "東京" && field.displayValue == "東京")
        field.onChange = { candidate in field.updateValue(candidate); return true }
        field.selectAll(nil); field.insertText("echo")
        check("ios_input_reentrant_model_echo", field.value == "echo")
        field.onChange = { _ in true }
        field.selectAll(nil); field.insertText(String(repeating: "é", count: 4097))
        check("ios_input_utf8_byte_cap", field.value == "echo" && !valid(String(repeating: "é", count: 4097)) && valid(String(repeating: "é", count: 4096)))
        field.insertText("bad\0value")
        check("ios_input_nul_rejected", field.value == "echo")
        let pasteboard = UIPasteboard.withUniqueName()
        defer { UIPasteboard.remove(withName: pasteboard.name) }
        field.copySelection(to: pasteboard)
        field.updateValue(""); field.paste(from: pasteboard)
        check("ios_input_private_clipboard_roundtrip", field.value == "echo")
        field.configure(type: "email", readOnly: false, disabled: false, multiple: true)
        field.selectAll(nil); field.insertText(" a@example.com, b@example.com \r\n")
        check("ios_input_multiple_email_sanitization", field.value == "a@example.com,b@example.com")
        field.configure(type: "text", readOnly: true, disabled: false, multiple: false)
        let protected = field.value
        field.selectAll(nil); field.insertText("write"); field.deleteBackward(); field.setMarkedText("write", selectedRange: .init(location: 0, length: 0))
        check("ios_input_readonly_rejects_editing", field.value == protected && field.markedTextRange == nil)
        check("ios_input_readonly_hardware_actions", field.canPerformAction(#selector(moveKey(_:)), withSender: nil)
            && !field.canPerformAction(#selector(undoEdit(_:)), withSender: nil)
            && !field.canPerformAction(#selector(redoEdit(_:)), withSender: nil))
        field.configure(type: "tel", readOnly: false, disabled: true, multiple: false)
        field.insertText("write")
        check("ios_input_disabled_rejects_focus_and_editing", field.value == protected && !field.canBecomeFirstResponder
            && !field.canPerformAction(#selector(moveKey(_:)), withSender: nil))
        field.configure(type: "text", readOnly: false, disabled: false, multiple: false)
        field.updateValue(String(repeating: "Wide text ", count: 20))
        field.selectedTextRange = IOSInputRange(NSRange(location: field.count, length: 0))
        check("ios_input_horizontal_caret_scroll", field.horizontalOffset > 0 && field.caretRect.minX >= field.textClipRect.minX - 1 && field.caretRect.maxX <= field.textClipRect.maxX + 1)
        field.updateValue("Latin · العربية · 東京 · é · 👋")
        field.selectAll(nil)
        let selectionRects = field.selectionRects()
        check("ios_input_bidi_selection_coretext_geometry", !selectionRects.isEmpty && selectionRects.allSatisfy { $0.width.isFinite && $0.height > 0 })
        field.updateValue("")
        field.style = PageTextStyle(size: 16, bold: false, align: "right")
        field.placeholder = "Email"
        let placeholderWidth = CGFloat(CTLineGetTypographicBounds(field.paintLine, nil, nil, nil))
        check("ios_input_right_aligned_placeholder_geometry", field.paintOrigin.x < field.textOrigin.x
            && field.paintOrigin.x + placeholderWidth <= field.textClipRect.maxX + 1)
        check("ios_input_inactive_caret_timer_suspended", field.blink == nil)
        check("ios_input_no_native_text_painter", field.subviews.isEmpty && field.layer.contents == nil,
            details: field.nativePaintingReport.details)
        // The detached semantic checks previously never entered UIKit display.
        // Force it here so an accidental empty draw(_:) override is detected.
        field.layer.setNeedsDisplay()
        field.layer.displayIfNeeded()
        check("ios_input_display_allocates_no_native_backing", field.subviews.isEmpty && field.layer.contents == nil,
            details: field.nativePaintingReport.details)
        field.shutdown()
        return results
    }

}
