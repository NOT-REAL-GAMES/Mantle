import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers
import QuartzCore
#if os(macOS)
import AppKit
#else
import UIKit
import Metal
#endif

struct GPUFailure: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

func gpuRect(_ rect: CGRect) -> MantleGpuRect {
    MantleGpuRect(x: Float(rect.minX), y: Float(rect.minY), width: Float(max(0, rect.width)), height: Float(max(0, rect.height)))
}
func gpuColor(_ color: [Double]) -> MantleGpuColor {
    MantleGpuColor(r: Float(color[0]), g: Float(color[1]), b: Float(color[2]), a: Float(color[3]))
}
func gpuCommand(rect: CGRect, clip: CGRect, color: [Double], border: [Double] = [0,0,0,0], borderWidth: CGFloat = 0, radius: CGFloat = 0, texture: UInt64 = 0, kind: UInt32 = 0) -> MantleGpuCommand {
    MantleGpuCommand(rect: gpuRect(rect), clip: gpuRect(clip), color: gpuColor(color), border_color: gpuColor(border), border_width: Float(borderWidth), radius: Float(radius), texture: texture, u0: 0, v0: 0, u1: 1, v1: 1, kind: kind)
}

/// Main-thread owner. The layer must outlive this object. Upload buffers are
/// copied by Rust; page code never receives this handle or texture identifiers.
final class GPURenderer {
    private let handle: UnsafeMutableRawPointer
    private var nextTexture: UInt64 = 1
    init(layer: CAMetalLayer?) throws {
        guard let value = mantle_renderer_create(layer.map { Unmanaged.passUnretained($0).toOpaque() }) else {
            let error = mantle_renderer_error(nil)
            let message = error.map { String(cString: $0) } ?? "Could not initialize the wgpu Metal renderer"
            if let error { mantle_renderer_string_free(error) }
            throw GPUFailure(message: message)
        }
        handle = value
    }
    deinit { mantle_renderer_destroy(handle) }
    private func string(_ pointer: UnsafeMutablePointer<CChar>?) -> String {
        guard let pointer else { return "Unknown renderer error" }
        defer { mantle_renderer_string_free(pointer) }
        return String(cString: pointer)
    }
    func allocateTextureID() -> UInt64 { defer { nextTexture += 1 }; return nextTexture }
    func upload(id: UInt64, width: Int, height: Int, kind: UInt32, bytes: [UInt8]) throws {
        let result = bytes.withUnsafeBufferPointer { mantle_renderer_upload(handle, id, UInt32(width), UInt32(height), kind, $0.baseAddress, $0.count) }
        if result != 0 { throw GPUFailure(message: string(mantle_renderer_error(handle))) }
    }
    /// Flattened closed contours, four local CSS coordinates per line segment.
    /// Kind 3 commands map their document rect to the local bounds in u0/v0/u1/v1.
    func outlineBytes(segments: [Float]) throws -> Int {
        let count = segments.withUnsafeBufferPointer {
            mantle_renderer_outline_bytes($0.baseAddress, $0.count)
        }
        guard count > 0 else { throw GPUFailure(message: "Invalid glyph outline geometry or segment limit") }
        return count
    }
    func uploadOutline(id: UInt64, segments: [Float]) throws {
        let result = segments.withUnsafeBufferPointer {
            mantle_renderer_upload_outline(handle, id, $0.baseAddress, $0.count)
        }
        if result != 0 { throw GPUFailure(message: string(mantle_renderer_error(handle))) }
    }
    func remove(id: UInt64) { mantle_renderer_remove(handle, id) }
    func render(_ commands: [MantleGpuCommand], viewport: CGRect, scale: CGFloat, skipUnchanged: Bool = false) throws -> Bool {
        let result = commands.withUnsafeBufferPointer {
            if skipUnchanged {
                return mantle_renderer_render_if_changed(handle, $0.baseAddress, $0.count, Float(viewport.width), Float(viewport.height), Float(scale), Float(viewport.minX), Float(viewport.minY))
            }
            return mantle_renderer_render(handle, $0.baseAddress, $0.count, Float(viewport.width), Float(viewport.height), Float(scale), Float(viewport.minX), Float(viewport.minY))
        }
        if result < 0 { throw GPUFailure(message: string(mantle_renderer_error(handle))) }
        return result == 0
    }
    var statistics: [String: Any] {
        let data = Data(string(mantle_renderer_stats(handle)).utf8)
        return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
    }
    private func withCapturedPixels<T>(_ body: (UnsafeMutablePointer<UInt8>, Int, Int, Int) throws -> T) throws -> T {
        var pointer: UnsafeMutablePointer<UInt8>?
        var width: UInt32 = 0, height: UInt32 = 0
        let count = mantle_renderer_capture(handle, &pointer, &width, &height)
        guard count > 0, let pointer else { throw GPUFailure(message: string(mantle_renderer_error(handle))) }
        defer { mantle_renderer_bytes_free(pointer, count) }
        guard width > 0, height > 0, UInt64(width) * UInt64(height) * 4 == UInt64(count) else {
            throw GPUFailure(message: "Invalid GPU readback dimensions")
        }
        return try body(pointer, Int(width), Int(height), count)
    }
    /// Copied premultiplied RGBA8 pixels from the sRGB GPU target.
    func capture() throws -> (width: Int, height: Int, bytes: [UInt8]) {
        try withCapturedPixels { pointer, width, height, count in
            (width, height, Array(UnsafeBufferPointer(start: pointer, count: count)))
        }
    }
    func capturePNG(to url: URL) throws {
        try withCapturedPixels { pointer, width, height, count in
            // Readback bytes contain premultiplied RGBA from the sRGB target.
            let data = Data(bytes: pointer, count: count)
            guard let provider = CGDataProvider(data: data as CFData),
                  let image = CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue), provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent),
                  let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
                throw GPUFailure(message: "Could not encode GPU readback")
            }
            CGImageDestinationAddImage(destination, image, nil)
            guard CGImageDestinationFinalize(destination) else { throw GPUFailure(message: "Could not save GPU readback PNG") }
        }
    }
}

/// This is always viewport-sized, even when its parent scroll document is huge.
#if os(macOS)
final class GPUView: NSView {
    var onInvalidate: (() -> Void)?
    override var isFlipped: Bool { true }
    override var isOpaque: Bool { true }
    override var wantsUpdateLayer: Bool { true }
    override func makeBackingLayer() -> CALayer { CAMetalLayer() }
    override func updateLayer() { onInvalidate?() }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func viewDidChangeBackingProperties() { super.viewDidChangeBackingProperties(); onInvalidate?() }
    override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); onInvalidate?() }
    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }
    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        metalLayer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        layerContentsRedrawPolicy = .onSetNeedsDisplay
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
}
#else
/// Optional diagnostics observe the actual CAMetalLayer acquisition reached by
/// wgpu. Forward exactly once and leave drawable/presentation policy unchanged.
private final class IOSMetalLayer: CAMetalLayer {
    var onDrawableAcquisition: ((Double, Bool) -> Void)?
    override func nextDrawable() -> (any CAMetalDrawable)? {
        guard let observe = onDrawableAcquisition else { return super.nextDrawable() }
        let started = CACurrentMediaTime()
        let drawable = super.nextDrawable()
        observe(CACurrentMediaTime() - started, drawable != nil)
        return drawable
    }
}

final class GPUView: UIView {
    var onInvalidate: (() -> Void)?
    override class var layerClass: AnyClass { IOSMetalLayer.self }
    var metalLayer: CAMetalLayer { layer as! CAMetalLayer }
    var onDrawableAcquisition: ((Double, Bool) -> Void)? {
        get { (layer as! IOSMetalLayer).onDrawableAcquisition }
        set { (layer as! IOSMetalLayer).onDrawableAcquisition = newValue }
    }
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? { nil }
    override func layoutSubviews() { super.layoutSubviews(); onInvalidate?() }
    override func didMoveToWindow() {
        super.didMoveToWindow()
        contentScaleFactor = window?.screen.scale ?? max(1, traitCollection.displayScale)
        metalLayer.contentsScale = contentScaleFactor
        onInvalidate?()
    }
    override init(frame: CGRect) {
        super.init(frame: frame)
        isOpaque = true
        isUserInteractionEnabled = false
        metalLayer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
}
#endif
