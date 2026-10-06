import Foundation
import CoreGraphics
import CoreText

// Shared trusted document ABI, resource streaming and scene types for Apple hosts.
let maximumDocumentBytes = 1_048_576
let maximumResourceBytes = 1_048_576
let maximumCodeBytes = 262_144
let maximumNavigationBytes = 8_388_608
let maximumImagePixels: UInt64 = 4_000_000

func sourceText(_ data: Data) -> String? {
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
struct Scene: Decodable {
    let title, url: String
    let width, height, contentHeight: Double
    let items: [PaintItem]
    let diagnostics: [String]
    let calcStatistics: [String: Int]?
}
struct Resource: Decodable { let url, kind: String; let node: UInt64 }
struct OpenResult: Decodable { let generation: UInt64?; let resources: [Resource]?; let error: String? }
struct FrameResult: Decodable {
    let scene: Scene?
    let runtimeState: String
    let nextWakeMs: Double?
    let diagnostics: [String]
}
struct SpatialResult: Decodable { let ok: Bool?; let pendingLayout: Bool?; let error: String?; let weights: [Double]?; let value: [String: Double]? }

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

/// URLSession's default TLS validation remains authoritative. Data is bounded
/// while streaming, and redirect destinations are checked before following them.
final class ResourceFetch: NSObject, URLSessionDataDelegate {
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
