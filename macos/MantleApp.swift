import AppKit
import CoreText
import ImageIO
import UniformTypeIdentifiers
import Darwin

private var applicationEntryTime = 0.0

private let maximumDocumentBytes = 1_048_576
private let maximumResourceBytes = 1_048_576
private let maximumCodeBytes = 262_144
private let maximumNavigationBytes = 8_388_608
private let maximumImagePixels: UInt64 = 4_000_000

private func sourceText(_ data: Data) -> String? {
    guard let text = String(data: data, encoding: .utf8), !text.contains("\0") else { return nil }
    return text
}

struct PaintItem: Decodable {
    struct Variation: Decodable { let tag: String; let value: Double }
    let id: UInt64
    let kind: String
    let x, y, width, height: Double
    let text, href, src: String
    let color, background, borderColor: [Double]
    let borderWidth, radius, fontSize, lineHeight: Double
    let textAlign, direction: String
    let fontFamily: [String]
    let contentRect: [Double]
    let bold: Bool
    let fontWeight: Double
    let fontVariations: [Variation]
    let spatialWeight, animatedWeight: Bool
    let clip: [Double]?
    let label: String?
    var textStyle: PageTextStyle {
        PageTextStyle(size: fontSize, bold: bold, families: fontFamily, align: textAlign, direction: direction, lineHeight: lineHeight,
            weight: fontWeight, variations: fontVariations.map { PageFontVariation(tag: $0.tag, value: $0.value) }, spatialWeight: spatialWeight)
    }
    var rect: NSRect { NSRect(x: x, y: y, width: max(0, width), height: max(0, height)) }
    var textRect: NSRect {
        guard contentRect.count == 4 else { return rect }
        return NSRect(x: contentRect[0], y: contentRect[1], width: max(0, contentRect[2]), height: max(0, contentRect[3]))
    }
    var clippingRect: NSRect? {
        guard let clip, clip.count == 4 else { return nil }
        return NSRect(x: clip[0], y: clip[1], width: max(0, clip[2]), height: max(0, clip[3]))
    }
}
struct Scene: Decodable {
    let title, url: String
    let width, height, contentHeight: Double
    let items: [PaintItem]
    let diagnostics: [String]
    let calcStatistics: [String: Int]?
}
private struct Resource: Decodable { let url, kind: String; let node: UInt64 }
private struct OpenResult: Decodable { let generation: UInt64?; let resources: [Resource]?; let error: String? }
private struct FrameResult: Decodable {
    let scene: Scene?
    let runtimeState: String
    let nextWakeMs: Double?
    let diagnostics: [String]
}
private struct SpatialResult: Decodable { let ok: Bool?; let pendingLayout: Bool?; let error: String?; let weights: [Double]?; let value: [String: Double]? }

private func decoded<T: Decodable>(_ pointer: UnsafeMutablePointer<CChar>?) -> T? {
    guard let pointer else { return nil }
    defer { mantle_string_free(pointer) }
    let data = Data(String(cString: pointer).utf8)
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return try? decoder.decode(T.self, from: data)
}
func font(_ size: CGFloat, _ bold: Bool) -> NSFont {
    NSFont.systemFont(ofSize: max(1, size), weight: bold ? .semibold : .regular)
}
func color(_ components: [Double]) -> NSColor {
    guard components.count == 4 else { return .clear }
    return NSColor(srgbRed: components[0], green: components[1], blue: components[2], alpha: components[3])
}
func textAttributes(_ size: CGFloat, _ bold: Bool, _ foreground: NSColor = .labelColor) -> [NSAttributedString.Key: Any] {
    [.font: font(size, bold), .foregroundColor: foreground]
}

private let measureStyledText: @convention(c) (UnsafePointer<CChar>?, UnsafePointer<MantleTextStyle>?, Float, UnsafeMutablePointer<Float>?, UnsafeMutablePointer<Float>?) -> Void = { text, style, maxWidth, outWidth, outHeight in
    let value = text.map { String(cString: $0) } ?? ""
    guard let raw = style?.pointee else { outWidth?.pointee = 0; outHeight?.pointee = 0; return }
    let families = (0..<min(16, raw.font_family_count)).compactMap { index in
        raw.font_families?[index].map { String(cString: $0) }
    }
    let alignments = ["start", "end", "left", "right", "center", "justify"]
    let alignment = alignments.indices.contains(Int(raw.text_align)) ? alignments[Int(raw.text_align)] : "start"
    let variations = (0..<min(16, raw.font_variation_count)).compactMap { index -> PageFontVariation? in
        guard let axis = raw.font_variations?[index] else { return nil }
        let bytes: [UInt8] = [24,16,8,0].map { UInt8(truncatingIfNeeded: axis.tag >> $0) }
        guard let tag = String(bytes: bytes, encoding: .ascii) else { return nil }
        return PageFontVariation(tag: tag, value: CGFloat(axis.value))
    }
    let typography = PageTextStyle(size: CGFloat(raw.font_size), bold: raw.bold != 0, families: families,
        align: alignment, direction: raw.direction == 1 ? "rtl" : "ltr", lineHeight: CGFloat(raw.line_height),
        weight: CGFloat(raw.font_weight), variations: variations)
    let measured = typography.measure(text: value, maxWidth: CGFloat(maxWidth))
    outWidth?.pointee = Float(measured.width)
    outHeight?.pointee = Float(measured.height)
}

/// URLSession's default TLS validation remains authoritative. Data is bounded
/// while streaming, and redirect destinations are checked before following them.
private final class ResourceFetch: NSObject, URLSessionDataDelegate {
    private var session: URLSession!
    private var task: URLSessionDataTask?
    private var bytes = Data()
    private let limit: Int
    private let allowed: (URL) -> Bool
    private let consume: (Int) -> Bool
    private var finished = false
    private var redirects = 0
    private let completion: (Result<(Data, URL), Error>) -> Void

    init(url: URL, limit: Int, allowed: @escaping (URL) -> Bool, consume: @escaping (Int) -> Bool, completion: @escaping (Result<(Data, URL), Error>) -> Void) {
        self.limit = limit
        self.allowed = allowed
        self.consume = consume
        self.completion = completion
        super.init()
        let configuration = URLSessionConfiguration.ephemeral
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.timeoutIntervalForRequest = 20
        configuration.timeoutIntervalForResource = 30
        session = URLSession(configuration: configuration, delegate: self, delegateQueue: .main)
        task = session.dataTask(with: url)
        task?.resume()
    }
    func cancel() { task?.cancel(); finish(.failure(NSError(domain: "Mantle", code: 1, userInfo: [NSLocalizedDescriptionKey: "Navigation cancelled"]))) }
    private func finish(_ result: Result<(Data, URL), Error>) {
        guard !finished else { return }
        finished = true
        session.invalidateAndCancel()
        completion(result)
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        redirects += 1
        guard redirects <= 5, let url = request.url, url.scheme?.lowercased() == "https", allowed(url) else {
            completionHandler(nil)
            finish(.failure(NSError(domain: "Mantle", code: 2, userInfo: [NSLocalizedDescriptionKey: "Blocked resource redirect"])))
            return
        }
        completionHandler(request)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse, completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard let url = response.url, allowed(url),
              let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode),
              response.expectedContentLength <= Int64(limit) else {
            completionHandler(.cancel)
            finish(.failure(NSError(domain: "Mantle", code: 3, userInfo: [NSLocalizedDescriptionKey: "Resource response rejected (status, origin, or byte limit)"])))
            return
        }
        completionHandler(.allow)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard consume(data.count) else {
            finish(.failure(NSError(domain: "Mantle", code: 8, userInfo: [NSLocalizedDescriptionKey: "Navigation resource budget exceeded"])))
            return
        }
        guard data.count <= limit - bytes.count else {
            finish(.failure(NSError(domain: "Mantle", code: 4, userInfo: [NSLocalizedDescriptionKey: "Resource byte limit exceeded"])))
            return
        }
        bytes.append(data)
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        if let error { finish(.failure(error)) }
        else if let url = task.response?.url { finish(.success((bytes, url))) }
        else { finish(.failure(NSError(domain: "Mantle", code: 5, userInfo: [NSLocalizedDescriptionKey: "Empty response"]))) }
    }
}

private final class WindowContent: NSView {
    override var isOpaque: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        NSColor.windowBackgroundColor.setFill()
        dirtyRect.fill()
    }
}

/// Fixed-size 10ms buckets count successful submissions in a rolling second.
/// The counter observes rendering; its refresh timer never requests a frame.
private struct SubmissionFPSMeter {
    private struct Bucket { var tick: Int64 = -1; var count = 0 }
    private var buckets = [Bucket](repeating: Bucket(), count: 100)
    private func tick(_ seconds: Double) -> Int64? {
        guard seconds.isFinite, seconds >= 0, seconds < Double(Int64.max) / 100 else { return nil }
        return Int64(floor(seconds * 100))
    }
    mutating func record(at seconds: Double) {
        guard let tick = tick(seconds) else { return }
        let index = Int(tick % 100)
        if buckets[index].tick != tick { buckets[index] = Bucket(tick: tick, count: 0) }
        buckets[index].count += 1
    }
    func value(at seconds: Double) -> Int {
        guard let tick = tick(seconds) else { return 0 }
        return buckets.filter { $0.tick > tick - 100 && $0.tick <= tick }.reduce(0) { $0 + $1.count }
    }
}

private final class FPSLabel: NSTextField {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override var acceptsFirstResponder: Bool { false }
}

private final class FPSChromeCounter {
    private static let preferenceKey = "showFPSCounter"
    let label = FPSLabel(labelWithString: "0 FPS")
    private let defaults: UserDefaults
    private let clock: () -> Double
    private var meter = SubmissionFPSMeter()
    private var timer: Timer?
    private var fullStatusWidth: NSLayoutConstraint?
    private var compactStatusWidth: NSLayoutConstraint?
    private(set) var enabled: Bool

    init(defaults: UserDefaults = .standard, clock: @escaping () -> Double = { ProcessInfo.processInfo.systemUptime }) {
        self.defaults = defaults; self.clock = clock
        enabled = defaults.bool(forKey: Self.preferenceKey)
        label.font = .monospacedDigitSystemFont(ofSize: 11, weight: .medium)
        label.textColor = .secondaryLabelColor
        label.alignment = .center
        label.isSelectable = false
        label.toolTip = "Successful GPU submissions during the last second; this can differ from frames presented by the display."
        label.setAccessibilityLabel("GPU frames per second")
        applyVisibility()
    }
    deinit { timer?.invalidate() }

    func install(in content: NSView, status: NSTextField) {
        label.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(label)
        NSLayoutConstraint.activate([
            label.centerXAnchor.constraint(equalTo: content.centerXAnchor),
            label.bottomAnchor.constraint(equalTo: status.bottomAnchor),
            label.heightAnchor.constraint(equalTo: status.heightAnchor),
            label.widthAnchor.constraint(equalToConstant: 96),
        ])
        fullStatusWidth = status.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -12)
        compactStatusWidth = status.trailingAnchor.constraint(equalTo: label.leadingAnchor, constant: -8)
        applyVisibility()
    }
    func setEnabled(_ value: Bool) {
        enabled = value
        defaults.set(value, forKey: Self.preferenceKey)
        meter = SubmissionFPSMeter()
        applyVisibility()
    }
    func recordSubmission() { if enabled { meter.record(at: clock()) } }
    private func applyVisibility() {
        timer?.invalidate(); timer = nil
        label.isHidden = !enabled
        fullStatusWidth?.isActive = false; compactStatusWidth?.isActive = false
        (enabled ? compactStatusWidth : fullStatusWidth)?.isActive = true
        refresh()
        if enabled {
            let timer = Timer(timeInterval: 0.25, repeats: true) { [weak self] _ in self?.refresh() }
            self.timer = timer
            RunLoop.main.add(timer, forMode: .common)
        }
    }
    private func refresh() {
        let text = "\(enabled ? meter.value(at: clock()) : 0) FPS"
        if label.stringValue != text { label.stringValue = text }
    }

    static func runChecks() -> [[String: Any]] {
        var results: [[String: Any]] = []
        func check(_ name: String, _ value: Bool) { results.append(["name": name, "passed": value]) }
        var meter = SubmissionFPSMeter()
        meter.record(at: 0.1); meter.record(at: 0.8)
        check("fps_meter_rolling_submissions_and_idle", meter.value(at: 0.9) == 2 && meter.value(at: 1.2) == 1 && meter.value(at: 1.81) == 0)
        let suite = "Mantle.FPS.SelfTest.\(UUID().uuidString)"
        guard let defaults = UserDefaults(suiteName: suite) else { return results + [["name": "fps_isolated_preferences", "passed": false]] }
        defer { defaults.removePersistentDomain(forName: suite) }
        var seconds = 10.0
        let counter = FPSChromeCounter(defaults: defaults, clock: { seconds })
        check("fps_default_disabled_without_timer", !counter.enabled && counter.label.isHidden && counter.timer == nil)
        let content = NSView(frame: CGRect(x: 0, y: 0, width: 480, height: 24))
        let testWindow = NSWindow(contentRect: content.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        testWindow.isReleasedWhenClosed = false
        testWindow.contentView = content
        defer { testWindow.close() }
        let status = NSTextField(labelWithString: String(repeating: "Long diagnostic ", count: 40))
        status.lineBreakMode = .byTruncatingTail
        status.translatesAutoresizingMaskIntoConstraints = false
        content.addSubview(status)
        NSLayoutConstraint.activate([
            content.widthAnchor.constraint(equalToConstant: 480),
            content.heightAnchor.constraint(equalToConstant: 24),
            status.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 12),
            status.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -5),
            status.heightAnchor.constraint(equalToConstant: 16),
        ])
        counter.install(in: content, status: status)
        counter.setEnabled(true)
        counter.recordSubmission(); counter.recordSubmission(); counter.refresh()
        content.layoutSubtreeIfNeeded()
        check("fps_enabled_counts_paints_and_reserves_center", counter.label.stringValue == "2 FPS" && counter.timer?.isValid == true
            && abs(counter.label.frame.midX - content.bounds.midX) < 0.1
            && status.alignmentRect(forFrame: status.frame).maxX + 7.9 <= counter.label.alignmentRect(forFrame: counter.label.frame).minX
            && status.frame.maxX <= counter.label.frame.minX && counter.label.hitTest(.zero) == nil)
        seconds = 11.01; counter.refresh()
        check("fps_idle_refresh_counts_no_extra_frames", counter.label.stringValue == "0 FPS")
        let reopened = FPSChromeCounter(defaults: defaults, clock: { seconds })
        check("fps_preference_survives_reopen", reopened.enabled && !reopened.label.isHidden)
        reopened.setEnabled(false)
        counter.setEnabled(false); content.layoutSubtreeIfNeeded()
        check("fps_disabled_stops_timer_and_restores_status_width", counter.timer == nil && counter.label.isHidden
            && abs(status.alignmentRect(forFrame: status.frame).maxX - (content.bounds.maxX - 12)) < 0.1 && !defaults.bool(forKey: preferenceKey))
        return results
    }
}

final class Browser: NSObject, NSWindowDelegate {
    let window: NSWindow
    let address = NSTextField()
    let status = NSTextField(labelWithString: "")
    let canvas = Canvas()
    let scroll = NSScrollView()
    private let fpsCounter = FPSChromeCounter()
    private let back = NSButton(title: "←", target: nil, action: nil)
    private let forward = NSButton(title: "→", target: nil, action: nil)
    private let reload = NSButton(title: "↻", target: nil, action: nil)
    private let engine: UnsafeMutableRawPointer
    private var generation: UInt64 = 0
    private var activeFetch: ResourceFetch?
    private var wakeTimer: Timer?
    private var pumpScheduled = false
    private var history: [String] = []
    private var historyIndex = -1
    private var totalBytes = 0
    private var resourceQueue: [Resource] = []
    private var decodedImagePixels: [String: UInt64] = [:]
    private var loading = false
    private var documentURL: URL?
    private var runtimeState = "finished"
    private var runtimeDiagnostics: [String] = []
    private var documentReady = false
    private var renderedGeneration: UInt64 = 0
    private var frameCount = 0
    private var firstPaintMs: Double?
    private var readyPaintMs: Double?
    private var firstPaintUnixSeconds: Double?
    private var readyPaintUnixSeconds: Double?
    private var selfTestStarted = false
    private var metricsStarted = false
    private var tests: [[String: Any]] = []

    override init() {
        PageTextStyle.preloadDefaultAxes()
        guard let engine = mantle_create() else { fatalError("Could not create Mantle runtime") }
        self.engine = engine
        window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1100, height: 780), styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        super.init()
        window.delegate = self
        window.appearance = NSAppearance(named: .aqua)
        window.contentView = WindowContent(frame: NSRect(x: 0, y: 0, width: 1100, height: 780))
        window.title = "Mantle"
        window.minSize = NSSize(width: 480, height: 320)
        window.center()
        canvas.browser = self
        setupViews()
        window.contentView?.layoutSubtreeIfNeeded()
        if !CommandLine.arguments.contains("--offscreen-test") && !CommandLine.arguments.contains("--offscreen") {
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
        if CommandLine.arguments.contains("--self-test") || CommandLine.arguments.contains("--offscreen-test") || CommandLine.arguments.contains("--metrics") {
            DispatchQueue.main.asyncAfter(deadline: .now() + 20) { [weak self] in
                guard let self, self.readyPaintMs == nil else { return }
                self.tests.append(["name": "first_gpu_frame_available", "passed": false,
                                   "error": self.canvas.lastError ?? "No visible GPU frame; the window may be occluded or the Mac locked"])
                self.finishSelfTest()
            }
        }
    }
    deinit { activeFetch?.cancel(); wakeTimer?.invalidate(); mantle_destroy(engine) }

    func beginSpatialFrame(viewport: CGRect, seconds: Double) throws -> Bool {
        let rect = MantleGpuRect(x: Float(viewport.minX), y: Float(viewport.minY), width: Float(viewport.width), height: Float(viewport.height))
        let result: SpatialResult? = decoded(mantle_spatial_begin(engine, rect, seconds))
        if result?.pendingLayout == true {
            scheduleFrame()
            return false
        }
        guard result?.ok == true else {
            throw GPUFailure(message: result?.error ?? "Relative geometry could not begin a paint frame")
        }
        return true
    }
    var spatialStatistics: [String: Double] { decoded(mantle_spatial_statistics(engine)) ?? [:] }
    func spatialWeights(node: UInt64, points: [CGPoint]) throws -> [CGFloat] {
        let samples = points.map { MantlePoint(x: Float($0.x), y: Float($0.y)) }
        let result: SpatialResult? = samples.withUnsafeBufferPointer { decoded(mantle_spatial_weights(engine, node, $0.baseAddress, $0.count)) }
        guard let weights = result?.weights, weights.count == points.count else {
            throw GPUFailure(message: result?.error ?? "Spatial font-weight evaluation failed")
        }
        return weights.map { CGFloat($0) }
    }
    func relativeGeometry(space: String, target: String = "", node: UInt64 = 0, point: CGPoint) throws -> [String: Double] {
        let result: SpatialResult? = space.withCString { space in target.withCString { target in
            decoded(mantle_relative_query(engine, space, target, node, MantlePoint(x: Float(point.x), y: Float(point.y))))
        } }
        guard let value = result?.value else { throw GPUFailure(message: result?.error ?? "Relative geometry query failed") }
        return value
    }

    private func setupViews() {
        guard let content = window.contentView else { return }
        back.target = self; back.action = #selector(goBack)
        forward.target = self; forward.action = #selector(goForward)
        reload.target = self; reload.action = #selector(reloadPage)
        back.setAccessibilityLabel("Back")
        forward.setAccessibilityLabel("Forward")
        reload.setAccessibilityLabel("Reload")
        for button in [back, forward, reload] { button.isBordered = false; button.font = .systemFont(ofSize: 20, weight: .medium); button.contentTintColor = .labelColor }
        address.target = self; address.action = #selector(addressEntered)
        address.placeholderString = "HTTPS address"
        address.setAccessibilityLabel("Address")
        address.bezelStyle = .roundedBezel
        address.font = .systemFont(ofSize: 14)
        let toolbar = NSStackView(views: [back, forward, reload, address])
        toolbar.orientation = .horizontal
        toolbar.spacing = 8
        toolbar.edgeInsets = NSEdgeInsets(top: 8, left: 12, bottom: 8, right: 12)
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = false
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        scroll.backgroundColor = .white
        scroll.documentView = canvas
        scroll.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(scrollChanged), name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        status.font = .systemFont(ofSize: 11)
        status.textColor = .secondaryLabelColor
        status.lineBreakMode = .byTruncatingTail
        for view in [toolbar, scroll, status] {
            view.translatesAutoresizingMaskIntoConstraints = false
            content.addSubview(view)
        }
        NSLayoutConstraint.activate([
            toolbar.topAnchor.constraint(equalTo: content.topAnchor), toolbar.leadingAnchor.constraint(equalTo: content.leadingAnchor), toolbar.trailingAnchor.constraint(equalTo: content.trailingAnchor), toolbar.heightAnchor.constraint(equalToConstant: 48),
            scroll.topAnchor.constraint(equalTo: toolbar.bottomAnchor), scroll.leadingAnchor.constraint(equalTo: content.leadingAnchor), scroll.trailingAnchor.constraint(equalTo: content.trailingAnchor), scroll.bottomAnchor.constraint(equalTo: status.topAnchor, constant: -4),
            status.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 12), status.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -5), status.heightAnchor.constraint(equalToConstant: 16),
            back.widthAnchor.constraint(equalToConstant: 30), forward.widthAnchor.constraint(equalToConstant: 30), reload.widthAnchor.constraint(equalToConstant: 30),
        ])
        fpsCounter.install(in: content, status: status)
        updateHistoryButtons()
    }
    var showFPSCounter: Bool { fpsCounter.enabled }
    func setShowFPSCounter(_ enabled: Bool) { fpsCounter.setEnabled(enabled) }
    @objc private func addressEntered() {
        var text = address.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "https://" + text }
        navigate(text)
    }
    @objc private func goBack() { if historyIndex > 0 { historyIndex -= 1; navigate(history[historyIndex], recordHistory: false) } }
    @objc private func goForward() { if historyIndex + 1 < history.count { historyIndex += 1; navigate(history[historyIndex], recordHistory: false) } }
    @objc private func reloadPage() { if let documentURL { navigate(documentURL.absoluteString, recordHistory: false) } }
    private func updateHistoryButtons() { back.isEnabled = historyIndex > 0; forward.isEnabled = historyIndex + 1 < history.count }
    @objc private func scrollChanged(_ notification: Notification) { canvas.invalidate() }
    func gpuFailed(_ message: String) { status.stringValue = "GPU renderer: \(message)" }
    func windowDidResize(_ notification: Notification) { scheduleFrame() }
    func windowWillClose(_ notification: Notification) { NSApp.terminate(nil) }

    private func validURL(_ url: URL) -> Bool {
        (url.scheme?.lowercased() == "https" && url.host != nil) || (url.scheme == "mantle" && url.host == "fixture")
    }
    private func sameOrigin(_ left: URL, _ right: URL) -> Bool {
        left.scheme?.lowercased() == right.scheme?.lowercased() && left.host?.lowercased() == right.host?.lowercased() && (left.port ?? 443) == (right.port ?? 443)
    }
    func navigate(_ value: String, recordHistory: Bool = true) {
        generation += 1
        let current = generation
        mantle_cancel(engine)
        activeFetch?.cancel(); activeFetch = nil
        wakeTimer?.invalidate(); wakeTimer = nil
        resourceQueue.removeAll()
        canvas.clear()
        decodedImagePixels.removeAll()
        documentReady = false
        totalBytes = 0
        loading = true
        status.stringValue = "Loading…"
        address.stringValue = value
        guard let url = URL(string: value), validURL(url) else {
            showError("Only HTTPS and bundled mantle://fixture/ pages are supported", url: value)
            return
        }
        documentURL = url
        if recordHistory {
            history = Array(history.prefix(historyIndex + 1))
            history.append(value)
            historyIndex = history.count - 1
        }
        updateHistoryButtons()
        fetch(url, limit: maximumDocumentBytes, allow: { [weak self] in self?.validURL($0) == true }) { [weak self] result in
            guard let self, self.generation == current else { return }
            switch result {
            case .failure(let error): self.showError(error.localizedDescription, url: value)
            case .success(let (data, effectiveURL)):
                guard let html = sourceText(data) else { self.showError("Document must be UTF-8 and contain no NUL characters", url: value); return }
                self.documentURL = effectiveURL
                self.address.stringValue = effectiveURL.absoluteString
                let opened: OpenResult? = decoded(mantle_open(self.engine, effectiveURL.absoluteString, html))
                if let error = opened?.error { self.showError(error, url: value); return }
                guard let opened else { self.showError("Document engine returned an invalid response", url: value); return }
                self.documentReady = true
                let resources = opened.resources ?? []
                if resources.count > 256 { self.reportError("Resource count limit exceeded; loading first 256 resources") }
                self.resourceQueue = Array(resources.prefix(256)).enumerated().sorted {
                    let rank = ["stylesheet": 0, "image": 1, "rustscript": 2]
                    let left = rank[$0.element.kind] ?? 3, right = rank[$1.element.kind] ?? 3
                    return left == right ? $0.offset < $1.offset : left < right
                }.map(\.element)
                self.scroll.contentView.scroll(to: .zero)
                self.scheduleFrame()
                self.loadNext(current)
            }
        }
    }
    private func fetch(_ url: URL, limit: Int, allow: @escaping (URL) -> Bool, completion: @escaping (Result<(Data, URL), Error>) -> Void) {
        let current = generation
        let deliver: (Result<(Data, URL), Error>) -> Void = { [weak self] result in
            guard let self, self.generation == current else { return }
            completion(result)
        }
        guard allow(url) else { deliver(.failure(NSError(domain: "Mantle", code: 7, userInfo: [NSLocalizedDescriptionKey: "Resource origin rejected"]))); return }
        if url.scheme == "mantle" {
            do {
                guard let root = Bundle.main.resourceURL?.appendingPathComponent("fixtures") else { throw NSError(domain: "Mantle", code: 9) }
                let encoded = URLComponents(url: url, resolvingAgainstBaseURL: false)?.percentEncodedPath.lowercased() ?? ""
                guard !encoded.contains("%2f"), !encoded.contains("%5c") else { throw NSError(domain: "Mantle", code: 10, userInfo: [NSLocalizedDescriptionKey: "Encoded path separator rejected"]) }
                let components = url.path.split(separator: "/").map(String.init)
                guard !components.contains(where: { $0 == ".." || $0 == "." || $0.contains("\\") || $0.contains("\0") }) else { throw NSError(domain: "Mantle", code: 10, userInfo: [NSLocalizedDescriptionKey: "Fixture path traversal rejected"]) }
                var file = root
                for component in components { file.appendPathComponent(component) }
                if url.path.hasSuffix("/") { file.appendPathComponent("index.html") }
                let resolved = file.standardizedFileURL.resolvingSymlinksInPath()
                guard resolved.path.hasPrefix(root.standardizedFileURL.resolvingSymlinksInPath().path + "/") else { throw NSError(domain: "Mantle", code: 11) }
                let handle = try FileHandle(forReadingFrom: resolved)
                defer { try? handle.close() }
                let data = try handle.read(upToCount: min(limit, maximumNavigationBytes - totalBytes) + 1) ?? Data()
                guard consumeBytes(data.count, generation: current) else { throw NSError(domain: "Mantle", code: 8, userInfo: [NSLocalizedDescriptionKey: "Navigation resource budget exceeded"]) }
                guard data.count <= limit else { throw NSError(domain: "Mantle", code: 12, userInfo: [NSLocalizedDescriptionKey: "Fixture byte limit exceeded"]) }
                deliver(.success((data, url)))
            } catch { deliver(.failure(error)) }
        } else {
            activeFetch = ResourceFetch(url: url, limit: min(limit, maximumNavigationBytes - totalBytes), allowed: allow, consume: { [weak self] in self?.consumeBytes($0, generation: current) == true }, completion: deliver)
        }
    }
    private func consumeBytes(_ count: Int, generation current: UInt64) -> Bool {
        guard current == generation else { return false }
        if count > maximumNavigationBytes - totalBytes { totalBytes = maximumNavigationBytes; return false }
        totalBytes += count
        return true
    }
    private func loadNext(_ current: UInt64) {
        guard generation == current else { return }
        if totalBytes >= maximumNavigationBytes {
            resourceQueue.removeAll(); loading = false
            reportError("Navigation resource budget exhausted")
            scheduleFrame()
            return
        }
        guard !resourceQueue.isEmpty else { loading = false; scheduleFrame(); return }
        let resource = resourceQueue.removeFirst()
        if resource.kind == "image", canvas.images[resource.url] != nil { DispatchQueue.main.async { [weak self] in self?.loadNext(current) }; return }
        guard let url = URL(string: resource.url), let origin = documentURL, sameOrigin(url, origin), validURL(url) else {
            reportError("Blocked cross-origin resource: \(resource.url)")
            DispatchQueue.main.async { [weak self] in self?.loadNext(current) }
            return
        }
        let limit = resource.kind == "image" ? maximumResourceBytes : maximumCodeBytes
        fetch(url, limit: limit, allow: { [weak self] in self?.sameOrigin($0, origin) == true && self?.validURL($0) == true }) { [weak self] result in
            guard let self, self.generation == current else { return }
            switch result {
            case .failure(let error): self.reportError("\(resource.kind): \(error.localizedDescription)")
            case .success(let (data, _)):
                if resource.kind == "image" {
                    if let image = self.decodePNG(data, cacheKey: resource.url) { do { try self.canvas.installImage(image, url: resource.url) } catch { self.gpuFailed(error.localizedDescription) } }
                    else { self.reportError("Image rejected: PNG required, 4M pixels per image and 8M per document") }
                } else if let source = sourceText(data) {
                    if resource.kind == "stylesheet" { _ = mantle_add_style_for(self.engine, resource.url, source) }
                    else if resource.kind == "rustscript" { _ = mantle_set_script(self.engine, source) }
                    else { self.reportError("Unsupported resource kind: \(resource.kind)") }
                } else { self.reportError("Resource must be UTF-8 and contain no NUL characters: \(resource.url)") }
            }
            self.scheduleFrame()
            DispatchQueue.main.async { [weak self] in self?.loadNext(current) }
        }
    }
    private func decodePNG(_ data: Data, cacheKey: String? = nil) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetType(source) as String? == UTType.png.identifier,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.uint64Value,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.uint64Value,
              width > 0, height > 0, width <= maximumImagePixels, height <= maximumImagePixels,
              width <= maximumImagePixels / height else { return nil }
        let pixels = width * height
        let oldPixels = cacheKey.flatMap { decodedImagePixels[$0] } ?? 0
        let usedPixels = decodedImagePixels.values.reduce(0, +) - oldPixels
        guard pixels <= 8_000_000 - usedPixels,
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
        if let cacheKey { decodedImagePixels[cacheKey] = pixels }
        return image
    }
    private func showError(_ message: String, url: String) {
        loading = false
        let escaped = message.replacingOccurrences(of: "&", with: "&amp;").replacingOccurrences(of: "<", with: "&lt;").replacingOccurrences(of: ">", with: "&gt;")
        let _: OpenResult? = decoded(mantle_open(engine, "mantle://fixture/error/", "<html><head><title>Unable to load page</title></head><body><h1>Unable to load page</h1><p>\(escaped)</p></body></html>"))
        documentReady = true
        reportError(message)
        scheduleFrame()
    }
    private func reportError(_ message: String) { mantle_error(engine, message); status.stringValue = message }
    @discardableResult func sendEvent(_ node: UInt64, _ kind: String, _ value: String, _ key: String) -> Bool {
        let accepted = mantle_event(engine, node, kind, value, key) == 1
        scheduleFrame()
        return accepted
    }
    func inputRejected() { reportError("Input must contain no NUL and fit within 8192 UTF-8 bytes"); scheduleFrame() }
    private func scheduleFrame() {
        guard !pumpScheduled else { return }
        pumpScheduled = true
        DispatchQueue.main.async { [weak self] in self?.pump() }
    }
    private func pump() {
        pumpScheduled = false
        wakeTimer?.invalidate(); wakeTimer = nil
        guard documentReady else { return }
        let viewport = scroll.contentSize
        guard let result: FrameResult = decoded(mantle_frame_styled(engine, Float(viewport.width), Float(viewport.height), measureStyledText)) else {
            status.stringValue = "Invalid renderer response"
            return
        }
        frameCount += 1
        runtimeState = result.runtimeState
        runtimeDiagnostics = result.diagnostics
        if let scene = result.scene {
            canvas.install(scene, viewport: viewport)
            renderedGeneration = generation
            window.title = scene.title.isEmpty ? "Mantle" : "\(scene.title) — Mantle"
        }
        refreshStatus()
        if result.runtimeState == "runnable" { scheduleFrame() }
        else if result.runtimeState == "waiting", let delay = result.nextWakeMs {
            wakeTimer = Timer.scheduledTimer(withTimeInterval: max(0.001, delay / 1000), repeats: false) { [weak self] _ in self?.scheduleFrame() }
        }
        if !loading, readyPaintMs == nil { canvas.invalidate() }
    }
    func didPaint() {
        fpsCounter.recordSubmission()
        refreshStatus()
        if firstPaintMs == nil, canvas.scene != nil {
            firstPaintUnixSeconds = Date().timeIntervalSince1970
            firstPaintMs = (ProcessInfo.processInfo.systemUptime - applicationEntryTime) * 1000
        }
        if readyPaintMs == nil, !loading, canvas.scene != nil, runtimeState != "runnable" {
            readyPaintUnixSeconds = Date().timeIntervalSince1970
            readyPaintMs = (ProcessInfo.processInfo.systemUptime - applicationEntryTime) * 1000
        }
        triggerModesIfReady()
    }
    private func refreshStatus() {
        status.stringValue = canvas.lastError ?? runtimeDiagnostics.last ?? canvas.scene?.diagnostics.last ?? (loading ? "Loading…" : "Ready")
    }
    private func triggerModesIfReady() {
        guard !loading, canvas.scene != nil, readyPaintMs != nil, runtimeState != "runnable" else { return }
        if (CommandLine.arguments.contains("--self-test") || CommandLine.arguments.contains("--offscreen-test")), !selfTestStarted {
            selfTestStarted = true
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in self?.runSelfTest() }
        }
        if (CommandLine.arguments.contains("--metrics") || CommandLine.arguments.contains("--startup-only")), !metricsStarted {
            metricsStarted = true
            DispatchQueue.main.asyncAfter(deadline: .now() + (CommandLine.arguments.contains("--startup-only") ? 0 : 0.5)) { [weak self] in self?.measureIdle() }
        }
    }

    private func runSelfTest() {
        // Native AppKit actions and drawing run in the displayed application.
        // This records deterministic fixture evidence, not physical user input.
        let origin = URL(string: "https://example.com/page")!
        tests.append(["name": "subresource_policy_rejects_cross_origin", "passed": !sameOrigin(origin, URL(string: "https://example.org/style.css")!)])
        tests.append(["name": "resource_policy_rejects_http", "passed": !validURL(URL(string: "http://example.com/style.css")!)])
        for (name, address, limit) in [
            ("fixture_rejects_traversal", "mantle://fixture/../Cargo.toml", maximumResourceBytes),
            ("fixture_rejects_encoded_separator", "mantle://fixture/counter%2findex.html", maximumResourceBytes),
            ("fixture_read_enforces_byte_limit", "mantle://fixture/counter/index.html", 8),
        ] {
            let beforeBytes = totalBytes
            fetch(URL(string: address)!, limit: limit, allow: { [weak self] in self?.validURL($0) == true }) { [weak self] result in
                if case .failure = result { self?.tests.append(["name": name, "passed": true]) }
                else { self?.tests.append(["name": name, "passed": false]) }
                if name == "fixture_read_enforces_byte_limit", let self {
                    self.tests.append(["name": "failed_resource_charged_to_navigation_budget", "passed": self.totalBytes > beforeBytes])
                }
            }
        }
        tests.append(["name": "image_rejects_invalid_png", "passed": decodePNG(Data("not a PNG".utf8)) == nil])
        if let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 16384, pixelsHigh: 1, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 16384 * 4, bitsPerPixel: 32), let pixels = bitmap.bitmapData {
            memset(pixels, 255, 16384 * 4)
            do {
                guard let png = bitmap.representation(using: .png, properties: [:]), let image = decodePNG(png) else { throw GPUFailure(message: "Skinny PNG decode failed") }
                try canvas.installImage(image, url: "mantle://fixture/test-wide.png")
                tests.append(["name": "gpu_tiles_skinny_png_within_pixel_budget", "passed": canvas.images["mantle://fixture/test-wide.png"]?.count == 3])
            } catch { tests.append(["name": "gpu_tiles_skinny_png_within_pixel_budget", "passed": false, "error": error.localizedDescription]) }
        } else { tests.append(["name": "gpu_tiles_skinny_png_within_pixel_budget", "passed": false]) }
        tests.append(["name": "source_rejects_nul_before_c_abi", "passed": sourceText(Data("console.log(1);\0invalid suffix".utf8)) == nil])
        tests.append(contentsOf: GPUTextInput.runSemanticChecks())
        tests.append(contentsOf: PageTextStyle.runChecks())
        tests.append(contentsOf: Canvas.runAnimationVisibilityChecks())
        let framesBeforeFPSChecks = frameCount
        let submissionsBeforeFPSChecks = (canvas.statistics["renderer"] as? [String: Any])?["submissions"] as? Int
        tests.append(contentsOf: FPSChromeCounter.runChecks())
        tests.append(["name": "fps_settings_checks_do_not_advance_page_or_gpu", "passed": frameCount == framesBeforeFPSChecks
            && submissionsBeforeFPSChecks != nil
            && (canvas.statistics["renderer"] as? [String: Any])?["submissions"] as? Int == submissionsBeforeFPSChecks])
        let initial = canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? []
        if let button = canvas.controls.values.compactMap({ $0 as? GPUActionControl }).first(where: { $0.title == "Add one" }) {
            button.performClick(nil)
            tests.append(["name": "native_counter_button_action", "dispatched": true])
        } else { tests.append(["name": "native_counter_button_action", "dispatched": false]) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in
            guard let self else { return }
            let after = self.canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? []
            self.tests.append(["name": "counter_scene_changed", "passed": initial != after, "before": initial, "after": after])
            self.exportEvidence("counter")
            if let link = self.canvas.controls.values.compactMap({ $0 as? GPUActionControl }).first(where: { $0.title == "Open the form" }) { link.performClick(nil) }
            else { self.tests.append(["name": "native_link", "passed": false]); self.navigate("mantle://fixture/form/index.html") }
            self.waitUntilReady { [weak self] in self?.testForm() }
        }
    }
    private func waitUntilReady(_ attempt: Int = 0, _ action: @escaping () -> Void) {
        if !loading, renderedGeneration == generation, canvas.scene?.url == documentURL?.absoluteString, runtimeState != "runnable" { action(); return }
        if attempt >= 100 { tests.append(["name": "fixture_ready", "passed": false]); finishSelfTest(); return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in self?.waitUntilReady(attempt + 1, action) }
    }
    private func testForm() {
        guard let field = canvas.controls.values.compactMap({ $0 as? GPUTextInput }).first else {
            tests.append(["name": "native_form", "passed": false]); testScroll(); return
        }
        window.makeFirstResponder(field)
        tests.append(["name": "native_input_accessibility_label", "passed": field.accessibilityLabel() == "Your name"])
        let identity = ObjectIdentifier(field)
        field.insertText("Mantle native input", replacementRange: NSRange(location: 0, length: field.stringValue.utf16.count))
        let beforeDeferredPaint = frameCount
        let paintedDirtyLayout = canvas.renderNow() // Intentionally race a repaint against the queued input layout.
        tests.append(["name": "dirty_layout_repaint_is_deferred", "passed": !paintedDirtyLayout && canvas.lastError == nil && frameCount == beforeDeferredPaint])
        do {
            try canvas.capturePNG(to: reportDirectory().appendingPathComponent("unexpected-stale-capture.png"))
            tests.append(["name": "dirty_layout_capture_rejected", "passed": false])
        } catch {
            tests.append(["name": "dirty_layout_capture_rejected", "passed": canvas.lastError == nil && frameCount == beforeDeferredPaint])
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in
            guard let self else { return }
            let reused = self.canvas.controls.values.contains { ObjectIdentifier($0) == identity }
            self.tests.append(["name": "focused_input_reused", "passed": reused && field.isFocused])
            self.tests.append(["name": "native_input_updates_document", "passed": self.canvas.scene?.items.contains { $0.text == "Hello, Mantle native input" } == true])
            self.tests.append(["name": "dirty_layout_message_clears_after_paint", "passed": !self.status.stringValue.contains("requires a current layout") && self.canvas.lastError == nil])
            field.doCommand(by: #selector(NSResponder.insertNewline(_:)))
            self.exportEvidence("form")
            if let clear = self.canvas.controls.values.compactMap({ $0 as? GPUActionControl }).first(where: { $0.title == "Clear name" }) { clear.performClick(nil) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in
                guard let self else { return }
                let displayed = field.displayValue
                self.tests.append(["name": "focused_input_clear_updates_editor", "passed": displayed.isEmpty && self.canvas.scene?.items.contains { $0.text.trimmingCharacters(in: .whitespaces) == "Hello," } == true])
                // A rejected oversized input must restore the last accepted value.
                field.insertText(String(repeating: "a", count: 8193), replacementRange: NSRange(location: 0, length: field.displayValue.utf16.count))
                self.tests.append(["name": "native_input_byte_limit_restores_value", "passed": field.displayValue.isEmpty])
                field.insertText("safe\0suffix", replacementRange: NSRange(location: 0, length: field.displayValue.utf16.count))
                self.tests.append(["name": "native_input_rejects_nul", "passed": field.displayValue.isEmpty])
                self.exportEvidence("form-cleared")
                self.testScroll()
            }
        }
    }
    private func testScroll() {
        navigate("mantle://fixture/scroll/index.html")
        waitUntilReady { [weak self] in
            guard let self else { return }
            let maximum = max(0, self.canvas.frame.height - self.scroll.contentSize.height)
            self.scroll.contentView.scroll(to: NSPoint(x: 0, y: maximum))
            self.scroll.reflectScrolledClipView(self.scroll.contentView)
            self.tests.append(["name": "native_scroll", "passed": maximum > 0 && self.scroll.contentView.bounds.minY > 0, "scrollY": self.scroll.contentView.bounds.minY])
            self.exportEvidence("scroll")
            self.goBack()
            self.waitUntilReady { [weak self] in
                guard let self else { return }
                self.tests.append(["name": "history_back", "passed": self.address.stringValue.contains("/form/")])
                self.goForward()
                self.waitUntilReady { [weak self] in
                    guard let self else { return }
                    self.tests.append(["name": "history_forward", "passed": self.address.stringValue.contains("/scroll/")])
                    self.testPendingNavigation()
                }
            }
        }
    }
    private func testPendingNavigation() {
        navigate("mantle://fixture/pending/index.html")
        waitUntilReady { [weak self] in
            guard let self else { return }
            let oldTimer = self.wakeTimer
            let oldNode = self.canvas.scene?.items.first?.id ?? 0
            let timerWasPending = oldTimer?.isValid == true
            self.navigate("mantle://fixture/image/index.html")
            let staleRejected = mantle_event(self.engine, oldNode, "click", "", "") == 0
            self.tests.append(["name": "navigation_cancels_pending_native_timer", "passed": timerWasPending && oldTimer?.isValid == false])
            self.tests.append(["name": "navigation_rejects_old_node_event", "passed": staleRejected])
            self.waitUntilReady { [weak self] in
                guard let self else { return }
                self.tests.append(["name": "native_png_decoded", "passed": !self.canvas.images.isEmpty])
                self.exportEvidence("image")
                let oldIDs = Set(self.canvas.scene?.items.map(\.id) ?? [])
                self.reload.performClick(nil)
                self.waitUntilReady { [weak self] in
                    guard let self else { return }
                    let newIDs = Set(self.canvas.scene?.items.map(\.id) ?? [])
                    self.tests.append(["name": "native_reload_replaces_document", "passed": oldIDs.isDisjoint(with: newIDs) && !newIDs.isEmpty])
                    self.testGPUFixture()
                }
            }
        }
    }
    private func testGPUFixture() {
        navigate("mantle://fixture/gpu/index.html")
        waitUntilReady { [weak self] in
            guard let self else { return }
            let directory = self.reportDirectory()
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let frames = self.frameCount
            for scale: CGFloat in [1, 2] {
                do {
                    let url = directory.appendingPathComponent("gpu-\(Int(scale))x.png")
                    try self.canvas.capturePNG(to: url, scale: scale)
                    let source = CGImageSourceCreateWithURL(url as CFURL, nil)
                    let properties = source.flatMap { CGImageSourceCopyPropertiesAtIndex($0, 0, nil) as? [CFString: Any] }
                    let width = (properties?[kCGImagePropertyPixelWidth] as? NSNumber)?.intValue ?? 0
                    let height = (properties?[kCGImagePropertyPixelHeight] as? NSNumber)?.intValue ?? 0
                    self.tests.append(["name": "gpu_capture_\(Int(scale))x", "passed": width == Int((self.scroll.contentSize.width * scale).rounded()) && height == Int((self.scroll.contentSize.height * scale).rounded()), "width": width, "height": height])
                } catch { self.tests.append(["name": "gpu_capture_\(Int(scale))x", "passed": false, "error": error.localizedDescription]) }
            }
            self.canvas.renderNow()
            self.tests.append(["name": "gpu_repaint_does_not_step_vm", "passed": frames == self.frameCount])
            self.tests.append(["name": "page_controls_have_no_native_painter", "passed": self.canvas.controls.values.allSatisfy { $0 is GPUTextInput || $0 is GPUActionControl }])
            self.tests.append(contentsOf: self.canvas.cacheChecks())
            self.exportEvidence("gpu")
            self.testCSSEssentials()
        }
    }
    private func testCSSEssentials() {
        navigate("mantle://fixture/css-essentials/index.html")
        waitUntilReady { [weak self] in
            guard let self else { return }
            let items = self.canvas.scene?.items ?? []
            self.tests.append(["name": "css_fixture_no_diagnostics", "passed": self.canvas.scene?.diagnostics.isEmpty == true])
            self.tests.append(["name": "css_typography_reaches_gpu_scene", "passed": items.contains { $0.kind == "text" && $0.textAlign == "center" }
                && items.contains { $0.kind == "text" && $0.direction == "rtl" }
                && items.contains { $0.kind == "text" && $0.fontFamily == ["monospace"] }
                && items.contains { $0.kind == "text" && $0.lineHeight == 28 }])
            let directory = self.reportDirectory()
            for scale: CGFloat in [1, 2] {
                do {
                    try self.canvas.capturePNG(to: directory.appendingPathComponent("css-essentials-\(Int(scale))x.png"), scale: scale)
                    self.tests.append(["name": "css_gpu_capture_\(Int(scale))x", "passed": true])
                } catch { self.tests.append(["name": "css_gpu_capture_\(Int(scale))x", "passed": false, "error": error.localizedDescription]) }
            }
            self.exportEvidence("css-essentials")
            let before = self.frameCount
            let maximum = max(0, self.canvas.frame.height - self.scroll.contentSize.height)
            self.scroll.contentView.scroll(to: NSPoint(x: 0, y: maximum))
            self.scroll.reflectScrolledClipView(self.scroll.contentView)
            self.exportEvidence("css-essentials-scrolled")
            self.tests.append(["name": "css_scroll_cached_scene", "passed": maximum > 0 && before == self.frameCount])
            if let input = self.canvas.controls.values.compactMap({ $0 as? GPUTextInput }).first {
                self.window.makeFirstResponder(input)
                input.moveToEndOfLine(nil)
                let content = items.first { $0.id == input.nodeID }?.textRect ?? .zero
                self.tests.append(["name": "css_input_content_geometry", "passed": abs(input.textClipRect.width - content.width) < 0.1
                    && input.caretRect.minX <= input.textClipRect.maxX && input.style?.align == "right"])
            }
            let oldWidth = self.canvas.scene?.width ?? 0
            self.window.setContentSize(NSSize(width: 760, height: 720))
            self.waitUntilResized(from: oldWidth)
        }
    }
    private func waitUntilResized(from oldWidth: Double, attempt: Int = 0) {
        if let scene = canvas.scene, scene.width != oldWidth && abs(scene.width - scroll.contentSize.width) < 1 {
            tests.append(["name": "css_resize_reflows_scene", "passed": scene.diagnostics.isEmpty])
            scroll.contentView.scroll(to: .zero)
            scroll.reflectScrolledClipView(scroll.contentView)
            exportEvidence("css-essentials-resized")
            testCalcFixture()
        } else if attempt >= 50 {
            tests.append(["name": "css_resize_reflows_scene", "passed": false]); finishSelfTest()
        } else {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in self?.waitUntilResized(from: oldWidth, attempt: attempt + 1) }
        }
    }
    private func testCalcFixture() {
        navigate("mantle://fixture/calc/index.html")
        waitUntilReady { [weak self] in
            guard let self else { return }
            self.tests.append(["name": "calc_fixture_no_diagnostics", "passed": self.canvas.scene?.diagnostics.isEmpty == true])
            self.tests.append(["name": "calc_fixture_executed_in_layout", "passed": (self.canvas.scene?.calcStatistics?["evaluations"] ?? 0) > 0
                && self.canvas.scene?.calcStatistics?["errors"] == 0])
            let samples = self.canvas.scene?.items.filter { $0.kind == "text" } ?? []
            func width(_ text: String) -> Double { samples.first { $0.text == text }?.width ?? -1 }
            self.tests.append(["name": "calc_recursive_and_loop_geometry", "passed": width("Recursion · 168px") == 168 && width("Loop · 168px") == 168])
            self.tests.append(["name": "calc_container_percentage_geometry", "passed": width("Standard calc(100% - 2rem)") == 368
                && width("Rustscript returns the same length") == 368])
            self.tests.append(["name": "calc_scalar_line_height", "passed": samples.contains { $0.text.hasPrefix("A small loop returns") && $0.lineHeight == 24 }])
            for scale: CGFloat in [1, 2] {
                do {
                    try self.canvas.capturePNG(to: self.reportDirectory().appendingPathComponent("calc-\(Int(scale))x.png"), scale: scale)
                    self.tests.append(["name": "calc_gpu_capture_\(Int(scale))x", "passed": true])
                } catch { self.tests.append(["name": "calc_gpu_capture_\(Int(scale))x", "passed": false, "error": error.localizedDescription]) }
            }
            self.exportEvidence("calc")
            let frames = self.frameCount
            let stats = self.canvas.scene?.calcStatistics
            self.scroll.contentView.scroll(to: NSPoint(x: 0, y: max(0, self.canvas.frame.height - self.scroll.contentSize.height)))
            self.scroll.reflectScrolledClipView(self.scroll.contentView)
            self.canvas.renderNow()
            self.tests.append(["name": "calc_repaint_reuses_layout", "passed": frames == self.frameCount && stats == self.canvas.scene?.calcStatistics])
            self.exportEvidence("calc-scrolled")
            let oldWidth = self.canvas.scene?.width ?? 0
            self.window.setContentSize(NSSize(width: 900, height: 720))
            self.waitUntilCalcResized(from: oldWidth)
        }
    }
    private func waitUntilCalcResized(from oldWidth: Double, attempt: Int = 0) {
        if let scene = canvas.scene, scene.width != oldWidth && abs(scene.width - scroll.contentSize.width) < 1 {
            let fluid = scene.items.first { $0.kind == "text" && $0.text == "50vw − 1rem" }
            tests.append(["name": "calc_resize_recomputes_viewport", "passed": scene.diagnostics.isEmpty
                && abs((fluid?.width ?? -1) - (scene.width * 0.5 - 16)) < 1 && (scene.calcStatistics?["evaluations"] ?? 0) > 0])
            scroll.contentView.scroll(to: .zero)
            scroll.reflectScrolledClipView(scroll.contentView)
            exportEvidence("calc-resized")
            testSpatialFixture()
        } else if attempt >= 50 {
            tests.append(["name": "calc_resize_recomputes_viewport", "passed": false]); finishSelfTest()
        } else {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in self?.waitUntilCalcResized(from: oldWidth, attempt: attempt + 1) }
        }
    }
    private func testSpatialFixture() {
        navigate("mantle://fixture/spatial/index.html")
        waitUntilReady { [weak self] in
            guard let self, let scene = self.canvas.scene else { return }
            let samples = scene.items.filter { $0.kind == "text" }
            self.tests.append(["name": "spatial_fixture_no_diagnostics", "passed": scene.diagnostics.isEmpty, "diagnostics": scene.diagnostics])
            self.tests.append(["name": "spatial_numeric_weight_and_effect_metadata", "passed": samples.contains { $0.fontWeight == 350 }
                && samples.contains { $0.spatialWeight && !$0.animatedWeight } && samples.contains { $0.animatedWeight }])
            let boxes = scene.items.filter { $0.kind == "box" }
            self.tests.append(["name": "spatial_relative_lengths", "passed": boxes.contains { abs($0.width - 120) < 0.1 && $0.height == 24 }
                && boxes.contains { abs($0.width - scene.width * 0.5) < 0.1 && $0.height == 24 }])
            let directory = self.reportDirectory()
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let frameCalls = self.frameCount
            do {
                for scale: CGFloat in [1,2] {
                    try self.canvas.capturePNG(to: directory.appendingPathComponent("spatial-\(Int(scale))x.png"), scale: scale, effectTimeOverride: 0)
                    self.tests.append(["name": "spatial_gpu_capture_\(Int(scale))x", "passed": true])
                }
                let first = directory.appendingPathComponent("spatial-time-zero.png")
                let second = directory.appendingPathComponent("spatial-time-two.png")
                try self.canvas.capturePNG(to: first, scale: 1, effectTimeOverride: 0)
                try self.canvas.capturePNG(to: second, scale: 1, effectTimeOverride: 2)
                let different = try Data(contentsOf: first) != Data(contentsOf: second)
                let textStats = self.canvas.statistics["text"] as? [String: Any] ?? [:]
                self.tests.append(["name": "spatial_clock_changes_gpu_pixels_without_vm_frame", "passed": different && self.frameCount == frameCalls
                    && (textStats["outlineEntries"] as? Int ?? 0) > 0])
                if let flow = samples.first(where: { $0.text == "Thin on the left. Bold on the right." }) {
                    let rect = try self.relativeGeometry(space: "erel", node: flow.id, point: .zero)
                    let midpoint = CGPoint(x: (rect["left"] ?? 0) + (rect["width"] ?? 0) / 2,
                                           y: (rect["top"] ?? 0) + (rect["height"] ?? 0) / 2)
                    let relative = try self.relativeGeometry(space: "erel", target: "flow", node: flow.id, point: midpoint)
                    self.tests.append(["name": "spatial_native_query_self_and_identifier", "passed": relative["x"] == 0.5 && relative["y"] == 0.5])
                    let weights = try self.spatialWeights(node: flow.id, points: [CGPoint(x: rect["left"]!, y: midpoint.y), CGPoint(x: rect["left"]! + rect["width"]!, y: midpoint.y)])
                    self.tests.append(["name": "spatial_core_weights_reach_native", "passed": weights == [150,900]])
                } else { self.tests.append(["name": "spatial_native_query_self_and_identifier", "passed": false]) }
                for time in 0..<16 { self.canvas.renderNow(scaleOverride: 1, effectTimeOverride: Double(time) / 8) }
                let finalStats = self.canvas.statistics["text"] as? [String: Any] ?? [:]
                self.tests.append(["name": "spatial_intermediate_outlines_bounded", "passed": (finalStats["outlineBytes"] as? Int ?? Int.max) <= 4 * 1_048_576
                    && (finalStats["glyphAtlasBytes"] as? Int ?? Int.max) <= 16 * 1_048_576 && self.canvas.lastError == nil])
                self.scroll.contentView.scroll(to: CGPoint(x: 0, y: min(160, max(0, self.canvas.bounds.height - self.scroll.contentSize.height))))
                self.scroll.reflectScrolledClipView(self.scroll.contentView)
                self.canvas.renderNow(effectTimeOverride: 0)
                let visible = self.scroll.contentView.bounds
                let point = CGPoint(x: visible.midX, y: visible.midY)
                let view = try self.relativeGeometry(space: "vrel", point: point)
                let document = try self.relativeGeometry(space: "drel", point: point)
                self.tests.append(["name": "spatial_scroll_query_coordinates", "passed": view["x"] == 0.5 && view["y"] == 0.5
                    && document["height"] == scene.contentHeight && self.frameCount == frameCalls])
                if let input = self.canvas.controls.values.compactMap({ $0 as? GPUTextInput }).first {
                    self.scroll.contentView.scroll(to: CGPoint(x: 0, y: max(0, input.convert(input.bounds, to: self.canvas).minY - 50)))
                    self.scroll.reflectScrolledClipView(self.scroll.contentView)
                    self.window.makeFirstResponder(input)
                    input.setSelection(NSRange(location: 0, length: 6))
                    let caret = input.caretRect
                    self.canvas.renderNow(effectTimeOverride: 0)
                    self.canvas.renderNow(effectTimeOverride: 2)
                    self.tests.append(["name": "spatial_input_reference_geometry_stable", "passed": input.caretRect == caret
                        && input.selectedRange() == NSRange(location: 0, length: 6) && self.canvas.lastError == nil])
                }
                try self.canvas.capturePNG(to: directory.appendingPathComponent("spatial-scrolled-input.png"), effectTimeOverride: 1)
            } catch { self.tests.append(["name": "spatial_fixture_integration", "passed": false, "error": error.localizedDescription]) }
            self.exportEvidence("spatial")
            self.testWeightStressFixture()
        }
    }
    private func testWeightStressFixture() {
        navigate("mantle://fixture/weight-stress/index.html")
        waitUntilReady { [weak self] in
            guard let self, let scene = self.canvas.scene else { return }
            self.tests.append(["name": "weight_stress_fixture_no_diagnostics", "passed": scene.diagnostics.isEmpty, "diagnostics": scene.diagnostics])
            let directory = self.reportDirectory()
            let frameCalls = self.frameCount
            do {
                let files = ["weight-stress-zero.png", "weight-stress-before.png", "weight-stress-next.png"]
                for (name,time) in zip(files,[0.0,0.0099,0.01]) {
                    try self.canvas.capturePNG(to: directory.appendingPathComponent(name), scale: 1, effectTimeOverride: time)
                }
                let pixels = try files.map { try Data(contentsOf: directory.appendingPathComponent($0)) }
                self.tests.append(["name": "weight_gradient_randomizes_at_ten_milliseconds", "passed": pixels[0] == pixels[1] && pixels[1] != pixels[2] && self.frameCount == frameCalls])
                let before = (self.canvas.statistics["renderer"] as? [String: Any])?["submissions"] as? Int
                self.canvas.renderNow(scaleOverride: 1, effectTimeOverride: 0.0101, animationOnly: true)
                let after = self.canvas.statistics["renderer"] as? [String: Any] ?? [:]
                self.tests.append(["name": "weight_gradient_identical_animation_skips_gpu_submission", "passed": before != nil && before == after["submissions"] as? Int
                    && (after["unchanged_skips"] as? Int ?? 0) > 0])
                var durations: [Double] = []
                for index in 0..<120 {
                    let began = ProcessInfo.processInfo.systemUptime
                    self.canvas.renderNow(scaleOverride: 1, effectTimeOverride: Double(index) * 0.01)
                    durations.append((ProcessInfo.processInfo.systemUptime - began) * 1000)
                    if let error = self.canvas.lastError { throw GPUFailure(message: error) }
                }
                durations.sort()
                let rendererStats = self.canvas.statistics["renderer"] as? [String: Any] ?? [:]
                let textStats = self.canvas.statistics["text"] as? [String: Any] ?? [:]
                self.tests.append(["name": "weight_gradient_120_updates_bounded", "passed": self.frameCount == frameCalls
                    && self.spatialStatistics["errors"] == 0 && (rendererStats["outline_buffer_bytes"] as? Int ?? Int.max) <= 4 * 1_048_576
                    && (textStats["outlineEvictions"] as? UInt64 ?? 0) > 0, "frames": 120, "requestedUpdatesPerSecond": 100,
                    "cpuPreparationAndSubmissionMs": ["median": durations[60], "p95": durations[114], "maximum": durations[119]],
                    "statistics": self.canvas.statistics])
                try self.canvas.capturePNG(to: directory.appendingPathComponent("weight-stress-2x.png"), scale: 2, effectTimeOverride: 0.01)
            } catch { self.tests.append(["name": "weight_gradient_stress_integration", "passed": false, "error": error.localizedDescription]) }
            self.exportEvidence("weight-stress")
            self.window.setContentSize(NSSize(width: 760, height: 680))
            self.canvas.renderNow()
            self.waitUntilWeightResized(from: scene.width)
        }
    }
    private func waitUntilWeightResized(from oldWidth: Double, attempt: Int = 0) {
        if let scene = canvas.scene, scene.width != oldWidth && abs(scene.width - scroll.contentSize.width) < 1 {
            canvas.renderNow(effectTimeOverride: 0.01)
            tests.append(["name": "weight_gradient_resize_has_current_geometry", "passed": scene.diagnostics.isEmpty && canvas.lastError == nil
                && !status.stringValue.contains("requires a current layout")])
            exportEvidence("weight-stress-resized")
            finishSelfTest()
        } else if attempt >= 50 {
            tests.append(["name": "weight_gradient_resize_has_current_geometry", "passed": false]); finishSelfTest()
        } else { DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in self?.waitUntilWeightResized(from: oldWidth, attempt: attempt + 1) } }
    }
    private func reportDirectory() -> URL {
        URL(fileURLWithPath: ProcessInfo.processInfo.environment["MANTLE_REPORT_DIR"] ?? NSTemporaryDirectory() + "mantle-native-report", isDirectory: true)
    }
    private func footprint() -> UInt64? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let result = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count) }
        }
        return result == KERN_SUCCESS ? info.phys_footprint : nil
    }
    private func exportEvidence(_ name: String) {
        let directory = reportDirectory()
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        do { try canvas.capturePNG(to: directory.appendingPathComponent("\(name).png")) }
        catch { tests.append(["name": "gpu_capture_\(name)", "passed": false, "error": error.localizedDescription]) }
        let evidence: [String: Any] = ["url": address.stringValue, "title": window.title, "texts": canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? [], "diagnostics": canvas.scene?.diagnostics ?? [], "status": status.stringValue, "contentHeight": canvas.scene?.contentHeight ?? 0, "viewportHeight": scroll.contentSize.height, "controls": canvas.controls.count, "gpu": canvas.statistics, "calc": canvas.scene?.calcStatistics ?? [:], "capture": "GPU viewport readback through the page pipeline"]
        if let data = try? JSONSerialization.data(withJSONObject: evidence, options: [.prettyPrinted, .sortedKeys]) { try? data.write(to: directory.appendingPathComponent("\(name).json")) }
    }
    private func finishSelfTest() {
        let directory = reportDirectory()
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let result: [String: Any] = ["tests": tests, "firstPaintMs": firstPaintMs ?? -1, "readyPaintMs": readyPaintMs ?? -1, "firstPaintUnixSeconds": firstPaintUnixSeconds ?? 0, "readyPaintUnixSeconds": readyPaintUnixSeconds ?? 0, "startupMeasurement": "Swift entry to first submitted GPU frame, excluding loader time; submission is not physical display presentation", "physicalFootprintBytes": footprint() ?? 0, "frameCalls": frameCount, "gpu": canvas.statistics, "physicalUserInteractionVerified": false, "nativeWindowActionsVerified": !CommandLine.arguments.contains("--offscreen-test") && readyPaintMs != nil && tests.allSatisfy { ($0["passed"] as? Bool) ?? ($0["dispatched"] as? Bool) ?? false }, "nativeSurfaceSubmissionVerified": !CommandLine.arguments.contains("--offscreen-test") && readyPaintMs != nil, "offscreenOnly": CommandLine.arguments.contains("--offscreen-test"), "runtime": "Mantle document-owned Rustscript VM", "renderer": "wgpu 29.0.4 / Metal; CoreText glyph atlas"]
        if let data = try? JSONSerialization.data(withJSONObject: result, options: [.prettyPrinted, .sortedKeys]) { try? data.write(to: directory.appendingPathComponent("self-test.json")) }
        let failed = tests.contains { ($0["passed"] as? Bool) == false || ($0["dispatched"] as? Bool) == false }
        if failed { exit(1) }
        NSApp.terminate(nil)
    }
    private func cpuTime() -> Double {
        var usage = rusage()
        guard getrusage(RUSAGE_SELF, &usage) == 0 else { return 0 }
        return Double(usage.ru_utime.tv_sec + usage.ru_stime.tv_sec) + Double(usage.ru_utime.tv_usec + usage.ru_stime.tv_usec) / 1_000_000
    }
    private func measureIdle() {
        let startCPU = cpuTime()
        let startWall = ProcessInfo.processInfo.systemUptime
        let startFrames = frameCount
        let startGPU = canvas.statistics
        let startMemory = footprint() ?? 0
        let configuredSeconds = ProcessInfo.processInfo.environment["MANTLE_METRICS_SECONDS"] ?? ProcessInfo.processInfo.environment["MANTLE_METRICS_IDLE_SECONDS"] ?? "30"
        let seconds = CommandLine.arguments.contains("--startup-only") ? 0 : min(60, max(0, Double(configuredSeconds) ?? 30))
        Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            guard let self else { return }
            let wall = ProcessInfo.processInfo.systemUptime - startWall
            let cpu = self.cpuTime() - startCPU
            let report: [String: Any] = [
                "measurementScope": CommandLine.arguments.contains("--offscreen") ? "offscreen-metal-2x" : "window-metal",
                "fpsCounterEnabled": fpsCounter.enabled,
                "url": self.address.stringValue, "firstPaintMs": self.firstPaintMs ?? -1,
                "readyPaintMs": self.readyPaintMs ?? -1,
                "firstPaintUnixSeconds": self.firstPaintUnixSeconds ?? 0,
                "readyPaintUnixSeconds": self.readyPaintUnixSeconds ?? 0,
                "startupMeasurement": "Swift entry to first submitted GPU frame, excluding loader time; submission is not physical display presentation",
                "physicalFootprintBeforeIdleBytes": startMemory,
                "physicalFootprintAfterIdleBytes": self.footprint() ?? 0,
                "idleWallSeconds": wall, "idleCpuSeconds": cpu,
                "idleCpuPercentOneCore": cpu / wall * 100,
                "gpuBeforeIdle": startGPU, "gpuAfterIdle": self.canvas.statistics,
                "frameCallsBeforeIdle": startFrames, "frameCallsAfterIdle": self.frameCount,
                "runtimeState": self.runtimeState,
                "diagnostics": self.canvas.scene?.diagnostics ?? [],
            ]
            let directory = self.reportDirectory()
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            if let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) { try? data.write(to: directory.appendingPathComponent("metrics.json")) }
            self.exportEvidence("metrics-scene")
            NSApp.terminate(nil)
        }
    }
}

private final class AppDelegate: NSObject, NSApplicationDelegate {
    private var browser: Browser?
    private var settingsPanel: NSPanel?
    private var fpsCheckbox: NSButton?
    @objc private func showSettings() {
        if settingsPanel == nil {
            let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 380, height: 128), styleMask: [.titled, .closable], backing: .buffered, defer: false)
            panel.title = "Settings"
            panel.isReleasedWhenClosed = false
            panel.isFloatingPanel = false
            let checkbox = NSButton(checkboxWithTitle: "Show FPS counter", target: self, action: #selector(toggleFPSCounter(_:)))
            let detail = NSTextField(wrappingLabelWithString: "Show the page’s rendering rate at the bottom center of the browser window.")
            detail.font = .systemFont(ofSize: 12)
            detail.textColor = .secondaryLabelColor
            if let content = panel.contentView {
                for view in [checkbox, detail] { view.translatesAutoresizingMaskIntoConstraints = false; content.addSubview(view) }
                NSLayoutConstraint.activate([
                    checkbox.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 20),
                    checkbox.topAnchor.constraint(equalTo: content.topAnchor, constant: 22),
                    detail.leadingAnchor.constraint(equalTo: checkbox.leadingAnchor),
                    detail.topAnchor.constraint(equalTo: checkbox.bottomAnchor, constant: 10),
                    detail.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -20),
                ])
            }
            fpsCheckbox = checkbox; settingsPanel = panel
            panel.center()
        }
        fpsCheckbox?.state = browser?.showFPSCounter == true ? .on : .off
        settingsPanel?.makeKeyAndOrderFront(nil)
    }
    @objc private func toggleFPSCounter(_ sender: NSButton) { browser?.setShowFPSCounter(sender.state == .on) }
    func applicationDidFinishLaunching(_ notification: Notification) {
        browser = Browser()
        let menu = NSMenu()
        let appItem = NSMenuItem()
        menu.addItem(appItem)
        let appMenu = NSMenu()
        let settings = appMenu.addItem(withTitle: "Settings…", action: #selector(showSettings), keyEquivalent: ",")
        settings.target = self
        settings.keyEquivalentModifierMask = .command
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: "Quit Mantle", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu
        let editItem = NSMenuItem()
        menu.addItem(editItem)
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        editMenu.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        editItem.submenu = editMenu
        NSApp.mainMenu = menu
        let args = CommandLine.arguments
        let initial: String
        if let index = args.firstIndex(of: "--url"), index + 1 < args.count { initial = args[index + 1] }
        else { initial = "mantle://fixture/counter/index.html" }
        browser?.navigate(initial)
    }
}

@main
private struct MantleApplication {
    static func main() {
        applicationEntryTime = ProcessInfo.processInfo.systemUptime
        let application = NSApplication.shared
        let delegate = AppDelegate()
        application.delegate = delegate
        application.setActivationPolicy(.regular)
        withExtendedLifetime(delegate) {
            application.run()
        }
    }
}
