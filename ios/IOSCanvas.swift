import UIKit
import CoreText
import QuartzCore

private struct IOSImageTile {
    let id: UInt64
    let region: CGRect
    let uv: CGRect
}

/// A weak display-link target prevents CADisplayLink from retaining the canvas.
private final class IOSAnimationTarget: NSObject {
    weak var canvas: IOSCanvas?
    @objc func tick(_ link: CADisplayLink) { canvas?.invalidate(animationOnly: true) }
}

private final class IOSPageAccessibilityElement: UIAccessibilityElement {
    weak var canvas: IOSCanvas?
    var nodeID: UInt64 = 0
    override func accessibilityActivate() -> Bool {
        canvas?.activate(nodeID: nodeID) ?? false
    }
}

/// The scroll document retains the full page height, but its only painting view
/// follows UIScrollView.bounds and owns a viewport-sized CAMetalLayer. Page
/// controls are GPU primitives plus accessibility elements, never UIKit painters.
final class IOSCanvas: UIView {
    weak var browser: IOSBrowser?
    private(set) var scene: Scene?
    private var imageTiles: [String: [IOSImageTile]] = [:]
    var images: Set<String> { Set(imageTiles.keys) }
    private(set) var lastError: String?
    private let surface = GPUView(frame: .zero)
    private var renderer: GPURenderer?
    private var glyphs: GPUTextCache?
    private var actionTextRects: [UInt64: CGRect] = [:]
    private var scheduled = false
    private var animationOnlyInvalidation = false
    private var observedUnchangedSkips = 0
    private var observers: [NSObjectProtocol] = []
    private let animationTarget = IOSAnimationTarget()
    private var displayLink: CADisplayLink?
    private var animationElapsed = 0.0
    private var animationStamp: Double?
    private var animationSeconds: Double { floor(animationElapsed * 100) / 100 }
    private var memoryWarnings = 0

    override init(frame: CGRect = .zero) {
        super.init(frame: frame)
        backgroundColor = .clear
        isOpaque = false
        isAccessibilityElement = false
        accessibilityContainerType = .semanticGroup
        addSubview(surface)
        surface.onInvalidate = { [weak self] in self?.invalidate() }
        animationTarget.canvas = self
        let tap = UITapGestureRecognizer(target: self, action: #selector(tapped(_:)))
        tap.cancelsTouchesInView = false
        addGestureRecognizer(tap)
        for name in [UIApplication.willResignActiveNotification, UIApplication.didEnterBackgroundNotification] {
            observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                self?.suspendAnimation()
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
            if isHidden { suspendAnimation() }
            else { invalidate() }
        }
    }

    func clear() {
        suspendAnimation()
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
        updateAccessibility()
        invalidate()
    }

    private func updateAccessibility() {
        guard let scene else { accessibilityElements = []; return }
        accessibilityLabel = scene.title.isEmpty ? "Document" : scene.title
        accessibilityElements = scene.items.compactMap { item -> IOSPageAccessibilityElement? in
            guard ["text", "button", "link", "input", "image"].contains(item.kind) else { return nil }
            guard !item.text.isEmpty || !(item.label ?? "").isEmpty || item.kind == "input" else { return nil }
            let visible = item.clippingRect.map { item.rect.intersection($0) } ?? item.rect
            guard !visible.isNull, !visible.isEmpty else { return nil }
            let element = IOSPageAccessibilityElement(accessibilityContainer: self)
            element.canvas = self
            element.nodeID = item.id
            // UIKit maps these document coordinates through UIScrollView into
            // screen coordinates, including its current content offset.
            element.accessibilityFrameInContainerSpace = visible
            element.accessibilityLabel = item.label ?? item.text
            switch item.kind {
            case "button": element.accessibilityTraits = .button
            case "link": element.accessibilityTraits = .link
            case "image": element.accessibilityTraits = .image
            case "input":
                element.accessibilityTraits = .staticText
                element.accessibilityLabel = item.label ?? "Text input"
                element.accessibilityValue = item.text
                element.accessibilityHint = "Text editing is pending in this iPhone prototype."
            default: element.accessibilityTraits = .staticText
            }
            return element
        }
    }

    /// Points are in document coordinates; UIKit gesture conversion already
    /// accounts for scrolling. Backing scale is solely a GPU raster concern.
    func hitItem(at point: CGPoint) -> PaintItem? {
        scene?.items.reversed().first { item in
            ["button", "link", "input"].contains(item.kind)
                && item.rect.contains(point)
                && (item.clippingRect?.contains(point) ?? true)
        }
    }
    @objc private func tapped(_ recognizer: UITapGestureRecognizer) {
        guard recognizer.state == .ended, let item = hitItem(at: recognizer.location(in: self)) else { return }
        _ = activate(nodeID: item.id)
    }
    @discardableResult
    fileprivate func activate(nodeID: UInt64) -> Bool {
        guard let item = scene?.items.last(where: { $0.id == nodeID && ["button", "link", "input"].contains($0.kind) }),
              let browser else { return false }
        browser.activate(item)
        return true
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
    func suspendAnimation() {
        displayLink?.invalidate()
        displayLink = nil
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
        guard isVisibleAndActive, visibleAnimation else { suspendAnimation(); return }
        let now = CACurrentMediaTime()
        // The logical clock follows active elapsed time even when a slow frame
        // misses several display refreshes. Suspension clears the timestamp.
        if let previous = animationStamp { animationElapsed += max(0, now - previous) }
        animationStamp = now
        guard displayLink == nil else { return }
        let link = CADisplayLink(target: animationTarget, selector: #selector(IOSAnimationTarget.tick(_:)))
        let maximum = Float(window?.screen.maximumFramesPerSecond ?? 60)
        link.preferredFrameRateRange = CAFrameRateRange(minimum: min(30, maximum), maximum: maximum, preferred: maximum)
        link.add(to: .main, forMode: .common)
        displayLink = link
    }

    @discardableResult
    func renderNow(scaleOverride: CGFloat? = nil, effectTimeOverride: Double? = nil, animationOnly: Bool = false) -> Bool {
        guard let browser, isVisibleAndActive else { suspendAnimation(); return false }
        let viewport = browser.scroll.bounds
        guard viewport.width > 0, viewport.height > 0 else { suspendAnimation(); return false }
        updateAnimation(viewport: viewport)
        if surface.frame != viewport {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            surface.frame = viewport
            CATransaction.commit()
        }
        let scale = scaleOverride ?? window?.screen.scale ?? UIScreen.main.scale
        surface.contentScaleFactor = scale
        surface.metalLayer.contentsScale = scale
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
                if ["box", "button", "input"].contains(item.kind) {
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
                case "button", "link":
                    let textClip = clip.intersection(item.rect)
                    guard !textClip.isNull, !textClip.isEmpty else { continue }
                    try glyphs.append(text: item.text, font: item.textStyle.font,
                        rect: actionTextRects[item.id] ?? item.textRect, clip: textClip, color: item.color,
                        scale: scale, style: item.textStyle, weightProvider: weights, commands: &commands)
                case "input":
                    let textClip = clip.intersection(item.textRect).intersection(item.rect)
                    guard !textClip.isNull, !textClip.isEmpty else { continue }
                    let style = item.textStyle
                    let line = CTLineCreateWithAttributedString(NSAttributedString(string: item.text, attributes: style.attributes))
                    var ascent: CGFloat = 0, descent: CGFloat = 0
                    _ = CTLineGetTypographicBounds(line, &ascent, &descent, nil)
                    if ascent + descent == 0 { ascent = style.font.ascender; descent = -style.font.descender }
                    let origin = CGPoint(x: item.textRect.minX + style.singleLineOffset(line: line, width: max(1, item.textRect.width - 1)),
                        y: item.textRect.minY + (item.textRect.height - ascent - descent) / 2 + ascent)
                    try glyphs.append(line: line, baseline: origin, clip: textClip, color: item.color, scale: scale,
                        sourceText: item.text, weightProvider: weights, commands: &commands)
                default: break
                }
            }
            try glyphs.endFrame()
            let submitted = try renderer.render(commands, viewport: viewport, scale: scale, skipUnchanged: animationOnly)
            lastError = nil
            if submitted, scene != nil { browser.didPaint() }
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

    var statistics: [String: Any] {
        ["renderer": renderer?.statistics ?? [:], "text": glyphs?.statistics ?? [:],
         "effects": browser?.spatialStatistics ?? [:], "animationActive": displayLink != nil,
         "logicalClockHz": 100, "animationSeconds": animationSeconds, "memoryWarnings": memoryWarnings,
         "surfaceWidth": surface.bounds.width, "surfaceHeight": surface.bounds.height,
         "documentHeight": bounds.height]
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
