import UIKit
import ImageIO
import UniformTypeIdentifiers

private var iosApplicationEntryTime = 0.0

@main
final class MantleIOSApplication: UIResponder, UIApplicationDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        iosApplicationEntryTime = ProcessInfo.processInfo.systemUptime
        PageTextStyle.preloadDefaultAxes()
        return true
    }
    func application(_ application: UIApplication, configurationForConnecting connectingSceneSession: UISceneSession, options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: "Mantle", sessionRole: connectingSceneSession.role)
        configuration.delegateClass = MantleSceneDelegate.self
        return configuration
    }
}

final class MantleSceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    private var browser: IOSBrowser?
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let browser = IOSBrowser()
        browser.initialAddress = connectionOptions.urlContexts.first?.url.absoluteString
        let window = UIWindow(windowScene: scene)
        window.rootViewController = browser
        self.browser = browser
        self.window = window
        window.makeKeyAndVisible()
    }
    func sceneDidBecomeActive(_ scene: UIScene) { browser?.setAppActive(true) }
    func sceneWillResignActive(_ scene: UIScene) { browser?.setAppActive(false) }
    func sceneDidEnterBackground(_ scene: UIScene) { browser?.enteredBackground() }
    func scene(_ scene: UIScene, openURLContexts URLContexts: Set<UIOpenURLContext>) {
        if let url = URLContexts.first?.url { browser?.navigate(url.absoluteString) }
    }
}

/// UIKit owns browser chrome and scrolling. All document pixels are submitted
/// through IOSCanvas; the first milestone has no native page input painter.
final class IOSBrowser: UIViewController, UIScrollViewDelegate, UITextFieldDelegate {
    var initialAddress: String?
    let scroll = UIScrollView()
    let canvas = IOSCanvas(frame: .zero)
    private let address = UITextField()
    private let status = UILabel()
    private let fpsLabel = UILabel()
    private let backButton = UIButton(type: .system)
    private let reloadButton = UIButton(type: .system)
    private let settingsButton = UIButton(type: .system)
    private let engine: UnsafeMutableRawPointer
    private var generation: UInt64 = 0
    private var renderedGeneration: UInt64 = 0
    private var activeFetch: ResourceFetch?
    private var wakeTimer: Timer?
    private var fpsTimer: Timer?
    private var fpsMeter = SubmissionFPSMeter()
    private var fullStatusWidth: NSLayoutConstraint?
    private var compactStatusWidth: NSLayoutConstraint?
    private var history: [String] = []
    private var historyIndex = -1
    private var documentURL: URL?
    private var resumeNavigation: String?
    private var resourceQueue: [Resource] = []
    private var decodedImagePixels: [String: UInt64] = [:]
    private var totalBytes = 0
    private var loading = false
    private var documentReady = false
    private var pumpScheduled = false
    private var appActive = false
    var isAppActive: Bool { appActive }
    private var initialNavigationStarted = false
    private var lastViewport = CGSize.zero
    private var runtimeState = "finished"
    private var runtimeDiagnostics: [String] = []
    private(set) var frameCount = 0
    private var firstPaintMilliseconds: Double?
    private var readyPaintMilliseconds: Double?
    private var selfTestStarted = false
    private var selfTestFinished = false
    private var tests: [[String: Any]] = []
    private var capturedArtifacts: [String] = []
    private var selfTesting: Bool { CommandLine.arguments.contains("--self-test") }
    private var showFPSCounter: Bool { UserDefaults.standard.bool(forKey: "showFPSCounter") }

    init() {
        guard let engine = mantle_create() else { fatalError("Could not create Mantle runtime") }
        self.engine = engine
        super.init(nibName: nil, bundle: nil)
    }
    required init?(coder: NSCoder) { fatalError("Storyboard initialization is unsupported") }
    deinit {
        activeFetch?.cancel()
        wakeTimer?.invalidate()
        fpsTimer?.invalidate()
        mantle_destroy(engine)
    }
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        canvas.browser = self
        setupChrome()
    }
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        appActive = view.window?.windowScene?.activationState == .foregroundActive
        configureFPSTimer()
        guard !initialNavigationStarted else { return }
        initialNavigationStarted = true
        let args = CommandLine.arguments
        let initial = initialAddress ?? args.firstIndex(of: "--url").flatMap { index in index + 1 < args.count ? args[index + 1] : nil } ?? "mantle://fixture/counter/index.html"
        navigate(initial)
        if selfTesting {
            DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
                guard let self, !self.selfTestFinished else { return }
                self.record("self_test_completed_before_deadline", false, details: self.canvas.lastError ?? self.status.text ?? "No GPU frame")
                self.finishSelfTests()
            }
        }
    }
    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        let size = scroll.bounds.size
        if size.width > 0, size.height > 0, size != lastViewport {
            lastViewport = size
            scheduleFrame()
            canvas.invalidate()
        }
    }
    func setAppActive(_ active: Bool) {
        appActive = active
        guard isViewLoaded else { return }
        configureFPSTimer()
        if active {
            if let pending = resumeNavigation {
                resumeNavigation = nil
                navigate(pending, recordHistory: false)
            } else {
                scheduleFrame()
                canvas.invalidate()
            }
        } else {
            wakeTimer?.invalidate(); wakeTimer = nil
            canvas.suspendAnimation()
        }
    }
    func enteredBackground() {
        // A partially downloaded navigation is restarted coherently on return;
        // completed documents retain their DOM and paused native wake services.
        guard loading else { return }
        resumeNavigation = documentURL?.absoluteString
        generation &+= 1
        activeFetch?.cancel(); activeFetch = nil
        resourceQueue.removeAll()
        loading = false
        documentReady = false
        mantle_cancel(engine)
    }

    private func setupChrome() {
        backButton.setImage(UIImage(systemName: "chevron.backward"), for: .normal)
        reloadButton.setImage(UIImage(systemName: "arrow.clockwise"), for: .normal)
        settingsButton.setImage(UIImage(systemName: "gearshape"), for: .normal)
        backButton.accessibilityLabel = "Back"
        reloadButton.accessibilityLabel = "Reload"
        settingsButton.accessibilityLabel = "Settings"
        backButton.addTarget(self, action: #selector(goBack), for: .touchUpInside)
        reloadButton.addTarget(self, action: #selector(reloadPage), for: .touchUpInside)
        settingsButton.addTarget(self, action: #selector(showSettings), for: .touchUpInside)
        address.borderStyle = .roundedRect
        address.placeholder = "HTTPS address"
        address.accessibilityLabel = "Address"
        address.font = .systemFont(ofSize: 14)
        address.keyboardType = .URL
        address.returnKeyType = .go
        address.autocorrectionType = .no
        address.autocapitalizationType = .none
        address.clearButtonMode = .whileEditing
        address.delegate = self
        let toolbar = UIStackView(arrangedSubviews: [backButton, reloadButton, address, settingsButton])
        toolbar.axis = .horizontal
        toolbar.spacing = 8
        toolbar.alignment = .center
        for button in [backButton, reloadButton, settingsButton] {
            button.widthAnchor.constraint(equalToConstant: 30).isActive = true
            button.heightAnchor.constraint(equalToConstant: 44).isActive = true
        }
        scroll.delegate = self
        scroll.backgroundColor = .white
        scroll.contentInsetAdjustmentBehavior = .never
        scroll.alwaysBounceHorizontal = false
        scroll.showsHorizontalScrollIndicator = false
        scroll.keyboardDismissMode = .onDrag
        scroll.addSubview(canvas)
        status.font = .systemFont(ofSize: 10)
        status.textColor = .secondaryLabel
        status.lineBreakMode = .byTruncatingTail
        status.accessibilityIdentifier = "browserStatus"
        fpsLabel.font = .monospacedDigitSystemFont(ofSize: 11, weight: .medium)
        fpsLabel.textColor = .secondaryLabel
        fpsLabel.textAlignment = .center
        fpsLabel.text = "0 FPS"
        fpsLabel.accessibilityLabel = "GPU submissions per second"
        fpsLabel.accessibilityIdentifier = "gpuFPSCounter"
        fpsLabel.isUserInteractionEnabled = false
        for subview in [toolbar, scroll, status, fpsLabel] {
            subview.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(subview)
        }
        let safe = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            toolbar.topAnchor.constraint(equalTo: safe.topAnchor),
            toolbar.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 8),
            toolbar.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -8),
            toolbar.heightAnchor.constraint(equalToConstant: 48),
            scroll.topAnchor.constraint(equalTo: toolbar.bottomAnchor),
            scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            scroll.bottomAnchor.constraint(equalTo: status.topAnchor, constant: -3),
            status.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 8),
            status.bottomAnchor.constraint(equalTo: safe.bottomAnchor, constant: -3),
            status.heightAnchor.constraint(equalToConstant: 20),
            fpsLabel.centerXAnchor.constraint(equalTo: safe.centerXAnchor),
            fpsLabel.bottomAnchor.constraint(equalTo: status.bottomAnchor),
            fpsLabel.widthAnchor.constraint(equalToConstant: 86),
            fpsLabel.heightAnchor.constraint(equalTo: status.heightAnchor),
        ])
        fullStatusWidth = status.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -8)
        compactStatusWidth = status.trailingAnchor.constraint(equalTo: fpsLabel.leadingAnchor, constant: -4)
        applyFPSPreference()
        updateHistory()
    }
    func textFieldShouldReturn(_ textField: UITextField) -> Bool {
        var value = (textField.text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if !value.contains("://") { value = "https://" + value }
        view.endEditing(true)
        navigate(value)
        return true
    }
    @objc private func goBack() {
        guard historyIndex > 0 else { return }
        historyIndex -= 1
        navigate(history[historyIndex], recordHistory: false)
    }
    @objc private func reloadPage() {
        if let documentURL { navigate(documentURL.absoluteString, recordHistory: false) }
    }
    @objc private func showSettings() {
        let panel = UIAlertController(title: "Mantle Settings", message: "The counter shows GPU submissions during the last second. Display presentation can differ.", preferredStyle: .actionSheet)
        panel.addAction(UIAlertAction(title: showFPSCounter ? "Hide FPS counter" : "Show FPS counter", style: .default) { [weak self] _ in
            guard let self else { return }
            UserDefaults.standard.set(!self.showFPSCounter, forKey: "showFPSCounter")
            self.applyFPSPreference()
        })
        panel.addAction(UIAlertAction(title: "Cancel", style: .cancel))
        panel.popoverPresentationController?.sourceView = settingsButton
        panel.popoverPresentationController?.sourceRect = settingsButton.bounds
        present(panel, animated: true)
    }
    private func applyFPSPreference() {
        fpsLabel.isHidden = !showFPSCounter
        fullStatusWidth?.isActive = !showFPSCounter
        compactStatusWidth?.isActive = showFPSCounter
        fpsMeter = SubmissionFPSMeter()
        fpsLabel.text = "0 FPS"
        configureFPSTimer()
    }
    private func configureFPSTimer() {
        fpsTimer?.invalidate(); fpsTimer = nil
        guard appActive, showFPSCounter else { return }
        let timer = Timer(timeInterval: 0.25, repeats: true) { [weak self] _ in
            guard let self else { return }
            self.fpsLabel.text = "\(self.fpsMeter.value(at: ProcessInfo.processInfo.systemUptime)) FPS"
        }
        RunLoop.main.add(timer, forMode: .common)
        fpsTimer = timer
    }
    private func updateHistory() { backButton.isEnabled = historyIndex > 0 }
    func scrollViewDidScroll(_ scrollView: UIScrollView) { canvas.invalidate() }
    func activate(_ item: PaintItem) {
        guard item.kind != "input" else { inputEditingPending(); return }
        _ = sendEvent(item.id, "click", "", "")
        if item.kind == "link", !item.href.isEmpty { navigate(item.href) }
    }
    func inputEditingPending() {
        let message = "Text input editing is not available in this iPhone prototype yet."
        status.text = message
        guard presentedViewController == nil else { return }
        let notice = UIAlertController(title: "Text editing", message: message, preferredStyle: .alert)
        notice.addAction(UIAlertAction(title: "OK", style: .default))
        present(notice, animated: true)
    }

    func beginSpatialFrame(viewport: CGRect, seconds: Double) throws -> Bool {
        let bounds = MantleGpuRect(x: Float(viewport.minX), y: Float(viewport.minY), width: Float(viewport.width), height: Float(viewport.height))
        let result: SpatialResult? = decoded(mantle_spatial_begin(engine, bounds, seconds))
        if result?.pendingLayout == true { scheduleFrame(); return false }
        guard result?.ok == true else { throw GPUFailure(message: result?.error ?? "Relative geometry could not begin a paint frame") }
        return true
    }
    func spatialWeights(node: UInt64, points: [CGPoint]) throws -> [CGFloat] {
        let samples = points.map { MantlePoint(x: Float($0.x), y: Float($0.y)) }
        let result: SpatialResult? = samples.withUnsafeBufferPointer { decoded(mantle_spatial_weights(engine, node, $0.baseAddress, $0.count)) }
        guard let weights = result?.weights, weights.count == points.count else { throw GPUFailure(message: result?.error ?? "Spatial font-weight evaluation failed") }
        return weights.map { CGFloat($0) }
    }
    var spatialStatistics: [String: Double] { decoded(mantle_spatial_statistics(engine)) ?? [:] }
    private func relativeGeometry(_ space: String, point: CGPoint) throws -> [String: Double] {
        let result: SpatialResult? = space.withCString { space in
            decoded(mantle_relative_query(engine, space, "", 0, MantlePoint(x: Float(point.x), y: Float(point.y))))
        }
        guard let value = result?.value else { throw GPUFailure(message: result?.error ?? "Relative query failed") }
        return value
    }
    @discardableResult func sendEvent(_ node: UInt64, _ kind: String, _ value: String, _ key: String) -> Bool {
        let accepted = mantle_event(engine, node, kind, value, key) == 1
        scheduleFrame()
        return accepted
    }
    func gpuFailed(_ message: String) { status.text = "GPU renderer: \(message)" }
    private func reportError(_ message: String) { mantle_error(engine, message); status.text = message }
    private func refreshStatus() {
        if let failure = canvas.lastError { gpuFailed(failure) }
        else if let message = runtimeDiagnostics.last ?? canvas.scene?.diagnostics.last { status.text = message }
        else { status.text = loading ? "Loading…" : "" }
    }
    private func scheduleFrame() {
        guard !pumpScheduled else { return }
        pumpScheduled = true
        DispatchQueue.main.async { [weak self] in self?.pump() }
    }
    private func pump() {
        pumpScheduled = false
        wakeTimer?.invalidate(); wakeTimer = nil
        let viewport = scroll.bounds.size
        guard appActive, documentReady, viewport.width > 0, viewport.height > 0 else { return }
        guard let result: FrameResult = decoded(mantle_frame_styled(engine, Float(viewport.width), Float(viewport.height), measureStyledText)) else {
            status.text = "Invalid native frame response"
            return
        }
        frameCount += 1
        runtimeState = result.runtimeState
        runtimeDiagnostics = result.diagnostics
        if let scene = result.scene {
            canvas.install(scene, viewport: viewport)
            scroll.contentSize = CGSize(width: viewport.width, height: max(viewport.height, CGFloat(scene.contentHeight)))
            title = scene.title
            renderedGeneration = generation
        }
        refreshStatus()
        if runtimeState == "runnable" { scheduleFrame() }
        else if runtimeState == "waiting", let delay = result.nextWakeMs {
            let timer = Timer(timeInterval: max(0.001, delay / 1000), repeats: false) { [weak self] _ in self?.scheduleFrame() }
            RunLoop.main.add(timer, forMode: .common)
            wakeTimer = timer
        }
        if !loading, readyPaintMilliseconds == nil { canvas.invalidate() }
    }
    func didPaint() {
        fpsMeter.record(at: ProcessInfo.processInfo.systemUptime)
        refreshStatus()
        if firstPaintMilliseconds == nil, canvas.scene != nil { firstPaintMilliseconds = (ProcessInfo.processInfo.systemUptime - iosApplicationEntryTime) * 1000 }
        if !loading, readyPaintMilliseconds == nil, canvas.scene != nil { readyPaintMilliseconds = (ProcessInfo.processInfo.systemUptime - iosApplicationEntryTime) * 1000 }
        if selfTesting, !selfTestStarted, !loading, canvas.scene != nil, renderedGeneration == generation {
            selfTestStarted = true
            Task { @MainActor [weak self] in await self?.runSelfTests() }
        }
    }

    private func validURL(_ url: URL) -> Bool {
        (url.scheme?.lowercased() == "https" && url.host != nil) || (url.scheme == "mantle" && url.host == "fixture")
    }
    private func sameOrigin(_ left: URL, _ right: URL) -> Bool {
        left.scheme?.lowercased() == right.scheme?.lowercased() && left.host?.lowercased() == right.host?.lowercased() && (left.port ?? 443) == (right.port ?? 443)
    }
    func navigate(_ value: String, recordHistory: Bool = true) {
        generation &+= 1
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
        runtimeDiagnostics = []
        status.text = "Loading…"
        address.text = value
        guard let url = URL(string: value), validURL(url) else { showError("Only HTTPS and bundled mantle://fixture/ pages are supported"); return }
        documentURL = url
        if recordHistory {
            history = Array(history.prefix(historyIndex + 1))
            history.append(value)
            if history.count > 128 { history.removeFirst(history.count - 128) }
            historyIndex = history.count - 1
        }
        updateHistory()
        fetch(url, limit: maximumDocumentBytes, allow: { [weak self] in self?.validURL($0) == true }) { [weak self] result in
            guard let self, self.generation == current else { return }
            switch result {
            case .failure(let error): self.showError(error.localizedDescription)
            case .success(let (data, effectiveURL)):
                guard let html = sourceText(data) else { self.showError("Document must be UTF-8 and contain no NUL characters"); return }
                self.documentURL = effectiveURL
                self.address.text = effectiveURL.absoluteString
                let opened: OpenResult? = decoded(mantle_open(self.engine, effectiveURL.absoluteString, html))
                if let error = opened?.error { self.showError(error); return }
                guard let opened else { self.showError("Document engine returned an invalid response"); return }
                self.documentReady = true
                let resources = opened.resources ?? []
                if resources.count > 256 { self.reportError("Resource count limit exceeded; loading first 256 resources") }
                self.resourceQueue = Array(resources.prefix(256)).enumerated().sorted {
                    let rank = ["stylesheet": 0, "image": 1, "rustscript": 2]
                    let left = rank[$0.element.kind] ?? 3, right = rank[$1.element.kind] ?? 3
                    return left == right ? $0.offset < $1.offset : left < right
                }.map(\.element)
                self.scroll.setContentOffset(.zero, animated: false)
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
            activeFetch = ResourceFetch(url: url, limit: min(limit, maximumNavigationBytes - totalBytes), allowed: allow,
                consume: { [weak self] in self?.consumeBytes($0, generation: current) == true }, completion: deliver)
        }
    }
    private func consumeBytes(_ count: Int, generation current: UInt64) -> Bool {
        guard current == generation, count >= 0 else { return false }
        if count > maximumNavigationBytes - totalBytes { totalBytes = maximumNavigationBytes; return false }
        totalBytes += count
        return true
    }
    private func loadNext(_ current: UInt64) {
        guard generation == current else { return }
        if totalBytes >= maximumNavigationBytes {
            resourceQueue.removeAll(); loading = false
            reportError("Navigation resource budget exhausted"); scheduleFrame(); return
        }
        guard !resourceQueue.isEmpty else { loading = false; scheduleFrame(); return }
        let resource = resourceQueue.removeFirst()
        if resource.kind == "image", canvas.images.contains(resource.url) { DispatchQueue.main.async { [weak self] in self?.loadNext(current) }; return }
        guard let url = URL(string: resource.url), let origin = documentURL, sameOrigin(url, origin), validURL(url) else {
            reportError("Blocked cross-origin resource: \(resource.url)")
            DispatchQueue.main.async { [weak self] in self?.loadNext(current) }; return
        }
        let limit = resource.kind == "image" ? maximumResourceBytes : maximumCodeBytes
        fetch(url, limit: limit, allow: { [weak self] in self?.sameOrigin($0, origin) == true && self?.validURL($0) == true }) { [weak self] result in
            guard let self, self.generation == current else { return }
            switch result {
            case .failure(let error): self.reportError("\(resource.kind): \(error.localizedDescription)")
            case .success(let (data, _)):
                if resource.kind == "image" {
                    if let image = self.decodePNG(data, cacheKey: resource.url) {
                        do { try self.canvas.installImage(image, url: resource.url) } catch { self.reportError("GPU image upload: \(error.localizedDescription)") }
                    } else { self.reportError("Image rejected: PNG required, 4M pixels per image and 8M per document") }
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
    private func decodePNG(_ data: Data, cacheKey: String) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetType(source) as String? == UTType.png.identifier,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.uint64Value,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.uint64Value,
              width > 0, height > 0, width <= maximumImagePixels, height <= maximumImagePixels,
              width <= maximumImagePixels / height else { return nil }
        let pixels = width * height
        let used = decodedImagePixels.values.reduce(0, +) - (decodedImagePixels[cacheKey] ?? 0)
        guard pixels <= 8_000_000 - used, let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
        decodedImagePixels[cacheKey] = pixels
        return image
    }
    private func showError(_ message: String) {
        loading = false
        let escaped = message.replacingOccurrences(of: "&", with: "&amp;").replacingOccurrences(of: "<", with: "&lt;").replacingOccurrences(of: ">", with: "&gt;")
        let _: OpenResult? = decoded(mantle_open(engine, "mantle://fixture/error/", "<html><head><title>Unable to load page</title></head><body><h1>Unable to load page</h1><p>\(escaped)</p></body></html>"))
        documentReady = true
        reportError(message)
        scheduleFrame()
    }

    // Deterministic simulator/device harness. Native-dispatched actions and GPU
    // readback are recorded separately from physical touch and editing parity.
    private func record(_ name: String, _ passed: Bool, details: String? = nil) {
        var result: [String: Any] = ["name": name, "passed": passed]
        if let details { result["details"] = details }
        tests.append(result)
    }
    @MainActor private func waitForPage(_ suffix: String) async -> Bool {
        for _ in 0..<200 {
            if selfTestFinished { return false }
            if !loading, renderedGeneration == generation, canvas.scene?.url.hasSuffix(suffix) == true {
                _ = canvas.renderNow()
                return canvas.lastError == nil
            }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return false
    }
    @MainActor private func runSelfTests() async {
        record("initial_document_runtime_no_error", runtimeState != "error", details: runtimeDiagnostics.joined(separator: "; "))
        tests.append(contentsOf: IOSCanvas.runAnimationVisibilityChecks())
        tests.append(contentsOf: PageTextStyle.runChecks())
        navigate("mantle://fixture/counter/index.html")
        guard await waitForPage("counter/index.html") else { record("counter_ready", false); finishSelfTests(); return }
        record("counter_ready", true)
        tests.append(contentsOf: canvas.cacheChecks())
        do { try saveCapture("counter.png"); record("counter_gpu_capture", true) } catch { record("counter_gpu_capture", false, details: error.localizedDescription) }
        if let button = canvas.scene?.items.first(where: { $0.kind == "button" && $0.text == "Add one" }) {
            activate(button)
            try? await Task.sleep(nanoseconds: 100_000_000)
            record("document_rustscript_button_dispatch", canvas.scene?.items.contains(where: { $0.text == "1" }) == true)
        } else { record("document_rustscript_button_dispatch", false) }
        if let link = canvas.scene?.items.first(where: { $0.kind == "link" && $0.href.contains("/scroll/") }) {
            activate(link)
        } else { record("document_link_available", false); navigate("mantle://fixture/scroll/index.html") }
        if await waitForPage("scroll/index.html") {
            let calls = frameCount
            let maximum = max(0, scroll.contentSize.height - scroll.bounds.height)
            scroll.setContentOffset(CGPoint(x: 0, y: min(300, maximum)), animated: false)
            _ = canvas.renderNow()
            record("scroll_changes_gpu_without_vm_frame", maximum > 0 && scroll.contentOffset.y > 0 && frameCount == calls)
            do {
                let relative = try relativeGeometry("vrel", point: CGPoint(x: 0, y: scroll.contentOffset.y))
                record("scroll_relative_origin", abs(relative["y"] ?? 1) < 0.0001)
                try saveCapture("scroll.png")
                record("scroll_gpu_capture", true)
                for scale: CGFloat in [1, 2, 3] {
                    let (width, height, bytes) = try canvas.capture(scale: scale)
                    let expectedWidth = Int((scroll.bounds.width * scale).rounded())
                    let expectedHeight = Int((scroll.bounds.height * scale).rounded())
                    let hasInk = bytes.enumerated().contains { $0.offset % 4 != 3 && $0.element < 200 }
                    record("viewport_gpu_capture_\(Int(scale))x", width == expectedWidth && height == expectedHeight
                        && bytes.count == width * height * 4 && hasInk
                        && CGFloat(height) < scroll.contentSize.height * scale,
                        details: "\(width)×\(height) pixels; viewport \(scroll.bounds.width)×\(scroll.bounds.height) points; document height \(scroll.contentSize.height)")
                }
                _ = canvas.renderNow()
            } catch { record("scroll_gpu_capture", false, details: error.localizedDescription) }
        } else { record("scroll_ready", false) }
        navigate("mantle://fixture/spatial/index.html")
        if await waitForPage("spatial/index.html") {
            record("spatial_scene_no_diagnostics", canvas.scene?.diagnostics.isEmpty == true, details: canvas.scene?.diagnostics.joined(separator: "; "))
            do { try saveCapture("spatial.png"); record("spatial_gpu_capture", true) } catch { record("spatial_gpu_capture", false, details: error.localizedDescription) }
        } else { record("spatial_ready", false) }
        navigate("mantle://fixture/weight-stress/index.html")
        if await waitForPage("weight-stress/index.html") {
            let calls = frameCount
            do {
                var pixels: [[UInt8]] = []
                for time in [0.0, 0.0099, 0.01] {
                    pixels.append(try canvas.capture(effectTimeOverride: time).2)
                }
                record("weight_stops_change_at_100_hz", pixels[0] == pixels[1] && pixels[1] != pixels[2])
                record("weight_animation_does_not_pump_page_vm", frameCount == calls)
                try saveCapture("weight-stress.png")
                record("weight_stress_gpu_capture", true)
            } catch { record("weight_stress_gpu_capture", false, details: error.localizedDescription) }
            setAppActive(false)
            let pausedGPU = gpuSubmissions
            let pausedVM = frameCount
            try? await Task.sleep(nanoseconds: 200_000_000)
            record("controller_inactive_suspends_gpu_vm_and_timers", !isAppActive
                && wakeTimer == nil && fpsTimer == nil
                && (canvas.statistics["animationActive"] as? Bool) == false
                && gpuSubmissions == pausedGPU && frameCount == pausedVM)
            setAppActive(true)
        } else { record("weight_stress_ready", false) }
        navigate("mantle://fixture/counter/index.html")
        let staticReady = await waitForPage("counter/index.html")
        let preference = showFPSCounter
        UserDefaults.standard.set(true, forKey: "showFPSCounter")
        applyFPSPreference()
        record("fps_setting_persists_and_is_bottom_center", UserDefaults.standard.bool(forKey: "showFPSCounter") && !fpsLabel.isHidden && compactStatusWidth?.isActive == true)
        view.layoutIfNeeded()
        try? await Task.sleep(nanoseconds: 200_000_000)
        let idleGPU = gpuSubmissions
        let idleVM = frameCount
        try? await Task.sleep(nanoseconds: 650_000_000)
        record("fps_counter_observes_static_page_without_gpu_or_vm_work", staticReady && fpsTimer != nil
            && gpuSubmissions == idleGPU && frameCount == idleVM,
            details: "650 ms: GPU \(idleGPU)→\(gpuSubmissions), VM \(idleVM)→\(frameCount)")
        UserDefaults.standard.set(preference, forKey: "showFPSCounter")
        applyFPSPreference()
        finishSelfTests()
    }
    private var gpuSubmissions: UInt64 {
        ((canvas.statistics["renderer"] as? [String: Any])?["submissions"] as? NSNumber)?.uint64Value ?? 0
    }
    private var reportDirectory: URL {
        FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("Artifacts", isDirectory: true)
    }
    private func saveCapture(_ name: String) throws {
        let (width, height, bytes) = try canvas.capture()
        try FileManager.default.createDirectory(at: reportDirectory, withIntermediateDirectories: true)
        guard let provider = CGDataProvider(data: Data(bytes) as CFData),
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let image = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4, space: space, bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue), provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent),
              let destination = CGImageDestinationCreateWithURL(reportDirectory.appendingPathComponent(name) as CFURL, UTType.png.identifier as CFString, 1, nil) else { throw GPUFailure(message: "Could not create GPU capture PNG") }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { throw GPUFailure(message: "Could not write GPU capture PNG") }
        capturedArtifacts.append(name)
    }
    private func finishSelfTests() {
        guard !selfTestFinished else { return }
        selfTestFinished = true
        let isSimulator: Bool
        #if targetEnvironment(simulator)
        isSimulator = true
        #else
        isSimulator = false
        #endif
        let report: [String: Any] = [
            "platform": "iOS", "simulator": isSimulator, "tests": tests,
            "runID": CommandLine.arguments.firstIndex(of: "--self-test-run-id").flatMap { index in
                index + 1 < CommandLine.arguments.count ? CommandLine.arguments[index + 1] : nil
            } ?? "manual",
            "artifacts": capturedArtifacts,
            "passed": tests.allSatisfy { ($0["passed"] as? Bool) == true },
            "firstGpuSubmissionMs": firstPaintMilliseconds ?? -1,
            "readyGpuSubmissionMs": readyPaintMilliseconds ?? -1,
            "frameCalls": frameCount, "gpu": canvas.statistics, "spatial": spatialStatistics,
            "physicalTouchVerified": false, "textInputParityVerified": false,
            "physicalDeviceExecutionVerified": !isSimulator && tests.allSatisfy { ($0["passed"] as? Bool) == true }, "worldwideDistributionVerified": false,
            "startupMeasurement": "App delegate entry to GPU submission, excluding dynamic loader; not physical display presentation",
            "capture": "GPU viewport readback", "runtime": "Document-owned Rustscript VM",
            "screenScale": view.window?.windowScene?.screen.scale ?? traitCollection.displayScale,
            "systemVersion": UIDevice.current.systemVersion,
            "status": status.text ?? "",
        ]
        do {
            try FileManager.default.createDirectory(at: reportDirectory, withIntermediateDirectories: true)
            let data = try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
            try data.write(to: reportDirectory.appendingPathComponent("self-test.json"), options: .atomic)
            print("Mantle iOS self-test report: \(reportDirectory.path)/self-test.json")
        } catch { status.text = "Could not write self-test report: \(error.localizedDescription)" }
    }
}
