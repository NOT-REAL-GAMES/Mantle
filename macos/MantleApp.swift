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

private struct PaintItem: Decodable {
    let id: UInt64
    let kind: String
    let x, y, width, height: Double
    let text, href, src: String
    let color, background, borderColor: [Double]
    let borderWidth, radius, fontSize: Double
    let bold: Bool
    let clip: [Double]?
    let label: String?
    var rect: NSRect { NSRect(x: x, y: y, width: max(0, width), height: max(0, height)) }
    var clippingRect: NSRect? {
        guard let clip, clip.count == 4 else { return nil }
        return NSRect(x: clip[0], y: clip[1], width: max(0, clip[2]), height: max(0, clip[3]))
    }
}
private struct Scene: Decodable {
    let title, url: String
    let width, height, contentHeight: Double
    let items: [PaintItem]
    let diagnostics: [String]
}
private struct Resource: Decodable { let url, kind: String; let node: UInt64 }
private struct OpenResult: Decodable { let generation: UInt64?; let resources: [Resource]?; let error: String? }
private struct FrameResult: Decodable {
    let scene: Scene?
    let runtimeState: String
    let nextWakeMs: Double?
    let diagnostics: [String]
}

private func decoded<T: Decodable>(_ pointer: UnsafeMutablePointer<CChar>?) -> T? {
    guard let pointer else { return nil }
    defer { mantle_string_free(pointer) }
    let data = Data(String(cString: pointer).utf8)
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return try? decoder.decode(T.self, from: data)
}
private func font(_ size: CGFloat, _ bold: Bool) -> NSFont {
    NSFont.systemFont(ofSize: max(1, size), weight: bold ? .semibold : .regular)
}
private func color(_ components: [Double]) -> NSColor {
    guard components.count == 4 else { return .clear }
    return NSColor(srgbRed: components[0], green: components[1], blue: components[2], alpha: components[3])
}
private func textAttributes(_ size: CGFloat, _ bold: Bool, _ foreground: NSColor = .labelColor) -> [NSAttributedString.Key: Any] {
    [.font: font(size, bold), .foregroundColor: foreground]
}

private let measureText: @convention(c) (UnsafePointer<CChar>?, Float, Int32, Float, UnsafeMutablePointer<Float>?, UnsafeMutablePointer<Float>?) -> Void = { text, size, bold, maxWidth, outWidth, outHeight in
    let value = text.map { String(cString: $0) } ?? ""
    let attributed = NSAttributedString(string: value, attributes: textAttributes(CGFloat(size), bold != 0))
    let framesetter = CTFramesetterCreateWithAttributedString(attributed)
    let measured = CTFramesetterSuggestFrameSizeWithConstraints(framesetter, CFRange(location: 0, length: 0), nil, CGSize(width: max(1, CGFloat(maxWidth)), height: .greatestFiniteMagnitude), nil)
    outWidth?.pointee = Float(ceil(measured.width))
    outHeight?.pointee = Float(max(ceil(measured.height), ceil(font(CGFloat(size), bold != 0).ascender - font(CGFloat(size), bold != 0).descender)))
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

private final class ControlClip: NSView {
    override var isFlipped: Bool { true }
}
private final class WindowContent: NSView {
    override var isOpaque: Bool { true }
    override func draw(_ dirtyRect: NSRect) {
        NSColor.windowBackgroundColor.setFill()
        dirtyRect.fill()
    }
}
private final class Canvas: NSView, NSTextFieldDelegate {
    weak var browser: Browser?
    var scene: Scene?
    var images: [String: NSImage] = [:]
    private(set) var controls: [UInt64: NSControl] = [:]
    private var wrappers: [UInt64: ControlClip] = [:]
    private var itemsByID: [UInt64: PaintItem] = [:]
    private var acceptedInput: [UInt64: String] = [:]
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { true }

    func clear() {
        window?.makeFirstResponder(nil)
        controls.removeAll()
        for wrapper in wrappers.values { wrapper.removeFromSuperview() }
        wrappers.removeAll()
        itemsByID.removeAll()
        acceptedInput.removeAll()
        scene = nil
        images.removeAll()
        needsDisplay = true
    }

    func install(_ scene: Scene, viewport: NSSize) {
        self.scene = scene
        frame.size = NSSize(width: max(1, viewport.width), height: max(viewport.height, CGFloat(scene.contentHeight)))
        itemsByID = Dictionary(uniqueKeysWithValues: scene.items.filter { ["button", "link", "input"].contains($0.kind) }.map { ($0.id, $0) })
        for (id, control) in controls where itemsByID[id] == nil {
            control.removeFromSuperview()
            wrappers.removeValue(forKey: id)?.removeFromSuperview()
            controls.removeValue(forKey: id)
        }
        for item in scene.items where ["button", "link", "input"].contains(item.kind) {
            let control: NSControl
            if let existing = controls[item.id], (item.kind == "input") == (existing is NSTextField) {
                control = existing
            } else {
                controls[item.id]?.removeFromSuperview()
                if item.kind == "input" {
                    let field = NSTextField()
                    field.delegate = self
                    field.isEditable = true
                    field.isSelectable = true
                    field.bezelStyle = .roundedBezel
                    field.setAccessibilityRole(.textField)
                    control = field
                } else {
                    let button = NSButton()
                    button.target = self
                    button.action = #selector(activate(_:))
                    button.bezelStyle = .rounded
                    // The document's CSS paints the box; AppKit retains native
                    // activation, keyboard focus and accessibility for the title.
                    button.isBordered = false
                    button.setAccessibilityRole(item.kind == "link" ? .link : .button)
                    control = button
                }
                control.identifier = NSUserInterfaceItemIdentifier(String(item.id))
                controls[item.id] = control
                let wrapper = wrappers[item.id] ?? ControlClip()
                wrapper.clipsToBounds = true
                wrappers[item.id] = wrapper
                if wrapper.superview == nil { addSubview(wrapper) }
                wrapper.addSubview(control)
            }
            let visible = item.clippingRect.map { item.rect.intersection($0) } ?? item.rect
            let rectangle = visible.isEmpty || visible.isNull ? NSRect(origin: item.rect.origin, size: .zero) : visible
            wrappers[item.id]?.frame = rectangle
            wrappers[item.id]?.isHidden = rectangle.isEmpty
            control.frame = NSRect(x: item.x - rectangle.minX, y: item.y - rectangle.minY, width: max(0, item.width), height: max(0, item.height))
            control.font = font(CGFloat(item.fontSize), item.bold)
            if let field = control as? NSTextField {
                // Preserve composition; ordinary model changes still update a
                // focused editor while retaining the selection when possible.
                if let editor = field.currentEditor() as? NSTextView {
                    if !editor.hasMarkedText(), editor.string != item.text {
                        let selection = editor.selectedRange()
                        editor.string = item.text
                        let length = item.text.utf16.count
                        let location = min(selection.location, length)
                        editor.setSelectedRange(NSRange(location: location, length: min(selection.length, length - location)))
                        field.stringValue = item.text
                    }
                } else { field.stringValue = item.text }
                field.textColor = color(item.color)
                field.backgroundColor = color(item.background)
                acceptedInput[item.id] = item.text
                field.setAccessibilityLabel(item.label ?? "Text input")
            } else if let button = control as? NSButton {
                button.title = item.text
                button.contentTintColor = color(item.color)
                button.bezelColor = (item.background.last ?? 0) > 0 ? color(item.background) : nil
                button.alignment = item.kind == "link" ? .left : .center
                button.setAccessibilityLabel(item.label ?? item.text)
            }
        }
        setAccessibilityRole(.group)
        setAccessibilityLabel(scene.title.isEmpty ? "Document" : scene.title)
        let accessibilityItems: [Any] = scene.items.compactMap { item -> Any? in
            if let control = controls[item.id], ["button", "link", "input"].contains(item.kind) { return control }
            guard item.kind == "text", !item.text.isEmpty else { return nil }
            let element = NSAccessibilityElement()
            element.setAccessibilityRole(.staticText)
            element.setAccessibilityLabel(item.text)
            element.setAccessibilityParent(self)
            if let window { element.setAccessibilityFrame(window.convertToScreen(convert(item.rect, to: nil))) }
            return element
        }
        setAccessibilityChildren(accessibilityItems)
        needsDisplay = true
    }
    @objc private func activate(_ sender: NSControl) {
        guard let id = sender.identifier.flatMap({ UInt64($0.rawValue) }), let item = itemsByID[id] else { return }
        browser?.sendEvent(id, "click", "", "")
        if item.kind == "link", !item.href.isEmpty { browser?.navigate(item.href) }
    }
    func controlTextDidChange(_ notification: Notification) {
        guard let field = notification.object as? NSTextField,
              let id = field.identifier.flatMap({ UInt64($0.rawValue) }) else { return }
        let value = (field.currentEditor() as? NSTextView)?.string ?? field.stringValue
        if value.contains("\0") || value.utf8.count > 8192 || browser?.sendEvent(id, "input", value, "") == false {
            let previous = acceptedInput[id] ?? ""
            field.stringValue = previous
            if let editor = field.currentEditor() as? NSTextView { editor.unmarkText(); editor.string = previous }
            if value.contains("\0") || value.utf8.count > 8192 { browser?.inputRejected() }
        } else { acceptedInput[id] = value }
    }
    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        if commandSelector == #selector(NSResponder.insertNewline(_:)),
           let id = control.identifier.flatMap({ UInt64($0.rawValue) }) {
            browser?.sendEvent(id, "keydown", (control as? NSTextField)?.stringValue ?? "", "Enter")
            return true
        }
        return false
    }
    override func draw(_ dirtyRect: NSRect) {
        NSColor.white.setFill()
        dirtyRect.fill()
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        if let scene {
            for item in scene.items where item.rect.intersects(dirtyRect) {
                context.saveGState()
                if let clip = item.clippingRect { context.clip(to: clip) }
                let rectangle = item.rect
                if item.kind == "box" || item.kind == "button" {
                    let shape = NSBezierPath(roundedRect: rectangle, xRadius: CGFloat(item.radius), yRadius: CGFloat(item.radius))
                    color(item.background).setFill()
                    shape.fill()
                    if item.borderWidth > 0 {
                        color(item.borderColor).setStroke()
                        shape.lineWidth = CGFloat(item.borderWidth)
                        shape.stroke()
                    }
                } else if item.kind == "text" {
                    let attributed = NSAttributedString(string: item.text, attributes: textAttributes(CGFloat(item.fontSize), item.bold, color(item.color)))
                    let framesetter = CTFramesetterCreateWithAttributedString(attributed)
                    context.saveGState()
                    context.textMatrix = .identity
                    context.translateBy(x: rectangle.minX, y: rectangle.maxY)
                    context.scaleBy(x: 1, y: -1)
                    let path = CGPath(rect: CGRect(origin: .zero, size: rectangle.size), transform: nil)
                    let frame = CTFramesetterCreateFrame(framesetter, CFRange(location: 0, length: 0), path, nil)
                    CTFrameDraw(frame, context)
                    context.restoreGState()
                } else if item.kind == "image" {
                    if let image = images[item.src] {
                        image.draw(in: rectangle, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                    } else {
                        NSColor(white: 0.94, alpha: 1).setFill()
                        rectangle.fill()
                    }
                }
                context.restoreGState()
            }
        }
        browser?.didPaint()
    }
}

private final class Browser: NSObject, NSWindowDelegate {
    let window: NSWindow
    let address = NSTextField()
    let status = NSTextField(labelWithString: "")
    let canvas = Canvas()
    let scroll = NSScrollView()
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
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }
    deinit { activeFetch?.cancel(); wakeTimer?.invalidate(); mantle_destroy(engine) }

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
        scroll.drawsBackground = true
        scroll.backgroundColor = .white
        scroll.documentView = canvas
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
            status.leadingAnchor.constraint(equalTo: content.leadingAnchor, constant: 12), status.trailingAnchor.constraint(equalTo: content.trailingAnchor, constant: -12), status.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -5), status.heightAnchor.constraint(equalToConstant: 16),
            back.widthAnchor.constraint(equalToConstant: 30), forward.widthAnchor.constraint(equalToConstant: 30), reload.widthAnchor.constraint(equalToConstant: 30),
        ])
        updateHistoryButtons()
    }
    @objc private func addressEntered() {
        var text = address.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "https://" + text }
        navigate(text)
    }
    @objc private func goBack() { if historyIndex > 0 { historyIndex -= 1; navigate(history[historyIndex], recordHistory: false) } }
    @objc private func goForward() { if historyIndex + 1 < history.count { historyIndex += 1; navigate(history[historyIndex], recordHistory: false) } }
    @objc private func reloadPage() { if let documentURL { navigate(documentURL.absoluteString, recordHistory: false) } }
    private func updateHistoryButtons() { back.isEnabled = historyIndex > 0; forward.isEnabled = historyIndex + 1 < history.count }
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
                    if let image = self.decodePNG(data, cacheKey: resource.url) { self.canvas.images[resource.url] = image; self.canvas.needsDisplay = true }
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
    private func decodePNG(_ data: Data, cacheKey: String? = nil) -> NSImage? {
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
        return NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height))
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
        guard let result: FrameResult = decoded(mantle_frame(engine, Float(viewport.width), Float(viewport.height), measureText)) else {
            status.stringValue = "Invalid renderer response"
            return
        }
        frameCount += 1
        runtimeState = result.runtimeState
        if let scene = result.scene {
            canvas.install(scene, viewport: viewport)
            renderedGeneration = generation
            window.title = scene.title.isEmpty ? "Mantle" : "\(scene.title) — Mantle"
        }
        if let diagnostic = result.diagnostics.last ?? canvas.scene?.diagnostics.last { status.stringValue = diagnostic }
        else { status.stringValue = loading ? "Loading…" : "Ready" }
        if result.runtimeState == "runnable" { scheduleFrame() }
        else if result.runtimeState == "waiting", let delay = result.nextWakeMs {
            wakeTimer = Timer.scheduledTimer(withTimeInterval: max(0.001, delay / 1000), repeats: false) { [weak self] _ in self?.scheduleFrame() }
        }
        if !loading, readyPaintMs == nil { canvas.needsDisplay = true }
    }
    func didPaint() {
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
    private func triggerModesIfReady() {
        guard !loading, canvas.scene != nil, readyPaintMs != nil, runtimeState != "runnable" else { return }
        if CommandLine.arguments.contains("--self-test"), !selfTestStarted {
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
        tests.append(["name": "source_rejects_nul_before_c_abi", "passed": sourceText(Data("console.log(1);\0invalid suffix".utf8)) == nil])
        let initial = canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? []
        if let button = canvas.controls.values.compactMap({ $0 as? NSButton }).first(where: { $0.title == "Add one" }) {
            button.performClick(nil)
            tests.append(["name": "native_counter_button_action", "dispatched": true])
        } else { tests.append(["name": "native_counter_button_action", "dispatched": false]) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { [weak self] in
            guard let self else { return }
            let after = self.canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? []
            self.tests.append(["name": "counter_scene_changed", "passed": initial != after, "before": initial, "after": after])
            self.exportEvidence("counter")
            if let link = self.canvas.controls.values.compactMap({ $0 as? NSButton }).first(where: { $0.title == "Open the form" }) { link.performClick(nil) }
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
        guard let field = canvas.controls.values.compactMap({ $0 as? NSTextField }).first else {
            tests.append(["name": "native_form", "passed": false]); testScroll(); return
        }
        window.makeFirstResponder(field)
        tests.append(["name": "native_input_accessibility_label", "passed": field.accessibilityLabel() == "Your name"])
        let identity = ObjectIdentifier(field)
        if let editor = field.currentEditor() as? NSTextView { editor.insertText("Mantle native input", replacementRange: NSRange(location: 0, length: editor.string.utf16.count)) }
        else { field.stringValue = "Mantle native input"; canvas.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field)) }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in
            guard let self else { return }
            let reused = self.canvas.controls.values.contains { ObjectIdentifier($0) == identity }
            self.tests.append(["name": "focused_input_reused", "passed": reused && field.currentEditor() != nil])
            self.tests.append(["name": "native_input_updates_document", "passed": self.canvas.scene?.items.contains { $0.text == "Hello, Mantle native input" } == true])
            if let editor = field.currentEditor() as? NSTextView { _ = self.canvas.control(field, textView: editor, doCommandBy: #selector(NSResponder.insertNewline(_:))) }
            self.exportEvidence("form")
            if let clear = self.canvas.controls.values.compactMap({ $0 as? NSButton }).first(where: { $0.title == "Clear name" }) { clear.performClick(nil) }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { [weak self] in
                guard let self else { return }
                let displayed = (field.currentEditor() as? NSTextView)?.string ?? field.stringValue
                self.tests.append(["name": "focused_input_clear_updates_editor", "passed": displayed.isEmpty && self.canvas.scene?.items.contains { $0.text.trimmingCharacters(in: .whitespaces) == "Hello," } == true])
                // A rejected oversized input must restore the last accepted value.
                field.stringValue = String(repeating: "a", count: 8193)
                if let editor = field.currentEditor() as? NSTextView { editor.string = field.stringValue }
                self.canvas.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
                let restored = (field.currentEditor() as? NSTextView)?.string ?? field.stringValue
                self.tests.append(["name": "native_input_byte_limit_restores_value", "passed": restored.isEmpty])
                field.stringValue = "safe\0suffix"
                if let editor = field.currentEditor() as? NSTextView { editor.string = field.stringValue }
                self.canvas.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
                let nulRestored = (field.currentEditor() as? NSTextView)?.string ?? field.stringValue
                self.tests.append(["name": "native_input_rejects_nul", "passed": nulRestored.isEmpty])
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
                    self.finishSelfTest()
                }
            }
        }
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
        window.contentView?.displayIfNeeded()
        if let view = window.contentView, let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) {
            view.cacheDisplay(in: view.bounds, to: bitmap)
            if let png = bitmap.representation(using: .png, properties: [:]) { try? png.write(to: directory.appendingPathComponent("\(name).png")) }
        }
        let evidence: [String: Any] = ["url": address.stringValue, "title": window.title, "texts": canvas.scene?.items.map(\.text).filter { !$0.isEmpty } ?? [], "diagnostics": canvas.scene?.diagnostics ?? [], "status": status.stringValue, "contentHeight": canvas.scene?.contentHeight ?? 0, "viewportHeight": scroll.contentSize.height, "controls": canvas.controls.count]
        if let data = try? JSONSerialization.data(withJSONObject: evidence, options: [.prettyPrinted, .sortedKeys]) { try? data.write(to: directory.appendingPathComponent("\(name).json")) }
    }
    private func finishSelfTest() {
        let directory = reportDirectory()
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let result: [String: Any] = ["tests": tests, "firstPaintMs": firstPaintMs ?? -1, "readyPaintMs": readyPaintMs ?? -1, "firstPaintUnixSeconds": firstPaintUnixSeconds ?? 0, "readyPaintUnixSeconds": readyPaintUnixSeconds ?? 0, "startupMeasurement": "Swift application entry to first document paint, excluding dynamic-loader startup", "physicalFootprintBytes": footprint() ?? 0, "frameCalls": frameCount, "physicalUserInteractionVerified": false, "nativeWindowActionsVerified": true, "runtime": "Mantle document-owned Rustscript VM", "renderer": "Mantle HTML/CSS display list with AppKit/CoreText"]
        if let data = try? JSONSerialization.data(withJSONObject: result, options: [.prettyPrinted, .sortedKeys]) { try? data.write(to: directory.appendingPathComponent("self-test.json")) }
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
        let startMemory = footprint() ?? 0
        let configuredSeconds = ProcessInfo.processInfo.environment["MANTLE_METRICS_SECONDS"] ?? ProcessInfo.processInfo.environment["MANTLE_METRICS_IDLE_SECONDS"] ?? "30"
        let seconds = CommandLine.arguments.contains("--startup-only") ? 0 : min(60, max(0, Double(configuredSeconds) ?? 30))
        Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            guard let self else { return }
            let wall = ProcessInfo.processInfo.systemUptime - startWall
            let cpu = self.cpuTime() - startCPU
            let report: [String: Any] = [
                "url": self.address.stringValue, "firstPaintMs": self.firstPaintMs ?? -1,
                "readyPaintMs": self.readyPaintMs ?? -1,
                "firstPaintUnixSeconds": self.firstPaintUnixSeconds ?? 0,
                "readyPaintUnixSeconds": self.readyPaintUnixSeconds ?? 0,
                "startupMeasurement": "Swift application entry to first document paint, excluding dynamic-loader startup",
                "physicalFootprintBeforeIdleBytes": startMemory,
                "physicalFootprintAfterIdleBytes": self.footprint() ?? 0,
                "idleWallSeconds": wall, "idleCpuSeconds": cpu,
                "idleCpuPercentOneCore": cpu / wall * 100,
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
    func applicationDidFinishLaunching(_ notification: Notification) {
        browser = Browser()
        let menu = NSMenu()
        let appItem = NSMenuItem()
        menu.addItem(appItem)
        let appMenu = NSMenu()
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
