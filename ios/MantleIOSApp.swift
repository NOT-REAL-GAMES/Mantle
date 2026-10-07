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
    private var engineGeneration: UInt64 = 0
    private var renderedGeneration: UInt64 = 0
    private var activeFetch: ResourceFetch?
    private var activeFetchRealmOwned = false
    private var wakeTimer: Timer?
    private var fpsTimer: Timer?
    private var keyboardObserver: NSObjectProtocol?
    private var fpsMeter = SubmissionFPSMeter()
    private var didPaintCount: UInt64 = 0
    private var fullStatusWidth: NSLayoutConstraint?
    private var compactStatusWidth: NSLayoutConstraint?
    private var history: [String] = []
    private var historyIndex = -1
    private var documentURL: URL?
    private var resumeNavigation: String?
    private var resourceQueue: [Resource] = []
    private var decodedImageDimensions: [String: (Int, Int)] = [:]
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
    private var javascriptStatistics: [String: Double] = [:]
    private var resourceEvidence: [[String: Any]] = []
    private(set) var frameCount = 0
    private var firstPaintMilliseconds: Double?
    private var readyPaintMilliseconds: Double?
    private var selfTestStarted = false
    private var selfTestFinished = false
    private var tests: [[String: Any]] = []
    private var capturedArtifacts: [String] = []
    private var test262Evidence: [String: Any]?
    private var selfTesting: Bool { CommandLine.arguments.contains("--self-test") || CommandLine.arguments.contains("--test262") }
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
        if let keyboardObserver { NotificationCenter.default.removeObserver(keyboardObserver) }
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
        let initial = args.contains("--test262") ? test262FixtureAddress : (initialAddress ?? args.firstIndex(of: "--url").flatMap { index in index + 1 < args.count ? args[index + 1] : nil } ?? (args.contains("--html5test") ? "https://html5test.co/" : "mantle://fixture/counter/index.html"))
        navigate(initial)
        if selfTesting {
            let deadline: Double = args.contains("--test262") ? 1200 : (args.contains("--html5test") ? 120 : (args.contains("--drawable-ab") ? 50 : 35))
            DispatchQueue.main.asyncAfter(deadline: .now() + deadline) { [weak self] in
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
        mantle_test262_active(engine, active ? 1 : 0)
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
            canvas.suspendInputActivity()
        }
    }
    func enteredBackground() {
        // A partially downloaded navigation is restarted coherently on return;
        // completed documents retain their DOM and paused native wake services.
        guard loading else { return }
        resumeNavigation = documentURL?.absoluteString
        generation &+= 1
        activeFetch?.cancel(); activeFetch = nil; activeFetchRealmOwned = false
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
        // The fixed GPU surface beneath this transparent scroller supplies all
        // page pixels; the scroll document contains only input/accessibility.
        scroll.backgroundColor = .clear
        scroll.isOpaque = false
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
        let paintingSurface = canvas.paintingSurface
        for subview in [toolbar, paintingSurface, scroll, status, fpsLabel] {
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
            paintingSurface.topAnchor.constraint(equalTo: scroll.topAnchor),
            paintingSurface.leadingAnchor.constraint(equalTo: scroll.leadingAnchor),
            paintingSurface.trailingAnchor.constraint(equalTo: scroll.trailingAnchor),
            paintingSurface.bottomAnchor.constraint(equalTo: scroll.bottomAnchor),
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
        keyboardObserver = NotificationCenter.default.addObserver(forName: UIResponder.keyboardWillChangeFrameNotification,
            object: nil, queue: .main) { [weak self] notification in
            guard let self, let frame = notification.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
            let local = self.view.convert(frame, from: nil)
            let overlap = max(0, self.scroll.frame.maxY - local.minY)
            self.scroll.contentInset.bottom = min(self.scroll.bounds.height, overlap)
            self.scroll.verticalScrollIndicatorInsets.bottom = self.scroll.contentInset.bottom
            self.canvas.revealFocusedInput()
            self.canvas.invalidate()
        }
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
        dismissKeyboard()
        historyIndex -= 1
        navigate(history[historyIndex], recordHistory: false)
    }
    @objc private func reloadPage() {
        dismissKeyboard()
        if let documentURL { navigate(documentURL.absoluteString, recordHistory: false) }
    }
    @objc private func showSettings() {
        dismissKeyboard()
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
    func scrollViewWillBeginDragging(_ scrollView: UIScrollView) { canvas.beginNativeScrolling() }
    func scrollViewWillBeginDecelerating(_ scrollView: UIScrollView) { canvas.beginNativeScrolling() }
    func scrollViewDidEndDragging(_ scrollView: UIScrollView, willDecelerate decelerate: Bool) {
        if decelerate { canvas.beginNativeScrolling() }
        else { canvas.endNativeScrolling() }
    }
    func scrollViewDidEndDecelerating(_ scrollView: UIScrollView) { canvas.endNativeScrolling() }
    func scrollViewDidEndScrollingAnimation(_ scrollView: UIScrollView) { canvas.endNativeScrolling() }
    func revealInput(_ rect: CGRect) {
        let insets = scroll.adjustedContentInset
        let visible = scroll.bounds.inset(by: insets)
        var target = scroll.contentOffset
        if rect.minY < visible.minY { target.y += rect.minY - visible.minY }
        else if rect.maxY > visible.maxY { target.y += rect.maxY - visible.maxY }
        let minimum = -insets.top
        let maximum = max(minimum, scroll.contentSize.height - scroll.bounds.height + insets.bottom)
        target.y = min(maximum, max(minimum, target.y))
        guard target != scroll.contentOffset else { return }
        // Start only a real animation: a no-op scroll does not deliver an end
        // callback and must not leave the display link running indefinitely.
        canvas.beginNativeScrolling()
        scroll.setContentOffset(target, animated: true)
    }
    func dismissKeyboard() { view.endEditing(false) }
    func activate(_ item: PaintItem) {
        guard item.disabled != true else { return }
        if item.kind == "input" { _ = canvas.focusInput(item.id); return }
        dismissKeyboard()
        _ = sendEvent(item.id, "click", "", "")
        if item.kind == "link", !item.href.isEmpty { navigate(item.href) }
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
        else {
            status.text = pageStatusDiagnostic(gpuError: nil, runtimeState: runtimeState,
                runtimeDiagnostics: runtimeDiagnostics, scriptBlocker: canvas.scene?.scriptBlocker,
                documentDiagnostics: canvas.scene?.diagnostics ?? []) ?? (loading ? "Loading…" : "")
        }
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
        if let screen = view.window?.screen {
            _ = mantle_environment(engine, Double(screen.bounds.width), Double(screen.bounds.height), Double(screen.scale))
        }
        guard let result: FrameResult = decoded(mantle_frame_styled(engine, Float(viewport.width), Float(viewport.height), measureStyledText)) else {
            status.text = "Invalid native frame response"
            return
        }
        frameCount += 1
        runtimeState = result.runtimeState
        if runtimeState == "error" {
            resourceQueue.removeAll { $0.realmOwned }
            if activeFetchRealmOwned {
                let cancelled = activeFetch
                activeFetch = nil; activeFetchRealmOwned = false
                cancelled?.cancel()
            }
        }
        runtimeDiagnostics = result.diagnostics
        javascriptStatistics = result.javascriptStatistics ?? [:]
        if let resources = result.resources, !resources.isEmpty {
            resourceQueue.append(contentsOf: resources)
            if !loading { loading = true; loadNext(generation) }
        }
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
        didPaintCount &+= 1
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
        activeFetch?.cancel(); activeFetch = nil; activeFetchRealmOwned = false
        wakeTimer?.invalidate(); wakeTimer = nil
        resourceQueue.removeAll()
        resourceEvidence.removeAll()
        canvas.clear()
        decodedImagePixels.removeAll(); decodedImageDimensions.removeAll()
        documentReady = false
        totalBytes = 0
        loading = true
        runtimeState = "loading"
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
            case .success(let (data, effectiveURL, transportEncoding)):
                let decodedDocument = decodeHTML(data, transportEncoding: transportEncoding, fixture: effectiveURL.scheme == "mantle")
                guard let html = decodedDocument?.source else { self.showError(decodedDocument?.error ?? "Document text decoding failed"); return }
                self.documentURL = effectiveURL
                self.address.text = effectiveURL.absoluteString
                let opened: OpenResult? = decoded(mantle_open(self.engine, effectiveURL.absoluteString, html))
                if let error = opened?.error { self.showError(error); return }
                guard let opened else { self.showError("Document engine returned an invalid response"); return }
                self.documentReady = true
                self.engineGeneration = opened.generation ?? 0
                if let error = configureTest262Fixture(engine: self.engine, generation: self.engineGeneration,
                        address: effectiveURL.absoluteString, diagnosticDirectory: self.selfTesting ? self.reportDirectory : nil) {
                    self.reportError(error)
                }
                mantle_test262_active(self.engine, self.appActive ? 1 : 0)
                let resources = opened.resources ?? []
                if resources.count > 256 { self.reportError("Resource count limit exceeded; loading first 256 resources") }
                self.resourceQueue = Array(resources.prefix(256)).enumerated().sorted {
                    let rank = ["stylesheet": 0, "image": 1, "rustscript": 2, "javascript": 3, "javascript-module": 3]
                    let left = rank[$0.element.kind] ?? 3, right = rank[$1.element.kind] ?? 3
                    return left == right ? $0.offset < $1.offset : left < right
                }.map(\.element)
                self.scroll.setContentOffset(.zero, animated: false)
                self.scheduleFrame()
                self.loadNext(current)
            }
        }
    }
    private func fetch(_ url: URL, limit: Int, kind: String = "document", realmOwned: Bool = false, allow: @escaping (URL) -> Bool, completion: @escaping (Result<FetchedResource, Error>) -> Void) {
        let current = generation
        let deliver: (Result<FetchedResource, Error>) -> Void = { [weak self] result in
            guard let self, self.generation == current else { return }
            self.activeFetch = nil
            self.activeFetchRealmOwned = false
            if CommandLine.arguments.contains("--html5test"), self.resourceEvidence.count < 256 {
                switch result {
                case .success(let (data, effectiveURL, transportEncoding)):
                    self.resourceEvidence.append(["url": effectiveURL.absoluteString, "kind": kind, "bytes": data.count, "sha256": resourceDigest(data), "transportEncoding": transportEncoding ?? ""])
                case .failure(let error): self.resourceEvidence.append(["url": url.absoluteString, "kind": kind, "error": error.localizedDescription])
                }
            }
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
                deliver(.success((data, url, nil)))
            } catch { deliver(.failure(error)) }
        } else {
            activeFetchRealmOwned = realmOwned
            activeFetch = ResourceFetch(url: url, limit: min(limit, maximumNavigationBytes - totalBytes), requireJavaScriptMIME: kind == "javascript-module", allowed: allow,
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
        if runtimeState == "error" { resourceQueue.removeAll { $0.realmOwned } }
        if totalBytes >= maximumNavigationBytes {
            for resource in resourceQueue { recordResourceFailure(resource, "Navigation resource budget exhausted") }
            for resource in resourceQueue where resource.kind == "image" { imageCompleted(resource, error: "Navigation resource budget exhausted") }
            for resource in resourceQueue where resource.isJavaScript {
                _ = mantle_script_response(engine, engineGeneration, resource.node, nil, "Navigation resource budget exhausted")
            }
            resourceQueue.removeAll(); loading = false
            reportError("Navigation resource budget exhausted"); scheduleFrame(); return
        }
        guard !resourceQueue.isEmpty else { loading = false; scheduleFrame(); return }
        let resource = resourceQueue.removeFirst()
        if resource.kind == "image", decodedImageDimensions[resource.url] != nil {
            imageCompleted(resource)
            DispatchQueue.main.async { [weak self] in self?.loadNext(current) }; return
        }
        if resource.kind == "image", resource.url.lowercased().hasPrefix("data:") {
            if let data = dataPNG(resource.url), consumeBytes(data.count, generation: current), let image = decodePNG(data, cacheKey: resource.url) {
                do { try canvas.installImage(image, url: resource.url); imageCompleted(resource) }
                catch { imageCompleted(resource, error: error.localizedDescription) }
            } else { imageCompleted(resource, error: "Unsupported or invalid data image; bounded PNG required") }
            scheduleFrame()
            DispatchQueue.main.async { [weak self] in self?.loadNext(current) }; return
        }
        guard let url = URL(string: resource.url), let origin = documentURL, (sameOrigin(url, origin) || (resource.kind == "javascript" && url.scheme == "https")), validURL(url) else {
            let message = "Blocked cross-origin resource: \(resource.url)"
            if resource.isJavaScript { _ = mantle_script_response(engine, engineGeneration, resource.node, nil, message) }
            if resource.kind == "image" { imageCompleted(resource, error: message) }
            recordResourceFailure(resource, message)
            reportError(message)
            DispatchQueue.main.async { [weak self] in self?.loadNext(current) }; return
        }
        let limit = resource.kind == "image" ? maximumResourceBytes : maximumCodeBytes
        fetch(url, limit: limit, kind: resource.kind, realmOwned: resource.realmOwned, allow: { [weak self] in (self?.sameOrigin($0, origin) == true || (resource.kind == "javascript" && $0.scheme == "https")) && self?.validURL($0) == true }) { [weak self] result in
            guard let self, self.generation == current else { return }
            if self.runtimeState == "error" && resource.realmOwned {
                DispatchQueue.main.async { [weak self] in self?.loadNext(current) }
                return
            }
            switch result {
            case .failure(let error):
                if resource.isJavaScript { _ = mantle_script_response(self.engine, self.engineGeneration, resource.node, nil, error.localizedDescription) }
                if resource.kind == "image" { self.imageCompleted(resource, error: error.localizedDescription) }
                self.reportError("\(resource.kind): \(error.localizedDescription)")
            case .success(let (data, _, _)):
                if resource.kind == "image" {
                    if let image = self.decodePNG(data, cacheKey: resource.url) {
                        do { try self.canvas.installImage(image, url: resource.url); self.imageCompleted(resource) }
                        catch { self.imageCompleted(resource, error: error.localizedDescription); self.reportError("GPU image upload: \(error.localizedDescription)") }
                    } else {
                        self.imageCompleted(resource, error: "Image rejected: PNG required, 4M pixels per image and 8M per document")
                        self.reportError("Image rejected: PNG required, 4M pixels per image and 8M per document")
                    }
                } else if let source = sourceText(data) {
                    if resource.kind == "stylesheet" {
                        if mantle_add_style_for(self.engine, resource.url, source) != 1 { self.recordResourceFailure(resource, "Stylesheet admission failed") }
                    }
                    else if resource.kind == "rustscript" { _ = mantle_set_script(self.engine, source) }
                    else if resource.isJavaScript { _ = mantle_script_response(self.engine, self.engineGeneration, resource.node, source, nil) }
                    else { self.reportError("Unsupported resource kind: \(resource.kind)") }
                } else {
                    let message = "Resource must be UTF-8 and contain no NUL characters: \(resource.url)"
                    if resource.isJavaScript { _ = mantle_script_response(self.engine, self.engineGeneration, resource.node, nil, message) }
                    self.recordResourceFailure(resource, message)
                    self.reportError(message)
                }
            }
            self.scheduleFrame()
            DispatchQueue.main.async { [weak self] in self?.loadNext(current) }
        }
    }
    private func recordResourceFailure(_ resource: Resource, _ message: String) {
        if CommandLine.arguments.contains("--html5test"), resourceEvidence.count < 256 {
            resourceEvidence.append(["url": resource.url, "kind": resource.kind, "error": message])
        }
    }
    private func imageCompleted(_ resource: Resource, error: String? = nil) {
        let dimensions = decodedImageDimensions[resource.url] ?? (0, 0)
        _ = mantle_image_response(engine, engineGeneration, resource.node, resource.request ?? 0,
            UInt32(dimensions.0), UInt32(dimensions.1), error.map { String($0.prefix(1024)) })
        scheduleFrame()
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
        decodedImageDimensions[cacheKey] = (image.width, image.height)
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
            if !loading, !pumpScheduled, runtimeState != "runnable", renderedGeneration == generation,
               canvas.scene?.url.hasSuffix(suffix) == true, canvas.renderNow(), !pumpScheduled, canvas.lastError == nil {
                // An ordinary explicit render returns true only after a GPU
                // submission. pending_layout returns false and queues a pump;
                // lastError alone does not distinguish that case from success.
                return true
            }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return false
    }
    @MainActor private func waitForStaticScrollQuiescence() async -> Bool {
        let expectedGeneration = generation
        let deadline = ProcessInfo.processInfo.systemUptime + 1
        var stableSince: Double?
        var stableFrames = frameCount
        var stableViewport = scroll.bounds
        // Drain pending UIKit geometry before beginning the bounded observation.
        // This is a fixture setup operation; production scheduling is untouched.
        view.layoutIfNeeded()
        while !selfTestFinished, !Task.isCancelled, ProcessInfo.processInfo.systemUptime < deadline {
            let now = ProcessInfo.processInfo.systemUptime
            let ready = generation == expectedGeneration && renderedGeneration == generation
                && canvas.scene?.url.hasSuffix("scroll/index.html") == true && runtimeState == "finished"
                && !loading && activeFetch == nil && resourceQueue.isEmpty && !pumpScheduled
                && scroll.bounds.size == lastViewport && canvas.lastRenderedViewport == scroll.bounds
                && !canvas.hasPendingRedraw && !canvas.hasDisplayLink && canvas.lastError == nil
                && !scroll.isTracking && !scroll.isDragging && !scroll.isDecelerating
            if ready, frameCount == stableFrames, scroll.bounds == stableViewport {
                if let stableSince, now - stableSince >= 0.060 { return true }
                if stableSince == nil { stableSince = now }
            } else {
                stableSince = nil
                stableFrames = frameCount
                stableViewport = scroll.bounds
            }
            try? await Task.sleep(nanoseconds: 20_000_000)
        }
        return false
    }
    private func scrollCheckDetails(frames: Int, gpu: UInt64) -> String {
        "Frames \(frames)→\(frameCount), GPU \(gpu)→\(gpuSubmissions), pump \(pumpScheduled), redraw \(canvas.hasPendingRedraw), link \(canvas.hasDisplayLink), starts/stops \(canvas.displayLinkStarts)/\(canvas.displayLinkStops), idle ticks \(canvas.idleDisplayTicks); native tracking/dragging/decelerating \(scroll.isTracking)/\(scroll.isDragging)/\(scroll.isDecelerating); loading \(loading), fetch \(activeFetch != nil), resources \(resourceQueue.count), runtime \(runtimeState); rendered \(canvas.lastRenderedViewport), scroll \(scroll.bounds), layout size \(lastViewport)"
    }
    @MainActor private func runFrameCadenceProbe() async {
        guard let paragraph = canvas.scene?.items.first(where: { $0.text == "Weight moves. Layout rests." && $0.animatedWeight }) else {
            record("ios_spatial_frame_cadence", false, details: "Animated spatial paragraph was unavailable")
            return
        }
        let maximum = max(0, scroll.contentSize.height - scroll.bounds.height)
        scroll.setContentOffset(CGPoint(x: 0, y: min(maximum, max(0, paragraph.y - scroll.bounds.height / 3))), animated: false)
        _ = canvas.renderNow()
        let originalCount = canvas.diagnosticDrawableCount
        if CommandLine.arguments.contains("--drawable-ab") {
            defer {
                let restored = canvas.setDiagnosticDrawableCount(originalCount)
                record("ios_spatial_drawable_ab_restores_configuration", restored && canvas.diagnosticDrawableCount == originalCount,
                    details: "Original \(originalCount), restored \(canvas.diagnosticDrawableCount)")
            }
            for count in [2, 3] {
                let prefix = "ios_spatial_frame_cadence_\(count)_drawables"
                guard canvas.setDiagnosticDrawableCount(count) else {
                    record(prefix, false, details: "CAMetalLayer did not accept the diagnostic drawable count")
                    return
                }
                await sampleFrameCadence(paragraph: paragraph, prefix: prefix, expectedDrawableCount: count)
            }
        } else {
            await sampleFrameCadence(paragraph: paragraph, prefix: "ios_spatial_frame_cadence", expectedDrawableCount: originalCount)
        }
    }
    @MainActor private func sampleFrameCadence(paragraph: PaintItem, prefix: String, expectedDrawableCount: Int,
                                              minimumWarmupFrames: UInt64 = 0) async {
        // Warm the visible outline/shaping caches before timing. Leave the real
        // production scheduler, rate hints, effects and FPS appearance intact.
        let warmupStarted = ProcessInfo.processInfo.systemUptime
        let warmupPainted = didPaintCount
        try? await Task.sleep(nanoseconds: 300_000_000)
        while didPaintCount - warmupPainted < minimumWarmupFrames,
              ProcessInfo.processInfo.systemUptime - warmupStarted < 5, !Task.isCancelled {
            try? await Task.sleep(nanoseconds: 100_000_000)
        }
        let warmupFrames = didPaintCount - warmupPainted
        let warmupSeconds = ProcessInfo.processInfo.systemUptime - warmupStarted
        let drawableCountBefore = canvas.diagnosticDrawableCount
        let drawableSizeBefore = canvas.diagnosticDrawablePixelSize
        let viewportBefore = scroll.bounds
        let pageFrames = frameCount
        let painted = didPaintCount
        let started = ProcessInfo.processInfo.systemUptime
        let lowPowerBefore = ProcessInfo.processInfo.isLowPowerModeEnabled
        let thermalBefore = ProcessInfo.processInfo.thermalState.rawValue
        canvas.beginFrameCadence()
        var meterSamples: [[String: Any]] = []
        for _ in 0..<6 {
            try? await Task.sleep(nanoseconds: 500_000_000)
            let now = ProcessInfo.processInfo.systemUptime
            meterSamples.append(["elapsedSeconds": now - started, "meterFPS": fpsMeter.value(at: now),
                "didPaintDelta": didPaintCount - painted, "label": fpsLabel.text ?? "", "labelVisible": !fpsLabel.isHidden])
        }
        var cadence = canvas.endFrameCadence()
        let didPaintDelta = didPaintCount - painted
        let submissions = (cadence["rendererSubmissions"] as? NSNumber)?.uint64Value ?? 0
        let callbacks = cadence["callbacks"] as? Int ?? 0
        cadence["didPaintDelta"] = didPaintDelta
        cadence["warmupMinimumFrames"] = minimumWarmupFrames
        cadence["warmupFrames"] = warmupFrames
        cadence["warmupSeconds"] = warmupSeconds
        cadence["warmupReachedTarget"] = warmupFrames >= minimumWarmupFrames
        cadence["meterSamples"] = meterSamples
        cadence["screenMaximumFramesPerSecond"] = view.window?.screen.maximumFramesPerSecond ?? 0
        cadence["lowPowerModeBefore"] = lowPowerBefore
        cadence["lowPowerModeAfter"] = ProcessInfo.processInfo.isLowPowerModeEnabled
        cadence["thermalStateBefore"] = thermalBefore
        cadence["thermalStateAfter"] = ProcessInfo.processInfo.thermalState.rawValue
        cadence["logicalEffectClockHz"] = spatialAnimationUpdatesPerSecond
        cadence["requestedDrawableCount"] = expectedDrawableCount
        cadence["drawableCountBefore"] = drawableCountBefore
        cadence["drawableCountAfter"] = canvas.diagnosticDrawableCount
        cadence["drawablePixelWidth"] = drawableSizeBefore.width
        cadence["drawablePixelHeight"] = drawableSizeBefore.height
        cadence["estimatedAdditionalDrawableBytesVsTwo"] = Double(max(0, expectedDrawableCount - 2))
            * Double(drawableSizeBefore.width) * Double(drawableSizeBefore.height) * 4
        cadence["drawableMemoryEstimate"] = "One BGRA8 pixel payload per added drawable; estimate excludes alignment and metadata and is not renderer-owned texture accounting"
        cadence["pageFrameDelta"] = frameCount - pageFrames
        cadence["targetText"] = paragraph.text
        cadence["fixtureURL"] = canvas.scene?.url ?? ""
        cadence["targetVisible"] = paragraph.rect.intersects(scroll.bounds)
        cadence["measurement"] = "Callback timing and successful GPU submissions; physical display presentation was not measured"
        cadence["viewportUnchanged"] = viewportBefore == scroll.bounds
        tests.append(["name": prefix, "passed": callbacks > 1 && submissions > 0 && warmupFrames >= minimumWarmupFrames
            && paragraph.rect.intersects(scroll.bounds) && canvas.lastError == nil
            && drawableCountBefore == expectedDrawableCount && canvas.diagnosticDrawableCount == expectedDrawableCount
            && canvas.diagnosticDrawablePixelSize == drawableSizeBefore && viewportBefore == scroll.bounds, "cadence": cadence])
        record(prefix + "_counter_matches_renderer", submissions > 0 && didPaintDelta == submissions
            && frameCount == pageFrames,
            details: "Rust submissions \(submissions), browser didPaint \(didPaintDelta), page VM frames \(frameCount - pageFrames)")
        let acquisitions = (cadence["drawableAcquisitionWall"] as? [String: Any])?["count"] as? Int ?? 0
        let acquisitionFailures = cadence["drawableAcquisitionFailures"] as? Int ?? -1
        record(prefix + "_observes_each_drawable", submissions > 0
            && UInt64(acquisitions) == submissions && acquisitionFailures == 0,
            details: "Drawable acquisitions \(acquisitions), failures \(acquisitionFailures), Rust submissions \(submissions)")
    }
    @MainActor private func runRandomizedWeightCadenceProbe() async {
        let prefix = "ios_randomized_weight_frame_cadence"
        guard let paragraph = canvas.scene?.items.first(where: { $0.text == "Variable weight: 0123456789" && $0.animatedWeight }) else {
            record(prefix, false, details: "Randomized weight-stress paragraph was unavailable")
            return
        }
        let maximum = max(0, scroll.contentSize.height - scroll.bounds.height)
        scroll.setContentOffset(CGPoint(x: 0, y: min(maximum, max(0, paragraph.y - scroll.bounds.height / 3))), animated: false)
        _ = canvas.renderNow()
        await sampleFrameCadence(paragraph: paragraph, prefix: prefix, expectedDrawableCount: canvas.diagnosticDrawableCount,
                                 minimumWarmupFrames: 120)
    }
    @MainActor private func runKeyboardDismissalChecks() async {
        navigate("mantle://fixture/form/index.html")
        guard await waitForPage("form/index.html"),
              let item = canvas.scene?.items.first(where: { $0.kind == "input" }),
              let field = canvas.inputs[item.id] else {
            record("ios_keyboard_dismissal_fixture", false); return
        }
        activate(item)
        canvas.handlePageTap(at: CGPoint(x: item.rect.midX, y: item.rect.midY))
        record("ios_input_tap_preserves_focus", field.isFirstResponder)
        field.selectAll(nil)
        field.setMarkedText("東京", selectedRange: NSRange(location: 2, length: 0))
        // The fixture's document margin has no actionable paint item. Use the
        // same path as a completed page gesture, not a direct endEditing call.
        let blank = CGPoint(x: 1, y: 1)
        canvas.handlePageTap(at: blank)
        try? await Task.sleep(nanoseconds: 100_000_000)
        record("ios_blank_tap_dismisses_input_and_commits_composition", !field.isFirstResponder
            && field.markedTextRange == nil && field.value == "東京"
            && canvas.scene?.items.contains(where: { $0.text == "Hello, 東京" }) == true)
        _ = address.becomeFirstResponder()
        canvas.handlePageTap(at: blank)
        record("ios_page_tap_dismisses_address_keyboard", !address.isFirstResponder)
        if let button = canvas.scene?.items.first(where: { $0.kind == "button" }) {
            _ = field.becomeFirstResponder()
            canvas.handlePageTap(at: CGPoint(x: button.rect.midX, y: button.rect.midY))
            try? await Task.sleep(nanoseconds: 100_000_000)
            record("ios_button_tap_dismisses_keyboard_and_activates", !field.isFirstResponder && field.value.isEmpty)
        } else { record("ios_button_tap_dismisses_keyboard_and_activates", false) }
        if let link = canvas.scene?.items.first(where: { $0.kind == "link" }) {
            _ = field.becomeFirstResponder()
            canvas.handlePageTap(at: CGPoint(x: link.rect.midX, y: link.rect.midY))
            let navigated = await waitForPage("counter/index.html")
            record("ios_link_tap_dismisses_keyboard_and_navigates", !field.isFirstResponder && navigated)
        } else { record("ios_link_tap_dismisses_keyboard_and_navigates", false) }
    }
    @MainActor private func runSelfTests() async {
        if CommandLine.arguments.contains("--test262") { await runTest262Tests(); return }
        if CommandLine.arguments.contains("--html5test") { await runChecklistTests(); return }
        record("initial_document_runtime_no_error", runtimeState != "error", details: runtimeDiagnostics.joined(separator: "; "))
        tests.append(contentsOf: IOSCanvas.runAnimationVisibilityChecks())
        tests.append(contentsOf: spatialAnimationClockChecks())
        tests.append(contentsOf: IOSGPUTextInput.runSemanticChecks())
        tests.append(contentsOf: htmlDecodingChecks())
        tests.append(contentsOf: javaScriptMIMEChecks())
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
            let setupFrames = frameCount, setupGPU = gpuSubmissions
            let settled = await waitForStaticScrollQuiescence()
            record("ios_scroll_static_setup_is_quiescent", settled,
                details: scrollCheckDetails(frames: setupFrames, gpu: setupGPU))
            guard settled else { finishSelfTests(); return }
            let calls = frameCount
            let maximum = max(0, scroll.contentSize.height - scroll.bounds.height)
            scroll.setContentOffset(CGPoint(x: 0, y: min(300, maximum)), animated: false)
            _ = canvas.renderNow()
            record("scroll_changes_gpu_without_vm_frame", maximum > 0 && scroll.contentOffset.y > 0 && frameCount == calls)
            let fixedSurface = canvas.paintingSurface.convert(canvas.paintingSurface.bounds, to: view)
            let submissions = (canvas.statistics["renderer"] as? [String: Any])?["submissions"] as? Int ?? -1
            for offset: CGFloat in [120.25, 180.5, 240.75] {
                scroll.setContentOffset(CGPoint(x: 0, y: min(offset, maximum)), animated: false)
            }
            record("ios_scroll_surface_does_not_move_with_document", canvas.paintingSurface.superview === view
                && canvas.paintingSurface.convert(canvas.paintingSurface.bounds, to: view) == fixedSurface
                && canvas.paintingSurface.bounds.size == scroll.bounds.size)
            let queuedSubmissions = (canvas.statistics["renderer"] as? [String: Any])?["submissions"] as? Int ?? -2
            record("ios_scroll_burst_coalesces_before_display", canvas.hasPendingRedraw && submissions == queuedSubmissions)
            try? await Task.sleep(nanoseconds: 100_000_000)
            let settledSubmissions = (canvas.statistics["renderer"] as? [String: Any])?["submissions"] as? Int ?? -3
            record("ios_scroll_display_uses_latest_offset_and_stops_idle", canvas.lastRenderedViewport == scroll.bounds
                && settledSubmissions == submissions + 1 && !canvas.hasPendingRedraw && !canvas.hasDisplayLink
                && frameCount == calls,
                details: scrollCheckDetails(frames: calls, gpu: UInt64(clamping: submissions)))
            // Synthetic delegate transitions exercise scheduling on the actual
            // device display link. They are not a physical momentum gesture.
            let lifecycleStarts = canvas.displayLinkStarts
            let lifecycleStops = canvas.displayLinkStops
            let cleanTicks = canvas.idleDisplayTicks
            let cleanGPU = gpuSubmissions
            scrollViewWillBeginDragging(scroll)
            try? await Task.sleep(nanoseconds: 60_000_000)
            record("ios_scroll_clean_tracking_retains_link_without_rendering", canvas.hasDisplayLink
                && canvas.displayLinkStarts == lifecycleStarts + 1 && canvas.displayLinkStops == lifecycleStops
                && canvas.idleDisplayTicks > cleanTicks && gpuSubmissions == cleanGPU && frameCount == calls,
                details: scrollCheckDetails(frames: calls, gpu: cleanGPU)
                    + "; expected starts/stops \(lifecycleStarts + 1)/\(lifecycleStops), idle ticks > \(cleanTicks)")
            scrollViewDidEndDragging(scroll, willDecelerate: true)
            scrollViewWillBeginDecelerating(scroll)
            var sameLink = true
            for offset: CGFloat in [260, 278, 282, 282.25] {
                scroll.setContentOffset(CGPoint(x: 0, y: min(offset, maximum)), animated: false)
                try? await Task.sleep(nanoseconds: 40_000_000)
                sameLink = sameLink && canvas.hasDisplayLink
                    && canvas.displayLinkStarts == lifecycleStarts + 1
                    && canvas.displayLinkStops == lifecycleStops
            }
            record("ios_scroll_deceleration_reuses_link_at_sparse_offsets", sameLink
                && canvas.lastRenderedViewport == scroll.bounds && frameCount == calls,
                details: scrollCheckDetails(frames: calls, gpu: cleanGPU)
                    + "; same link \(sameLink), expected starts/stops \(lifecycleStarts + 1)/\(lifecycleStops)")
            // End before the next display callback, so the pending final offset
            // must still be painted exactly once before the link shuts down.
            scroll.setContentOffset(CGPoint(x: 0, y: min(282.5, maximum)), animated: false)
            let finalGPU = gpuSubmissions
            scrollViewDidEndDecelerating(scroll)
            try? await Task.sleep(nanoseconds: 60_000_000)
            record("ios_scroll_deceleration_end_drains_final_offset_and_stops", !canvas.hasDisplayLink
                && !canvas.hasPendingRedraw && canvas.lastRenderedViewport == scroll.bounds
                && gpuSubmissions == finalGPU + 1 && canvas.displayLinkStarts == lifecycleStarts + 1
                && canvas.displayLinkStops == lifecycleStops + 1 && frameCount == calls,
                details: scrollCheckDetails(frames: calls, gpu: finalGPU)
                    + "; expected starts/stops \(lifecycleStarts + 1)/\(lifecycleStops + 1)")
            let endedGPU = gpuSubmissions
            scrollViewWillBeginDragging(scroll)
            scrollViewDidEndDragging(scroll, willDecelerate: false)
            record("ios_scroll_drag_without_momentum_stops_cleanly", !canvas.hasDisplayLink
                && gpuSubmissions == endedGPU && frameCount == calls,
                details: scrollCheckDetails(frames: calls, gpu: endedGPU))
            canvas.beginNativeScrolling()
            scrollViewDidEndScrollingAnimation(scroll)
            record("ios_scroll_animation_end_stops_cleanly", !canvas.hasDisplayLink
                && gpuSubmissions == endedGPU && frameCount == calls,
                details: scrollCheckDetails(frames: calls, gpu: endedGPU))
            let insets = scroll.contentInset
            scroll.contentInset.top = 13
            scroll.setContentOffset(CGPoint(x: 0, y: -scroll.adjustedContentInset.top), animated: false)
            _ = canvas.renderNow()
            record("ios_scroll_inset_origin_preserves_fixed_surface", canvas.lastRenderedViewport.origin == scroll.bounds.origin
                && canvas.paintingSurface.convert(canvas.paintingSurface.bounds, to: view) == fixedSurface)
            scroll.contentInset = insets
            scroll.setContentOffset(CGPoint(x: 0, y: min(300, maximum)), animated: false)
            _ = canvas.renderNow()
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
            await runFrameCadenceProbe()
        } else { record("spatial_ready", false) }
        navigate("mantle://fixture/weight-stress/index.html")
        if await waitForPage("weight-stress/index.html") {
            let calls = frameCount
            do {
                var pixels: [[UInt8]] = []
                for time in [0, spatialAnimationTickInterval * 0.999, spatialAnimationTickInterval] {
                    pixels.append(try canvas.capture(effectTimeOverride: time).2)
                }
                record("weight_stops_change_at_240_hz", pixels[0] == pixels[1] && pixels[1] != pixels[2])
                record("weight_animation_does_not_pump_page_vm", frameCount == calls)
                try saveCapture("weight-stress.png")
                record("weight_stress_gpu_capture", true)
            } catch { record("weight_stress_gpu_capture", false, details: error.localizedDescription) }
            await runRandomizedWeightCadenceProbe()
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
        navigate("mantle://fixture/javascript/index.html")
        if await waitForPage("javascript/index.html") {
            record("javascript_initial_dom_mutation", runtimeState != "error" && canvas.scene?.items.contains(where: { $0.text == "Count: 0" }) == true, details: runtimeDiagnostics.joined(separator: "; "))
            if let button = canvas.scene?.items.first(where: { $0.kind == "button" && $0.text == "Add one" }) {
                activate(button)
                try? await Task.sleep(nanoseconds: 150_000_000)
                record("javascript_native_button_callback", canvas.scene?.items.contains(where: { $0.text == "Count: 1" }) == true)
            } else { record("javascript_native_button_callback", false) }
            if let checkbox = canvas.scene?.items.first(where: { $0.kind == "checkbox" }) {
                activate(checkbox)
                try? await Task.sleep(nanoseconds: 100_000_000)
                record("javascript_checkbox_css_filter", canvas.scene?.items.contains(where: { $0.kind == "checkbox" && $0.checked }) == true
                    && canvas.scene?.items.contains(where: { $0.text == "Implemented feature" }) == false
                    && canvas.scene?.items.contains(where: { $0.text == "Missing feature" }) == true)
            } else { record("javascript_checkbox_css_filter", false) }
            do { try saveCapture("javascript.png"); record("javascript_gpu_capture", true) } catch { record("javascript_gpu_capture", false, details: error.localizedDescription) }
        } else { record("javascript_fixture_ready", false, details: runtimeDiagnostics.joined(separator: "; ")) }
        navigate("mantle://fixture/generated-content/index.html")
        if await waitForPage("generated-content/index.html") {
            record("module_builds_empty_document", runtimeState != "error"
                && canvas.scene?.items.contains { $0.text == "Built by JavaScript." } == true
                && canvas.scene?.items.contains { $0.text == "Cards: 3" } == true,
                details: runtimeDiagnostics.joined(separator: "; "))
            if let button = canvas.scene?.items.first(where: { $0.kind == "button" && $0.text == "Add a card" }) {
                activate(button)
                try? await Task.sleep(nanoseconds: 150_000_000)
                record("module_closure_mutates_generated_document", runtimeState != "error"
                    && canvas.scene?.items.contains { $0.text == "Cards: 4" } == true
                    && canvas.scene?.items.contains { $0.text == "Generated card 4" } == true)
            } else { record("generated_module_button_exists", false) }
            do { try saveCapture("generated-content.png"); record("generated_content_gpu_capture", true) }
            catch { record("generated_content_gpu_capture", false, details: error.localizedDescription) }
        } else { record("generated_module_fixture_ready", false, details: runtimeDiagnostics.joined(separator: "; ")) }
        navigate("mantle://fixture/components/index.html")
        if await waitForPage("components/index.html") {
            record("components_build_empty_document", runtimeState != "error"
                && canvas.scene?.items.contains { $0.text == "JavaScript components." } == true
                && canvas.scene?.items.contains { $0.text == "Cards: 3" } == true
                && canvas.scene?.items.contains { $0.text == "01 / First card" && abs($0.color[1] - 105.0 / 255.0) < 0.0001 } == true,
                details: runtimeDiagnostics.joined(separator: "; "))
            if let button = canvas.scene?.items.first(where: { $0.kind == "button" && $0.text == "Add and restyle" }) {
                activate(button)
                try? await Task.sleep(nanoseconds: 150_000_000)
                record("components_mutate_document_and_stylesheet", runtimeState != "error"
                    && canvas.scene?.items.contains { $0.text == "Cards: 4" } == true
                    && canvas.scene?.items.contains { $0.text == "04 / Added card" && abs($0.color[2] - 159.0 / 255.0) < 0.0001 } == true
                    && canvas.scene?.items.contains { $0.text == "01 / First card" && abs($0.color[2] - 159.0 / 255.0) < 0.0001 } == true)
            } else { record("components_button_exists", false) }
            do { try saveCapture("components.png"); record("components_gpu_capture", true) }
            catch { record("components_gpu_capture", false, details: error.localizedDescription) }
        } else { record("components_fixture_ready", false, details: runtimeDiagnostics.joined(separator: "; ")) }
        navigate("mantle://fixture/inline-layout/index.html")
        if await waitForPage("inline-layout/index.html") {
            let items = canvas.scene?.items ?? []
            if let a = items.first(where: { $0.text == "Alpha" }), let b = items.first(where: { $0.text == "Beta" }), let c = items.first(where: { $0.text == "Gamma" }) {
                record("inline_block_atomic_wrapping", abs(a.y - b.y) < 0.1 && b.x > a.x && c.y > a.y, details: runtimeDiagnostics.joined(separator: "; "))
            } else { record("inline_block_atomic_wrapping", false, details: runtimeDiagnostics.joined(separator: "; ")) }
            if let a = items.first(where: { $0.text == "First link" }), let b = items.first(where: { $0.text == "Second link" }), let after = items.first(where: { $0.text == "After floats" }) {
                record("float_navigation_and_clear", abs(a.y - b.y) < 0.1 && b.x > a.x && after.y >= max(a.y + a.height, b.y + b.height))
            } else { record("float_navigation_and_clear", false) }
            if let button = items.first(where: { $0.kind == "button" && $0.text == "Activate inline button" }) {
                activate(button); try? await Task.sleep(nanoseconds: 150_000_000)
                record("inline_button_document_callback", runtimeState != "error" && canvas.scene?.items.contains { $0.text == "Activated" } == true)
            } else { record("inline_button_document_callback", false) }
            do { try saveCapture("inline-layout.png"); record("inline_layout_gpu_capture", true) }
            catch { record("inline_layout_gpu_capture", false, details: error.localizedDescription) }
        } else { record("inline_layout_ready", false, details: runtimeDiagnostics.joined(separator: "; ")) }
        await runKeyboardDismissalChecks()
        navigate("mantle://fixture/inputs/index.html")
        if await waitForPage("inputs/index.html") {
            record("ios_modern_input_metadata", Set(canvas.scene?.items.filter { $0.kind == "input" }.map { $0.inputType ?? "text" } ?? []) == Set(["email", "tel", "url", "search", "text"]))
            if let item = canvas.scene?.items.first(where: { $0.kind == "input" && $0.inputType == "email" && $0.required == true }),
               let field = canvas.inputs[item.id] {
                activate(item)
                field.selectAll(nil); field.insertText("not-an-email")
                try? await Task.sleep(nanoseconds: 150_000_000)
                record("ios_invalid_email_remains_editable", field.value == "not-an-email"
                    && canvas.scene?.items.contains(where: { $0.text == "Email: not-an-email | invalid" }) == true)
                field.selectAll(nil); field.insertText("iphone@example.com")
                try? await Task.sleep(nanoseconds: 150_000_000)
                record("ios_input_native_commit_updates_javascript", field.value == "iphone@example.com"
                    && canvas.scene?.items.contains(where: { $0.text == "Email: iphone@example.com | valid" }) == true)
                record("ios_email_responder_and_keyboard", field.isFirstResponder && field.keyboardType == .emailAddress)
                field.selectAll(nil)
                do {
                    let selectedPixels = try canvas.capture().2
                    field.selectedTextRange = field.textRange(from: field.endOfDocument, to: field.endOfDocument)
                    let caretPixels = try canvas.capture().2
                    record("ios_input_selection_and_caret_are_gpu_pixels", selectedPixels != caretPixels)
                    try saveCapture("modern-inputs.png")
                    record("ios_modern_inputs_gpu_capture", true)
                } catch { record("ios_modern_inputs_gpu_capture", false, details: error.localizedDescription) }
                let caretBefore = field.convert(field.caretRect(for: field.endOfDocument), to: view)
                let initialOffset = scroll.contentOffset.y
                scroll.setContentOffset(CGPoint(x: 0, y: initialOffset + 12), animated: false)
                let caretAfter = field.convert(field.caretRect(for: field.endOfDocument), to: view)
                record("ios_input_ime_geometry_follows_scroll", abs(caretBefore.minY - caretAfter.minY - 12) < 0.1)
                scroll.setContentOffset(CGPoint(x: 0, y: initialOffset), animated: false)
                view.endEditing(true)
            } else { record("ios_email_input_available", false) }
            record("ios_page_controls_have_no_native_text_painters", canvas.inputs.values.allSatisfy { $0.subviews.isEmpty && $0.layer.contents == nil },
                details: canvas.inputs.values.sorted { $0.nodeID < $1.nodeID }.map { $0.nativePaintingReport.details }.joined(separator: " | "))
            if let readOnly = canvas.inputs.values.first(where: \.readOnly), let disabled = canvas.inputs.values.first(where: \.disabled) {
                let original = readOnly.value
                readOnly.selectAll(nil); readOnly.insertText("forbidden")
                record("ios_document_readonly_disabled_enforced", readOnly.value == original && !disabled.canBecomeFirstResponder)
            } else { record("ios_document_readonly_disabled_enforced", false) }
        } else { record("ios_modern_inputs_ready", false, details: runtimeDiagnostics.joined(separator: "; ")) }
        navigate("mantle://fixture/script-diagnostics/index.html")
        if await waitForPage("script-diagnostics/index.html"), let scene = canvas.scene {
            record("script_blocker_has_status_priority_over_late_css", scene.scriptBlocker != nil
                && status.text == scene.scriptBlocker && runtimeState != "error"
                && scene.diagnostics.contains { $0.contains("unsupported CSS selector") })
            let before = frameCount
            canvas.renderNow()
            record("script_blocker_survives_cached_repaint", status.text == scene.scriptBlocker && frameCount == before)
            record("runtime_failure_has_priority_over_script_blocker", pageStatusDiagnostic(gpuError: nil, runtimeState: "error",
                runtimeDiagnostics: ["JavaScript ReferenceError: missing"], scriptBlocker: scene.scriptBlocker,
                documentDiagnostics: scene.diagnostics) == "JavaScript ReferenceError: missing")
            do { try saveCapture("script-diagnostics.png"); record("script_diagnostics_gpu_capture", true) }
            catch { record("script_diagnostics_gpu_capture", false, details: error.localizedDescription) }
        } else { record("script_diagnostics_fixture_ready", false) }
        navigate("mantle://fixture/counter/index.html")
        let staticReady = await waitForPage("counter/index.html")
        record("navigation_clears_script_blocker_status", staticReady && canvas.scene?.scriptBlocker == nil && !(status.text ?? "").contains("module resolution rules"))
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
    private var checklistDeadline = TimeInterval.infinity
    // Harness queries use existing read-only geometry snapshots, scoped to exact
    // upstream HTML IDs. They neither inject scripts nor alter the page result.
    private func checklistBounds(_ identifier: String) -> CGRect? {
        let result: SpatialResult? = "erel".withCString { space in identifier.withCString { target in
            decoded(mantle_relative_query(engine, space, target, 0, MantlePoint(x: 0, y: 0)))
        } }
        guard let value = result?.value, let x = value["left"], let y = value["top"],
              let width = value["width"], let height = value["height"],
              [x, y, width, height].allSatisfy({ $0.isFinite }), width > 0, height > 0 else { return nil }
        return CGRect(x: x, y: y, width: width, height: height)
    }
    private func checklistItems(_ identifier: String) -> [PaintItem] {
        guard let bounds = checklistBounds(identifier) else { return [] }
        return canvas.scene?.items.filter {
            !$0.text.isEmpty && !$0.rect.isEmpty && bounds.contains(CGPoint(x: $0.rect.midX, y: $0.rect.midY))
        } ?? []
    }
    private func checklistScore() -> [Int]? {
        let text = checklistItems("score").map(\.text).joined(separator: " ")
        let expression = try! NSRegularExpression(pattern: "Your\\s+browser\\s+scores\\s+(\\d+)\\s+out\\s+of\\s+(\\d+)\\s+points", options: .caseInsensitive)
        let range = NSRange(text.startIndex..., in: text)
        guard let match = expression.firstMatch(in: text, range: range),
              let scoreRange = Range(match.range(at: 1), in: text), let maximumRange = Range(match.range(at: 2), in: text),
              let score = Int(text[scoreRange]), let maximum = Int(text[maximumRange]), maximum > 0, score >= 0, score <= maximum else { return nil }
        return [score, maximum]
    }
    private func checklistAction(_ identifier: String) -> PaintItem? {
        guard let bounds = checklistBounds(identifier) else { return nil }
        return canvas.scene?.items.filter {
            $0.clickable && $0.kind != "text" && !$0.rect.isEmpty && bounds.contains(CGPoint(x: $0.rect.midX, y: $0.rect.midY))
        }.min { $0.width * $0.height < $1.width * $1.height }
    }
    @MainActor private func waitChecklist(attempts: Int = 100, _ condition: () -> Bool) async -> Bool {
        var stable = 0
        for _ in 0..<attempts {
            if ProcessInfo.processInfo.systemUptime >= checklistDeadline { return false }
            if selfTestFinished { return false }
            if runtimeState == "error" && !loading { return false }
            if !loading && runtimeState == "waiting" && condition() { stable += 1 } else { stable = 0 }
            if stable >= 3 { return true }
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
        return false
    }
    @MainActor private func runChecklistTests() async {
        checklistDeadline = ProcessInfo.processInfo.systemUptime + 110
        func check(_ name: String, _ passed: Bool, _ details: String = "") { record(name, passed, details: details) }
        let settled = await waitChecklist(attempts: 1200) { self.checklistScore() != nil }
        let failedDependencies = resourceEvidence.filter { $0["kind"] as? String != "image" && $0["error"] != nil }
        let ready = settled && failedDependencies.isEmpty
        check("html5test_dependencies", failedDependencies.isEmpty, "Failed required resources: \(failedDependencies)")
        check("html5test_real_script_score", ready, "score=\(checklistScore() ?? []), state=\(runtimeState); " + runtimeDiagnostics.joined(separator: "; "))
        let categories = [("semantics", "Semantics"), ("deviceaccess", "Device Access"), ("multimedia", "Multimedia"),
                          ("graphicseffects", "3D, Graphics & Effects"), ("connectivity", "Connectivity"),
                          ("performanceintegration", "Performance & Integration"), ("offlinestorage", "Offline & Storage"), ("other", "Other")]
        let missingCategories = categories.filter { category in
            !checklistItems("category-" + category.0).contains { $0.kind == "text" && $0.text.caseInsensitiveCompare(category.1) == .orderedSame }
        }.map { $0.0 }
        check("html5test_all_categories", ready && missingCategories.isEmpty, "Missing rendered category sections: \(missingCategories)")
        guard ready else {
            for name in ["html5test_expand_row", "html5test_collapse_row", "html5test_missing_filter", "html5test_filter_restore", "html5test_gpu_capture", "html5test_scroll_without_vm", "html5test_navigation_cancels_reload", "html5test_fresh_fixture_callback", "html5test_fixture_filter_hides_supported", "html5test_reload_fresh_realm"] {
                check(name, false, "Blocked: unchanged site did not finish with a numeric score and waiting runtime")
            }
            finishSelfTests()
            return
        }
        do {
            try saveCapture("html5test-top.png")
            if let bounds = checklistBounds("score") {
                let maximum = max(0, scroll.contentSize.height - scroll.bounds.height)
                scroll.setContentOffset(CGPoint(x: 0, y: min(maximum, max(0, bounds.minY))), animated: false)
                _ = canvas.renderNow()
                try saveCapture("html5test-score.png")
            }
            check("html5test_gpu_capture", true, "Unfiltered results captured through GPU readback")
        } catch { check("html5test_gpu_capture", false, error.localizedDescription) }
        let detail = "row-elements.section.section"
        let initiallyCollapsed = checklistItems(detail).isEmpty
        if let action = checklistAction("row-elements.section") {
            activate(action)
            let expanded = await waitChecklist { self.checklistItems(detail).map(\.text).joined(separator: " ").contains("section element") }
            check("html5test_expand_row", initiallyCollapsed && expanded, "Named upstream detail row: " + detail)
            if let action = checklistAction("row-elements.section") {
                activate(action)
                let collapsed = await waitChecklist { self.checklistItems(detail).isEmpty }
                check("html5test_collapse_row", expanded && collapsed, "Same named detail row disappears after second activation")
            } else { check("html5test_collapse_row", false, "Section elements action disappeared") }
        } else {
            check("html5test_expand_row", false, "Section elements action is absent from its row")
            check("html5test_collapse_row", false, "Expansion action unavailable")
        }
        // Track actual rendered result statuses, not a score expectation. The
        // upstream inline child-row display override is avoided by collapsing first.
        let resultItems = checklistItems("results")
        let supported = resultItems.filter { ["Yes", "Prefixed"].contains($0.text.split(separator: " ").first.map(String.init) ?? "") }
        let missing = resultItems.filter { ["No", "Partial", "Buggy", "Unknown", "Disabled", "Not"].contains($0.text.split(separator: " ").first.map(String.init) ?? "") }
        let checkboxBounds = checklistBounds("only-missing")
        if !missing.isEmpty, let checkbox = canvas.scene?.items.first(where: {
            $0.kind == "checkbox" && !$0.checked && checkboxBounds?.contains(CGPoint(x: $0.rect.midX, y: $0.rect.midY)) == true
        }) {
            activate(checkbox)
            let filtered = await waitChecklist {
                guard let items = self.canvas.scene?.items else { return false }
                let ids = Set(items.map(\.id))
                return items.contains { $0.id == checkbox.id && $0.checked }
                    && supported.allSatisfy { !ids.contains($0.id) }
                    && missing.allSatisfy { original in items.contains { $0.id == original.id && $0.text == original.text } }
            }
            let filterScope = supported.isEmpty
                ? "No supported result rows were reported: checked state and preservation of \(missing.count) missing statuses verified; live hide proof unavailable. The separate JS fixture checks hiding a known supported class row."
                : "All \(supported.count) supported statuses disappear; all \(missing.count) missing statuses remain."
            check("html5test_missing_filter", filtered, filterScope)
            if let checkbox = canvas.scene?.items.first(where: { $0.id == checkbox.id && $0.kind == "checkbox" }) {
                activate(checkbox)
                let restored = await waitChecklist {
                    guard let items = self.canvas.scene?.items else { return false }
                    return items.contains { $0.id == checkbox.id && !$0.checked }
                        && (supported + missing).allSatisfy { original in items.contains { $0.id == original.id && $0.text == original.text } }
                }
                check("html5test_filter_restore", filtered && restored, "All original supported/missing status IDs restored; \(supported.count) supported and \(missing.count) missing")
            } else { check("html5test_filter_restore", false, "Filter checkbox disappeared") }
        } else {
            check("html5test_missing_filter", false, "Need actual missing result statuses and the unchecked #only-missing checkbox")
            check("html5test_filter_restore", false, "Filter setup unavailable")
        }
        if let bounds = checklistBounds("category-other") {
            do {
                let frames = frameCount
                let maximum = max(0, scroll.contentSize.height - scroll.bounds.height)
                scroll.setContentOffset(CGPoint(x: 0, y: min(maximum, max(0, bounds.minY))), animated: false)
                _ = canvas.renderNow()
                try saveCapture("html5test-final-category.png")
                let visible = scroll.bounds.intersects(bounds)
                scroll.setContentOffset(CGPoint(x: 0, y: maximum), animated: false)
                _ = canvas.renderNow()
                try saveCapture("html5test-bottom.png")
                check("html5test_scroll_without_vm", visible && maximum > 0 && abs(scroll.contentOffset.y - maximum) < 1 && frameCount == frames,
                      "Final category and document bottom captured; frame calls \(frames)→\(frameCount)")
            } catch { check("html5test_scroll_without_vm", false, error.localizedDescription) }
        } else { check("html5test_scroll_without_vm", false, "Final category has no rendered geometry") }
        check("html5test_final_runtime", runtimeState == "waiting" && canvas.lastError == nil, runtimeDiagnostics.joined(separator: "; "))
        let initialRealm = engineGeneration
        let initialURL = canvas.scene?.url ?? "https://html5test.co/"
        tests.append(["name": "html5test_first_run_evidence", "passed": runtimeState == "waiting",
                      "generation": generation, "engineGeneration": initialRealm, "url": initialURL,
                      "score": checklistScore() ?? [], "pageTexts": canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? [],
                      "javascript": javascriptStatistics, "resources": resourceEvidence, "runtimeDiagnostics": runtimeDiagnostics])
        guard !selfTestFinished else { return }
        if ProcessInfo.processInfo.systemUptime < checklistDeadline {
            // Start a network-backed reload, then supersede it before its first
            // response can install a document. Stale deliveries are generation guarded.
            navigate(initialURL, recordHistory: false)
            let cancelledGeneration = generation
            navigate("mantle://fixture/javascript/index.html", recordHistory: false)
            let fixtureGeneration = generation
            let fixtureReady = await waitChecklist(attempts: 200) {
                self.generation == fixtureGeneration && self.renderedGeneration == fixtureGeneration
                    && self.engineGeneration != initialRealm
                    && self.canvas.scene?.url == "mantle://fixture/javascript/index.html"
                    && self.canvas.scene?.items.contains(where: { $0.text == "Count: 0" }) == true
            }
            guard !selfTestFinished else { return }
            check("html5test_navigation_cancels_reload", fixtureReady && fixtureGeneration > cancelledGeneration,
                  "Cancelled generation \(cancelledGeneration); fixture generation \(fixtureGeneration); native realm \(initialRealm)→\(engineGeneration)")
            if fixtureReady, let button = canvas.scene?.items.first(where: { $0.kind == "button" && $0.text == "Add one" }) {
                activate(button)
                let callback = await waitChecklist {
                    self.generation == fixtureGeneration && self.canvas.scene?.items.contains(where: { $0.text == "Count: 1" }) == true
                }
                guard !selfTestFinished else { return }
                check("html5test_fresh_fixture_callback", callback, "New document callback advances its own Count0→Count1 state")
            } else { check("html5test_fresh_fixture_callback", false, "Fresh JS fixture or button did not become ready") }
            if fixtureReady, let checkbox = canvas.scene?.items.first(where: { $0.kind == "checkbox" && !$0.checked }) {
                activate(checkbox)
                let hidden = await waitChecklist {
                    guard let items = self.canvas.scene?.items else { return false }
                    return items.contains { $0.id == checkbox.id && $0.checked }
                        && !items.contains { $0.text == "Implemented feature" }
                        && items.contains { $0.text == "Missing feature" }
                }
                check("html5test_fixture_filter_hides_supported", hidden, "Independent fixture proves a known supported class row hides while a missing class row remains")
            } else { check("html5test_fixture_filter_hides_supported", false, "Fresh fixture checkbox unavailable") }
            guard !selfTestFinished else { return }
            let fixtureRealm = engineGeneration
            navigate(initialURL, recordHistory: false)
            let reloadedGeneration = generation
            let reloaded = await waitChecklist(attempts: 900) {
                self.generation == reloadedGeneration && self.renderedGeneration == reloadedGeneration
                    && self.engineGeneration != initialRealm && self.engineGeneration != fixtureRealm
                    && self.canvas.scene?.url == initialURL && self.checklistScore() != nil
                    && categories.allSatisfy { category in
                        self.checklistItems("category-" + category.0).contains { $0.kind == "text" && $0.text.caseInsensitiveCompare(category.1) == .orderedSame }
                    }
            }
            guard !selfTestFinished else { return }
            let reloadFailures = resourceEvidence.filter { $0["kind"] as? String != "image" && $0["error"] != nil }
            check("html5test_reload_fresh_realm", reloaded && reloadFailures.isEmpty && canvas.lastError == nil,
                  "Native realms \(initialRealm)→\(fixtureRealm)→\(engineGeneration); score=\(checklistScore() ?? []); required resource failures=\(reloadFailures); " + runtimeDiagnostics.joined(separator: "; "))
        } else {
            for name in ["html5test_navigation_cancels_reload", "html5test_fresh_fixture_callback", "html5test_fixture_filter_hides_supported", "html5test_reload_fresh_realm"] {
                check(name, false, "Blocked by the bounded checklist deadline")
            }
        }

        finishSelfTests()
    }
    private var test262Snapshot: Test262Snapshot? { decoded(mantle_test262_snapshot(engine)) }
    @discardableResult private func test262Activate(_ identifier: String) -> Bool {
        guard let bounds = checklistBounds(identifier), let item = canvas.scene?.items.first(where: {
            $0.kind == "button" && bounds.contains(CGPoint(x: $0.rect.midX, y: $0.rect.midY))
        }) else { return false }
        activate(item)
        return true
    }
    @MainActor private func runTest262Tests() async {
        let result = await runTest262FixtureChecks(
            snapshot: { self.test262Snapshot }, activate: { self.test262Activate($0) },
            refresh: { self.scheduleFrame() }, render: { self.canvas.renderNow() },
            text: { self.checklistItems($0).map(\.text).joined(separator: " ") },
            capture: { name in
                if name == "test262-nonpasses.png", let bounds = self.checklistBounds("t262-page") {
                    let maximum = max(0, self.scroll.contentSize.height - self.scroll.bounds.height)
                    self.scroll.setContentOffset(CGPoint(x: 0, y: min(maximum, max(0, bounds.minY - 20))), animated: false)
                    _ = self.canvas.renderNow()
                }
                try self.saveCapture(name)
            },
            check: { self.record($0, $1, details: $2) }, shouldStop: { self.selfTestFinished })
        guard !selfTestFinished else { return }
        test262Evidence = result?.evidence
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
        if CommandLine.arguments.contains("--test262") {
            test262Evidence = test262Evidence ?? test262Snapshot?.evidence
            if test262Snapshot?.running == true { _ = test262Activate("t262-stop") }
        }
        let isSimulator: Bool
        #if targetEnvironment(simulator)
        isSimulator = true
        #else
        isSimulator = false
        #endif
        let report: [String: Any] = [
            "platform": "iOS", "simulator": isSimulator, "tests": tests,
            "test262": test262Evidence ?? [:],
            "runID": CommandLine.arguments.firstIndex(of: "--self-test-run-id").flatMap { index in
                index + 1 < CommandLine.arguments.count ? CommandLine.arguments[index + 1] : nil
            } ?? "manual",
            "artifacts": capturedArtifacts,
            "passed": tests.allSatisfy { ($0["passed"] as? Bool) == true },
            "firstGpuSubmissionMs": firstPaintMilliseconds ?? -1,
            "readyGpuSubmissionMs": readyPaintMilliseconds ?? -1,
            "frameCalls": frameCount, "resources": resourceEvidence, "javascript": javascriptStatistics, "gpu": canvas.statistics, "spatial": spatialStatistics,
            "physicalTouchVerified": false, "textInputParityVerified": false,
            "physicalDeviceExecutionVerified": !isSimulator && tests.allSatisfy { ($0["passed"] as? Bool) == true }, "worldwideDistributionVerified": false,
            "startupMeasurement": "App delegate entry to GPU submission, excluding dynamic loader; not physical display presentation",
            "capture": "GPU viewport readback", "runtime": "Document-owned Rustscript VM",
            "screenScale": view.window?.windowScene?.screen.scale ?? traitCollection.displayScale,
            "screenMaximumFramesPerSecond": view.window?.screen.maximumFramesPerSecond ?? 0,
            "systemVersion": UIDevice.current.systemVersion,
            "status": status.text ?? "",
            "pageTexts": canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? [],
            "runtimeDiagnostics": runtimeDiagnostics,
        ]
        do {
            try FileManager.default.createDirectory(at: reportDirectory, withIntermediateDirectories: true)
            let data = try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
            try data.write(to: reportDirectory.appendingPathComponent("self-test.json"), options: .atomic)
            print("Mantle iOS self-test report: \(reportDirectory.path)/self-test.json")
        } catch { status.text = "Could not write self-test report: \(error.localizedDescription)" }
    }
}
