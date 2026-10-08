import Foundation
import CryptoKit
import CoreGraphics
import CoreText

// Shared trusted document ABI, resource streaming and scene types for Apple hosts.
let maximumDocumentBytes = 1_048_576
let maximumResourceBytes = 1_048_576
let maximumCodeBytes = 262_144
let maximumNavigationBytes = 8_388_608
let maximumImagePixels: UInt64 = 4_000_000

// Logical effect updates are independent of display presentation. Hosts sample
// the latest elapsed tick once per paint opportunity; missed ticks are skipped.
let spatialAnimationUpdatesPerSecond = 240.0
let spatialAnimationTickInterval = 1.0 / spatialAnimationUpdatesPerSecond
func spatialAnimationTime(_ elapsed: Double) -> Double {
    let tick = floor(max(0, elapsed) * spatialAnimationUpdatesPerSecond)
    let seconds = tick / spatialAnimationUpdatesPerSecond
    // Division can round down by an ULP. Preserve the tick when CSS multiplies
    // this time by the same rate to select its deterministic random state.
    return seconds * spatialAnimationUpdatesPerSecond < tick ? seconds.nextUp : seconds
}
func spatialAnimationClockChecks() -> [[String: Any]] {
    let interval = spatialAnimationTickInterval
    let stable = (0..<2400).allSatisfy { tick in
        let elapsed = (Double(tick) + 0.5) * interval
        return floor(spatialAnimationTime(elapsed) * spatialAnimationUpdatesPerSecond) == Double(tick)
    }
    return [
        ["name": "animation_clock_changes_at_240_hz", "passed": spatialAnimationTime(0) == 0
            && spatialAnimationTime(interval * 0.999) == 0
            && floor(spatialAnimationTime(interval) * spatialAnimationUpdatesPerSecond) == 1],
        ["name": "animation_clock_samples_latest_tick_without_rounding_back", "passed": stable
            && floor(spatialAnimationTime(1.5) * spatialAnimationUpdatesPerSecond) == 360],
    ]
}

typealias FetchedResource = (Data, URL, String?)

struct HTMLTextResult: Decodable {
    let source, encoding, error: String?
    let hadErrors: Bool?
}
func decodeHTML(_ data: Data, transportEncoding: String?, fixture: Bool = false) -> HTMLTextResult? {
    data.withUnsafeBytes { bytes in
        decoded(mantle_decode_html(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count,
                                   transportEncoding ?? "", fixture ? "utf-8" : "windows-1252"))
    }
}
func htmlDecodingChecks() -> [[String: Any]] {
    let legacy = Data(Array("<meta charset=utf-8><p>Leita a".utf8) + [0xf0] + Array(" myndum</p>".utf8))
    let response = decodeHTML(legacy, transportEncoding: "ISO-8859-1")
    let bom = decodeHTML(Data([0xef, 0xbb, 0xbf] + Array("<p>東京</p>".utf8)), transportEncoding: "ISO-8859-1")
    let nul = decodeHTML(Data("<p>a\0b</p>".utf8), transportEncoding: "utf-8")
    return [
        ["name": "html_http_charset_overrides_conflicting_meta", "passed": response?.source?.contains("Leita að myndum") == true && response?.encoding == "windows-1252"],
        ["name": "html_bom_overrides_http_charset", "passed": bom?.source == "<p>東京</p>" && bom?.encoding == "UTF-8"],
        ["name": "html_nul_replaced_before_c_string_boundary", "passed": nul?.source == "<p>a�b</p>"],
    ]
}

func sourceText(_ data: Data) -> String? {
    guard let text = String(data: data, encoding: .utf8), !text.contains("\0") else { return nil }
    return text
}

struct PaintItem: Decodable {
    struct Variation: Decodable { let tag: String; let value: Double }
    let id: UInt64
    let kind: String
    let checked, clickable: Bool
    let inputType, placeholder: String?
    let readOnly, disabled, required, multiple: Bool?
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
    var rect: CGRect { CGRect(x: x, y: y, width: max(0, width), height: max(0, height)) }
    var textRect: CGRect {
        guard contentRect.count == 4 else { return rect }
        return CGRect(x: contentRect[0], y: contentRect[1], width: max(0, contentRect[2]), height: max(0, contentRect[3]))
    }
    var clippingRect: CGRect? {
        guard let clip, clip.count == 4 else { return nil }
        return CGRect(x: clip[0], y: clip[1], width: max(0, clip[2]), height: max(0, clip[3]))
    }
}

/// The HTML single-line value algorithm, also enforced by the Rust document.
/// Invalid intermediate email/URL strings are editable; validity is separate.
func sanitizedInputValue(_ value: String, type: String, multiple: Bool = false) -> String {
    let line = value.replacingOccurrences(of: "\r", with: "").replacingOccurrences(of: "\n", with: "")
    let whitespace = CharacterSet(charactersIn: "\u{0009}\u{000A}\u{000C}\u{000D} ")
    if type == "email" && multiple {
        return line.components(separatedBy: ",").map { $0.trimmingCharacters(in: whitespace) }.joined(separator: ",")
    }
    return type == "email" || type == "url" ? line.trimmingCharacters(in: whitespace) : line
}
struct Scene: Decodable {
    let title, url: String
    let width, height, contentHeight: Double
    let items: [PaintItem]
    let diagnostics: [String]
    let scriptBlocker: String?
    let calcStatistics: [String: Int]?
}

/// A later cosmetic warning must not hide why a page's script could not run.
/// Keep the full diagnostic arrays intact for evidence and detailed inspection.
func pageStatusDiagnostic(gpuError: String?, runtimeState: String, runtimeDiagnostics: [String],
                          scriptBlocker: String?, documentDiagnostics: [String]) -> String? {
    if let gpuError { return gpuError }
    if runtimeState == "error" { return runtimeDiagnostics.last ?? "Page execution failed" }
    return scriptBlocker ?? runtimeDiagnostics.last ?? documentDiagnostics.last
}
struct Resource: Decodable {
    let url, kind: String
    let node: UInt64
    let request: UInt64?
    var isJavaScript: Bool { kind == "javascript" || kind == "javascript-module" }
    var realmOwned: Bool { isJavaScript || kind == "rustscript" || (request ?? 0) != 0 }
}
struct OpenResult: Decodable { let generation: UInt64?; let resources: [Resource]?; let error: String? }
struct FrameResult: Decodable {
    let scene: Scene?
    let runtimeState: String
    let nativeWorkActive: Bool
    let nextWakeMs: Double?
    let diagnostics: [String]
    let resources: [Resource]?
    let javascriptStatistics: [String: Double]?
}
struct SpatialResult: Decodable { let ok: Bool?; let pendingLayout: Bool?; let error: String?; let weights: [Double]?; let value: [String: Double]? }

let test262FixtureAddress = "mantle://fixture/test262/index.html"
let test262PrimaryVariants = 80410
private let test262BodySHA256 = "44305eb0831db37ab10e98ffef13d76dc7a84f6babacb9fe51317812ff6a3881"
struct Test262Environment: Codable {
    let timeZone, locale, platform: String
    let secondsFromGMT: Int
}
struct Test262Profile: Codable { let fuel, activeMilliseconds, heapBytes: Int }
struct Test262Deadline: Codable { let activeMilliseconds: Int; let cooperative: Bool }
struct Test262DiagnosticMemory: Codable {
    let retainedUIBytes, uiLimitBytes, sourceBufferBytes, peakSourceBufferBytes: UInt64
    let sourceBufferLimitBytes, uiReasonLimitBytes: UInt64
    let accounting: String
}
struct Test262Snapshot: Codable {
    let state: String
    let running: Bool
    let completed, total, pending: Int
    let counts: [String: Int]
    let current, phase: String?
    let activeMicros: UInt64
    let reportDirectory, error, runId: String?
    let environment: Test262Environment?
    let edition, testSources, resources: Int
    let corpusCommit, testTreeSHA256, harnessTreeSHA256, specificationSHA256: String
    let scopePolicy, scopePolicySHA256, headerSHA256, bodySHA256: String
    let scope, harnessPolicy, negativePolicy, variantPolicy: String
    let fullRun, freshRealms: Bool
    let profile: Test262Profile
    let caseDeadline: Test262Deadline
    let peakHeapBytes, reportBytes, reportLimitBytes: UInt64
    let diagnosticMemory: Test262DiagnosticMemory
    var pinnedModernIdentity: Bool {
        edition == 2025 && testSources == 42126 && resources == 242 && total == test262PrimaryVariants
        && corpusCommit == "6a73fa8f114611269ce4442e8f19a31239cb3827"
        && testTreeSHA256 == "ce3630bc2fb8d9fa50a11282760a8a444ef89532daa188777c15124401035b97"
        && harnessTreeSHA256 == "0df9cdc58ec82f1d4d5d4aff5b608fbc0c592146537e8713d8379fca7ac20e14"
        && specificationSHA256 == "6a28f9423133ed7b7c59a40baf620c2740f12f0bc9c251042f2a85b9cc5ed713"
        && scopePolicy == "es2025-frozen-edition16-v1"
        && scopePolicySHA256 == "ba5373cf9ab3ca26a5d560bfb25796a4dff957c76f7b10bd297e0936c68e31d2"
        && headerSHA256 == "0728a033b0e806e4b2fdbd3e509cc863e23e98784354c6d622796f62b1ddbd11"
        && (bodySHA256.isEmpty || bodySHA256 == test262BodySHA256)
        && scope == "es2025" && harnessPolicy == "modern-separate-scripts-v2"
        && negativePolicy == "modern-phase-and-intrinsic-identity-v2"
        && variantPolicy == "strict-sloppy-raw-module-v1"
        && freshRealms && profile.fuel == 10_000_000 && profile.activeMilliseconds == 2000
        && profile.heapBytes == 16 * 1024 * 1024
        && caseDeadline.activeMilliseconds == 6000 && caseDeadline.cooperative
    }
    var boundedDiagnostics: Bool {
        reportLimitBytes == 128 * 1024 * 1024 && reportBytes <= reportLimitBytes
        && diagnosticMemory.uiLimitBytes == 64 * 1024 * 1024
        && diagnosticMemory.retainedUIBytes <= diagnosticMemory.uiLimitBytes
        && diagnosticMemory.sourceBufferLimitBytes == 16 * 1024 * 1024
        && diagnosticMemory.sourceBufferBytes <= diagnosticMemory.sourceBufferLimitBytes
        && diagnosticMemory.peakSourceBufferBytes <= diagnosticMemory.sourceBufferLimitBytes
        && diagnosticMemory.uiReasonLimitBytes == 256 && !diagnosticMemory.accounting.isEmpty
    }
    var evidence: [String: Any] {
        guard let data = try? JSONEncoder().encode(self),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [:] }
        return object
    }
}

/// The platform locates roots and reports OS metadata; shared Rust owns asset
/// registration, package reading and diagnostic report directories.
func configureNativeResources(engine: UnsafeMutableRawPointer, diagnosticDirectory: URL? = nil) -> String? {
    guard let resources = Bundle.main.resourceURL else { return "Bundle resources are unavailable" }
    let directory = diagnosticDirectory
        ?? FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("Mantle/diagnostics", isDirectory: true)
        ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true).appendingPathComponent("mantle-diagnostics", isDirectory: true)
    #if os(iOS)
    let platform = "iOS"
    #else
    let platform = "macOS"
    #endif
    let environment = Test262Environment(timeZone: TimeZone.current.identifier,
        locale: Locale.current.identifier, platform: platform, secondsFromGMT: TimeZone.current.secondsFromGMT())
    guard let environmentData = try? JSONEncoder().encode(environment), environmentData.count <= 1024,
          let environmentJSON = String(data: environmentData, encoding: .utf8) else {
        return "Native environment metadata could not be encoded within its 1024-byte limit"
    }
    let result: NativeResourceResult? = decoded(mantle_native_resources(engine, resources.path, directory.path, environmentJSON))
    return result?.ok == true ? nil : (result?.error ?? "Native resource registration failed")
}
private struct NativeResourceResult: Decodable { let ok: Bool?; let error: String? }

/// Runs live source tests through the native fixture's ordinary button events.
/// Case failures are conformance results, not a failure of this harness. The
/// harness verifies execution/completion, accounting, native UI and GPU capture.
@MainActor func runTest262FixtureChecks(snapshot: () -> Test262Snapshot?, activate: (String) -> Bool,
                                      refresh: () -> Void, render: () -> Bool,
                                      text: (String) -> String,
                                      capture: (String) throws -> Void,
                                      check: (String, Bool, String) -> Void,
                                      shouldStop: () -> Bool) async -> Test262Snapshot? {
    guard let ready = snapshot() else {
        check("test262_native_session_ready", false, "Native snapshot unavailable")
        return nil
    }
    let admitted = ready.state == "ready" && !ready.running && ready.pinnedModernIdentity && ready.boundedDiagnostics
        && ready.completed == 0 && ready.pending == test262PrimaryVariants && !ready.fullRun
        && ready.counts.values.allSatisfy { $0 == 0 }
    check("test262_native_session_ready", admitted, "state=\(ready.state), edition=\(ready.edition), total=\(ready.total), sources=\(ready.testSources), identity=\(ready.pinnedModernIdentity), error=\(ready.error ?? "")")
    guard admitted else { return ready }
    let dispatched = activate("t262-run")
    check("test262_native_run_button", dispatched, "Run suite dispatched through the fixture button")
    guard dispatched else { return snapshot() }
    let deadline = ProcessInfo.processInfo.systemUptime + 7190
    var latest = snapshot() ?? ready
    var sawProgress = false
    var lastPrinted = 0
    while !shouldStop(), !Task.isCancelled, ProcessInfo.processInfo.systemUptime < deadline {
        if let state = snapshot() { latest = state }
        if latest.completed > 0 && latest.completed < latest.total && latest.running && !sawProgress {
            sawProgress = true
            refresh()
            try? await Task.sleep(nanoseconds: 150_000_000)
            let painted = render()
            do {
                try capture("test262-running.png")
                check("test262_running_gpu_capture", painted, "GPU readback while actual cases were completing")
            } catch { check("test262_running_gpu_capture", false, error.localizedDescription) }
        }
        if latest.completed >= lastPrinted + 250 {
            print("Mantle live Test262: \(latest.completed)/\(latest.total), state=\(latest.state)")
            lastPrinted = latest.completed
        }
        if !latest.running && ["complete", "blocked", "cancelled"].contains(latest.state) { break }
        try? await Task.sleep(nanoseconds: 200_000_000)
    }
    guard !shouldStop() else { return latest }
    check("test262_live_progress", sawProgress, "Observed intermediate completed cases from the live worker")
    let completed = latest.state == "complete" && !latest.running && latest.completed == test262PrimaryVariants && latest.pending == 0
        && latest.fullRun && latest.pinnedModernIdentity && latest.bodySHA256 == test262BodySHA256
        && latest.boundedDiagnostics && latest.diagnosticMemory.sourceBufferBytes == 0
    check("test262_full_primary_suite_completed", completed,
          "state=\(latest.state), completed=\(latest.completed), pending=\(latest.pending), error=\(latest.error ?? "")")
    check("test262_case_counts_conserved", latest.counts.values.reduce(0, +) == latest.completed
          && latest.completed + latest.pending == latest.total, "counts=\(latest.counts)")
    if latest.running {
        _ = activate("t262-stop")
        for _ in 0..<50 {
            try? await Task.sleep(nanoseconds: 20_000_000)
            if let state = snapshot() { latest = state }
            if !latest.running { break }
        }
    }
    refresh()
    try? await Task.sleep(nanoseconds: 150_000_000)
    let painted = render()
    do {
        try capture("test262-complete.png")
        check("test262_final_gpu_capture", painted, "Final live results captured through GPU readback")
    } catch { check("test262_final_gpu_capture", false, error.localizedDescription) }
    let originalFilter = text("t262-filter")
    let filter = activate("t262-filter")
    refresh()
    try? await Task.sleep(nanoseconds: 150_000_000)
    check("test262_filter_button", filter && render() && !originalFilter.isEmpty && text("t262-filter") != originalFilter,
          "Native non-pass filter dispatched, label changed and page repainted")
    do { try capture("test262-nonpasses.png") }
    catch { check("test262_filter_gpu_capture", false, error.localizedDescription) }
    _ = activate("t262-filter")
    refresh()
    try? await Task.sleep(nanoseconds: 150_000_000)
    let firstPage = text("t262-page")
    let next = activate("t262-next")
    refresh()
    try? await Task.sleep(nanoseconds: 150_000_000)
    let secondPage = text("t262-page")
    let previous = activate("t262-prev")
    refresh()
    try? await Task.sleep(nanoseconds: 150_000_000)
    check("test262_pagination_buttons", next && previous && !firstPage.isEmpty && firstPage != secondPage
          && text("t262-page") == firstPage, "Native next/previous actions changed and restored the page label")
    return latest
}

func decoded<T: Decodable>(_ pointer: UnsafeMutablePointer<CChar>?) -> T? {
    guard let pointer else { return nil }
    defer { mantle_string_free(pointer) }
    let data = Data(String(cString: pointer).utf8)
    let decoder = JSONDecoder()
    decoder.keyDecodingStrategy = .convertFromSnakeCase
    return try? decoder.decode(T.self, from: data)
}
let measureStyledText: @convention(c) (UnsafePointer<CChar>?, UnsafePointer<MantleTextStyle>?, Float, UnsafeMutablePointer<Float>?, UnsafeMutablePointer<Float>?) -> Void = { text, style, maxWidth, outWidth, outHeight in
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

/// Module HTTP responses require a recognized JavaScript MIME essence.
/// Parameters are allowed; no extension sniffing or HTML/plain-text fallback.
func isJavaScriptMIME(_ contentType: String?) -> Bool {
    guard let contentType else { return false }
    let essence = contentType.prefix { $0 != ";" }
        .trimmingCharacters(in: CharacterSet(charactersIn: " \t\r\n")).lowercased()
    return ["application/ecmascript", "application/javascript", "application/x-ecmascript",
            "application/x-javascript", "text/ecmascript", "text/javascript", "text/javascript1.0",
            "text/javascript1.1", "text/javascript1.2", "text/javascript1.3", "text/javascript1.4",
            "text/javascript1.5", "text/jscript", "text/livescript", "text/x-ecmascript",
            "text/x-javascript"].contains(essence)
}
func javaScriptMIMEChecks() -> [[String: Any]] {
    let accepted = ["text/javascript", "application/javascript; charset=utf-8", "  TEXT/JAVASCRIPT \t; charset=UTF-8",
                    "application/ecmascript", "text/javascript1.5", "text/x-javascript"]
    let rejected: [String?] = [nil, "", "text/plain", "text/html", "application/json", "application/octet-stream",
                               "application/javascriptx", "text /javascript", "text/javascript, text/plain",
                               "\u{00a0}text/javascript", "\u{000c}text/javascript"]
    return [
        ["name": "module_mime_accepts_javascript_essence_and_parameters", "passed": accepted.allSatisfy { isJavaScriptMIME($0) }],
        ["name": "module_mime_rejects_absent_ambiguous_and_nonjavascript_types", "passed": rejected.allSatisfy { !isJavaScriptMIME($0) }],
        ["name": "module_resource_is_realm_owned", "passed": Resource(url: "https://example.test/main.js", kind: "javascript-module", node: 1, request: nil).realmOwned]
    ]
}

/// URLSession's default TLS validation remains authoritative. Data is bounded
/// while streaming, and redirect destinations are checked before following them.
final class ResourceFetch: NSObject, URLSessionDataDelegate {
    private var session: URLSession!
    private var task: URLSessionDataTask?
    private var bytes = Data()
    private let limit: Int
    private let requireJavaScriptMIME: Bool
    private let allowed: (URL) -> Bool
    private let consume: (Int) -> Bool
    private var finished = false
    private var redirects = 0
    private let completion: (Result<FetchedResource, Error>) -> Void

    init(url: URL, limit: Int, requireJavaScriptMIME: Bool = false, allowed: @escaping (URL) -> Bool, consume: @escaping (Int) -> Bool, completion: @escaping (Result<FetchedResource, Error>) -> Void) {
        self.limit = limit
        self.requireJavaScriptMIME = requireJavaScriptMIME
        self.allowed = allowed
        self.consume = consume
        self.completion = completion
        super.init()
        let configuration = URLSessionConfiguration.ephemeral
        configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
        configuration.httpAdditionalHeaders = ["User-Agent": "Mantle/0.1"]
        configuration.timeoutIntervalForRequest = 20
        configuration.timeoutIntervalForResource = 30
        session = URLSession(configuration: configuration, delegate: self, delegateQueue: .main)
        task = session.dataTask(with: url)
        task?.resume()
    }
    func cancel() { task?.cancel(); finish(.failure(NSError(domain: "Mantle", code: 1, userInfo: [NSLocalizedDescriptionKey: "Navigation cancelled"]))) }
    private func finish(_ result: Result<FetchedResource, Error>) {
        guard !finished else { return }
        finished = true
        session.invalidateAndCancel()
        completion(result)
    }
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        guard !finished else { completionHandler(nil); return }
        redirects += 1
        guard redirects <= 5, let url = request.url, url.scheme?.lowercased() == "https", allowed(url) else {
            completionHandler(nil)
            finish(.failure(NSError(domain: "Mantle", code: 2, userInfo: [NSLocalizedDescriptionKey: "Blocked resource redirect"])))
            return
        }
        completionHandler(request)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse, completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard !finished else { completionHandler(.cancel); return }
        guard let url = response.url, allowed(url),
              let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode),
              response.expectedContentLength <= Int64(limit) else {
            completionHandler(.cancel)
            finish(.failure(NSError(domain: "Mantle", code: 3, userInfo: [NSLocalizedDescriptionKey: "Resource response rejected (status, origin, or byte limit)"])))
            return
        }
        if requireJavaScriptMIME && !isJavaScriptMIME(http.value(forHTTPHeaderField: "Content-Type")) {
            completionHandler(.cancel)
            finish(.failure(NSError(domain: "Mantle", code: 13, userInfo: [NSLocalizedDescriptionKey: "Module response requires a JavaScript MIME type"])))
            return
        }
        completionHandler(.allow)
    }
    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard !finished else { return }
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
        guard !finished else { return }
        if let error { finish(.failure(error)) }
        else if let url = task.response?.url { finish(.success((bytes, url, task.response?.textEncodingName))) }
        else { finish(.failure(NSError(domain: "Mantle", code: 5, userInfo: [NSLocalizedDescriptionKey: "Empty response"]))) }
    }
}

/// Fixed-size 10ms buckets count successful submissions in a rolling second.
/// The counter observes rendering; its refresh timer never requests a frame.
struct SubmissionFPSMeter {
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

// Data images use the same PNG admission path as fetched images. Decode only
// bounded, explicit base64 payloads; other formats complete asynchronously as errors.
func dataPNG(_ source: String) -> Data? {
    let prefix = "data:image/png;base64,"
    guard source.count <= maximumResourceBytes * 4 / 3 + 128,
          source.lowercased().hasPrefix(prefix),
          let data = Data(base64Encoded: String(source.dropFirst(prefix.count))),
          data.count <= maximumResourceBytes else { return nil }
    return data
}

func resourceDigest(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
}
