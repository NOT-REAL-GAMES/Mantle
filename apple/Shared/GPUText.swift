import Foundation
import CoreGraphics
import CoreText
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// CoreText performs shaping and fallback; page pixels are only submitted as GPU
/// quads. No language, Unicode range, or font is preloaded: visible shaped glyphs
/// populate the atlas on demand, including glyphs in fallback fonts.
final class GPUTextCache {
    enum CacheError: LocalizedError {
        case invalidScale
        case invalidGlyph
        case exhausted(String)
        case bitmap
        case invalidWeights

        var errorDescription: String? {
            switch self {
            case .invalidScale: return "Invalid glyph backing scale"
            case .invalidGlyph: return "Glyph dimensions exceed the bounded raster atlas"
            case .exhausted(let resource): return "GPU text resource limit exceeded: \(resource)"
            case .bitmap: return "Could not rasterize a CoreText glyph"
            case .invalidWeights: return "Spatial font weight must return one finite value between1 and1000 per shaped cluster"
            }
        }
    }

    private final class FontIdentity: Hashable {
        let font: CTFont
        private let variationKey: [Double]
        private let fontHash: CFHashCode
        init(_ font: CTFont) {
            self.font = font
            fontHash = CFHash(font)
            let values = (CTFontCopyVariation(font) as? [NSNumber: NSNumber]) ?? [:]
            variationKey = values.keys.sorted { $0.uint32Value < $1.uint32Value }.flatMap { [Double($0.uint32Value), values[$0]!.doubleValue] }
        }
        static func == (lhs: FontIdentity, rhs: FontIdentity) -> Bool { CFEqual(lhs.font, rhs.font) && lhs.variationKey == rhs.variationKey }
        func hash(into hasher: inout Hasher) { hasher.combine(fontHash); hasher.combine(variationKey) }
    }
    private struct GlyphKey: Hashable {
        let font: FontIdentity
        let glyph: CGGlyph
        let scale: CGFloat
        // Four subpixel phases per axis bound the cache while preserving glyph
        // positioning to within one quarter of a physical pixel.
        let phaseX, phaseY: Int
    }
    private struct Glyph {
        let page: UInt64
        let x, y, width, height: Int
        let bearingX, bearingY: Int
        let kind: UInt32
    }
    private struct PositionedGlyph {
        let font: FontIdentity
        let glyph: CGGlyph
        let baseline: CGPoint
        let cluster: Int
        var sample: CGPoint
        let advance: CGFloat
    }
    private struct OutlineKey: Hashable {
        let font: FontIdentity
        let glyph: CGGlyph
        let scale: CGFloat
        let weight: CGFloat?
    }
    private struct VariationKey: Hashable {
        let font: FontIdentity
        let weight: CGFloat
    }
    private struct OutlineGlyph {
        let id: UInt64
        let bounds: CGRect
        let chargedBytes: Int
        var lastUsed: UInt64
        // Keys link the bounded dictionary entries without owning other nodes,
        // so there are no reference cycles or append-only stale access records.
        var previous: OutlineKey?
        var next: OutlineKey?
    }
    private struct ShapeKey: Hashable {
        let text: String
        let font: FontIdentity
        let style: PageTextStyle
        let width, height: CGFloat
    }
    private struct Shape {
        let glyphs: [PositionedGlyph]
        let chargedBytes: Int
        var lastUsed: UInt64
    }
    private final class AtlasPage {
        let id: UInt64
        let extent: Int
        let kind: UInt32
        let channels: Int
        var pixels: [UInt8]
        var x = 0
        var y = 0
        var rowHeight = 0
        var lastUsed: UInt64 = 0
        var dirty = false
        var allocationBytes: Int { extent * extent * channels }

        init(id: UInt64, extent: Int, kind: UInt32) {
            self.id = id
            self.extent = extent
            self.kind = kind
            channels = kind == 1 ? 1 : 4
            pixels = [UInt8](repeating: 0, count: extent * extent * channels)
        }
        func reserve(width: Int, height: Int) -> (Int, Int)? {
            guard width <= extent, height <= extent else { return nil }
            var nextX = x
            var nextY = y
            var nextRowHeight = rowHeight
            if nextX + width > extent {
                nextX = 0
                nextY += nextRowHeight
                nextRowHeight = 0
            }
            guard nextY + height <= extent else { return nil }
            x = nextX + width
            y = nextY
            rowHeight = max(nextRowHeight, height)
            return (nextX, nextY)
        }
    }

    private let renderer: GPURenderer
    private let maximumTextureBytes: Int
    private let maximumShapeBytes: Int
    private let defaultPageExtent: Int
    private var pages: [AtlasPage] = []
    private var glyphs: [GlyphKey: Glyph] = [:]
    private var shapes: [ShapeKey: Shape] = [:]
    private var shapeBytes = 0
    private var textureBytes = 0
    private var frame: UInt64 = 0
    private var backingScale: CGFloat?
    private var cacheHits: UInt64 = 0
    private var cacheMisses: UInt64 = 0
    private var pageEvictions: UInt64 = 0
    private var shapeEvictions: UInt64 = 0
    private var uploads: UInt64 = 0
    private let maximumOutlineBytes: Int
    private var outlines: [OutlineKey: OutlineGlyph] = [:]
    private var newestOutline: OutlineKey?
    private var oldestOutline: OutlineKey?
    private var outlineBytes = 0
    private var outlineUploads: UInt64 = 0
    private var outlineCacheHits: UInt64 = 0
    private var outlineCacheMisses: UInt64 = 0
    private var outlineEvictions: UInt64 = 0
    private var variedFonts: [VariationKey: CTFont] = [:]
    private var weightAxes: [FontIdentity: [PageFontAxis]] = [:]
    private var fontVariationMs = 0.0
    private var outlineFlattenMs = 0.0
    private var outlineUploadMs = 0.0
    private var spatialEvaluationMs = 0.0
    private var spatialPreparationMs = 0.0
    private var outlinePreflightMs = 0.0
    private var outlineEvictionMs = 0.0
    private var sampledClusters = 0
    private var nonvariableGlyphs = 0
    private var nonvariableFonts = Set<String>()

    /// Smaller limits/page extents are useful for exercising eviction in native
    /// readback tests. Production pages start at 1024 for coverage and 256 for
    /// color glyphs, within the fixed 16 MiB / 4 MiB defaults.
    init(renderer: GPURenderer, maximumTextureBytes: Int = 16 * 1_048_576,
         maximumShapeBytes: Int = 4 * 1_048_576, pageExtent: Int = 1024,
         maximumOutlineBytes: Int = 4 * 1_048_576) {
        self.renderer = renderer
        self.maximumTextureBytes = max(1, maximumTextureBytes)
        self.maximumShapeBytes = max(1, maximumShapeBytes)
        self.maximumOutlineBytes = max(1, min(4 * 1_048_576, maximumOutlineBytes))
        defaultPageExtent = max(16, min(2048, pageExtent))
    }

    var statistics: [String: Any] {
        ["glyphAtlasBytes": textureBytes, "glyphAtlasCPUBytes": textureBytes,
         "glyphAtlasPages": pages.count, "glyphEntries": glyphs.count,
         "shapingChargedBytes": shapeBytes, "shapingEntries": shapes.count,
         "glyphCacheHits": cacheHits, "glyphCacheMisses": cacheMisses,
         "glyphPageEvictions": pageEvictions, "shapingEvictions": shapeEvictions,
         "glyphPageUploads": uploads,
         "outlineBytes": outlineBytes, "outlineEntries": outlines.count,
         "outlineLRUMetadataBytes": outlines.count * 2 * MemoryLayout<OutlineKey?>.stride,
         "outlineLRUMetadataLimitBytes": 4096 * 2 * MemoryLayout<OutlineKey?>.stride,
         "outlineUploads": outlineUploads, "outlineCacheHits": outlineCacheHits,
         "outlineCacheMisses": outlineCacheMisses, "outlineEvictions": outlineEvictions,
         "fontVariationMs": fontVariationMs,"outlineFlattenMs": outlineFlattenMs,"outlineUploadMs": outlineUploadMs,
         "spatialEvaluationMs": spatialEvaluationMs,"spatialPreparationMs": spatialPreparationMs,
         "outlinePreflightMs": outlinePreflightMs,"outlineEvictionMs": outlineEvictionMs,
         "fontCaches": PageTextStyle.fontCacheStatistics,
         "spatialClusters": sampledClusters,
         "spatialUnvaryingGlyphs": nonvariableGlyphs, "spatialUnvaryingFonts": nonvariableFonts.sorted()]
    }

    #if os(macOS)
    /// Native self-test hook: exercises real GPU uploads with deliberately tiny
    /// limits. These temporary textures are removed before returning.
    static func runCacheChecks(renderer: GPURenderer) -> [[String: Any]] {
        let cache = GPUTextCache(renderer: renderer, maximumTextureBytes: 4096,
                                 maximumShapeBytes: 750, pageExtent: 64)
        defer { cache.reset() }
        let rect = CGRect(x: 0, y: 0, width: 200, height: 60)
        var results: [[String: Any]] = []
        var commands: [MantleGpuCommand] = []
        func append(_ text: String, size: CGFloat = 40, scale: CGFloat = 1) throws {
            try cache.append(text: text, font: NSFont.systemFont(ofSize: size), rect: rect,
                             clip: rect, color: [0, 0, 0, 1], scale: scale, commands: &commands)
        }
        do {
            for text in ["W", "M"] {
                commands.removeAll(keepingCapacity: true)
                cache.beginFrame(scale: 1)
                try append(text)
                try cache.endFrame()
            }
            let stats = cache.statistics
            results.append(["name": "glyph cache bounded cross-frame eviction",
                "passed": (stats["glyphPageEvictions"] as? UInt64 == 1)
                    && (stats["shapingEvictions"] as? UInt64 == 1)
                    && (stats["glyphAtlasBytes"] as? Int ?? Int.max) <= 4096
                    && (stats["shapingChargedBytes"] as? Int ?? Int.max) <= 750,
                "statistics": stats])

            cache.beginFrame(scale: 2)
            let emptyAfterScale = (cache.statistics["glyphAtlasBytes"] as? Int == 0)
                && (cache.statistics["shapingChargedBytes"] as? Int == 0)
            commands.removeAll(keepingCapacity: true)
            try append("W", size: 12, scale: 2)
            try cache.endFrame()
            results.append(["name": "glyph cache scale reset and upload", "passed": emptyAfterScale
                && !commands.isEmpty && (cache.statistics["glyphAtlasBytes"] as? Int == 4096)])

            cache.reset()
            commands.removeAll(keepingCapacity: true)
            cache.beginFrame(scale: 1)
            try append("W")
            var rejected = false
            do { try append("M") }
            catch CacheError.exhausted { rejected = true }
            results.append(["name": "glyph cache pins current-frame textures", "passed": rejected
                && (cache.statistics["glyphPageEvictions"] as? UInt64 == 1)])
            cache.reset()
            results.append(["name": "glyph cache releases navigation resources", "passed":
                (cache.statistics["glyphAtlasBytes"] as? Int == 0)
                    && (cache.statistics["shapingChargedBytes"] as? Int == 0)
                    && (cache.statistics["glyphEntries"] as? Int == 0)])
        } catch {
            results.append(["name": "glyph cache self-test", "passed": false,
                            "error": error.localizedDescription])
        }
        results.append(contentsOf: runTypographyGPUChecks(renderer: renderer))
        results.append(contentsOf: runVariableGPUChecks(renderer: renderer))
        results.append(contentsOf: runGradientStressChecks(renderer: renderer))
        return results
    }

    /// Exercises the real atlas upload, GPU draw, and readback path. The
    /// temporary PNG is deleted; reports retain the measured ink bounds.
    private static func runTypographyGPUChecks(renderer: GPURenderer) -> [[String: Any]] {
        let cache = GPUTextCache(renderer: renderer)
        let capture = FileManager.default.temporaryDirectory.appendingPathComponent("mantle-typography-\(UUID().uuidString).png")
        defer { cache.reset(); try? FileManager.default.removeItem(at: capture) }
        var checks: [[String: Any]] = []
        let viewport = CGRect(x: 0, y: 0, width: 240, height: 100)
        let text = "Align"
        func draw(style: PageTextStyle, scale: CGFloat, height: CGFloat = 40) throws -> (bounds: CGRect, pixels: Data) {
            cache.beginFrame(scale: scale)
            var commands = [gpuCommand(rect: viewport, clip: viewport, color: [1, 1, 1, 1])]
            try cache.append(text: text, font: style.font, rect: CGRect(x: 20, y: 30, width: 200, height: height),
                             clip: viewport, color: [0, 0, 0, 1], scale: scale, style: style, commands: &commands)
            try cache.endFrame()
            _ = try renderer.render(commands, viewport: viewport, scale: scale)
            try renderer.capturePNG(to: capture)
            guard let bitmap = NSBitmapImageRep(data: try Data(contentsOf: capture)), let data = bitmap.bitmapData else {
                throw CacheError.bitmap
            }
            var minX = bitmap.pixelsWide, minY = bitmap.pixelsHigh, maxX = -1, maxY = -1
            for y in 0..<bitmap.pixelsHigh {
                for x in 0..<bitmap.pixelsWide {
                    guard let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB), color.redComponent < 0.8 else { continue }
                    minX = min(minX, x); minY = min(minY, y); maxX = max(maxX, x); maxY = max(maxY, y)
                }
            }
            let bounds = maxX >= minX ? CGRect(x: CGFloat(minX) / scale, y: CGFloat(minY) / scale,
                width: CGFloat(maxX - minX + 1) / scale, height: CGFloat(maxY - minY + 1) / scale) : .null
            return (bounds, Data(bytes: data, count: bitmap.bytesPerRow * bitmap.pixelsHigh))
        }
        do {
            for scale: CGFloat in [1, 2] {
                cache.reset()
                let leftStyle = PageTextStyle(size: 20, bold: false, align: "left")
                let centerStyle = PageTextStyle(size: 20, bold: false, align: "center")
                let rightStyle = PageTextStyle(size: 20, bold: false, align: "right")
                let left = try draw(style: leftStyle, scale: scale)
                let center = try draw(style: centerStyle, scale: scale)
                let right = try draw(style: rightStyle, scale: scale)
                let repeatLeft = try draw(style: leftStyle, scale: scale)
                let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: leftStyle.attributes))
                let expected = CTLineGetPenOffsetForFlush(line, 1, 200)
                checks.append(["name": "css_gpu_alignment_\(Int(scale))x", "passed": !left.bounds.isNull && !center.bounds.isNull && !right.bounds.isNull
                    && abs(center.bounds.minX - left.bounds.minX - expected / 2) <= 1 / scale
                    && abs(right.bounds.minX - left.bounds.minX - expected) <= 1 / scale,
                    "leftInkX": left.bounds.isNull ? -1 : left.bounds.minX,
                    "centerInkX": center.bounds.isNull ? -1 : center.bounds.minX,
                    "rightInkX": right.bounds.isNull ? -1 : right.bounds.minX])
                checks.append(["name": "css_gpu_style_cache_identity_\(Int(scale))x", "passed": left.pixels == repeatLeft.pixels
                    && (cache.statistics["shapingEntries"] as? Int == 3)])
                let tall = try draw(style: PageTextStyle(size: 20, bold: false, align: "left", lineHeight: 50), scale: scale, height: 50)
                let zero = try draw(style: PageTextStyle(size: 20, bold: false, align: "left", lineHeight: 0), scale: scale, height: 0)
                checks.append(["name": "css_gpu_line_height_ink_\(Int(scale))x", "passed": !zero.bounds.isNull && zero.bounds.height > 0
                    && abs(tall.bounds.minY - zero.bounds.minY - 25) <= 1 / scale
                    && (cache.statistics["shapingEntries"] as? Int == 5),
                    "zeroHeightInkY": zero.bounds.isNull ? -1 : zero.bounds.minY,
                    "tallLineInkY": tall.bounds.isNull ? -1 : tall.bounds.minY])
                let rtl = try draw(style: PageTextStyle(size: 20, bold: false, align: "start", direction: "rtl"), scale: scale)
                let ltr = try draw(style: PageTextStyle(size: 20, bold: false, align: "start", direction: "ltr"), scale: scale)
                checks.append(["name": "css_gpu_direction_cache_\(Int(scale))x", "passed": !ltr.bounds.isNull && !rtl.bounds.isNull
                    && abs(rtl.bounds.minX - ltr.bounds.minX - expected) <= 1 / scale
                    && (cache.statistics["shapingEntries"] as? Int == 7)])
                let mono = try draw(style: PageTextStyle(size: 20, bold: false, families: ["monospace"], align: "left"), scale: scale)
                checks.append(["name": "css_gpu_font_family_cache_\(Int(scale))x", "passed": !mono.bounds.isNull
                    && mono.pixels != left.pixels && (cache.statistics["shapingEntries"] as? Int == 8)])
            }
        } catch {
            checks.append(["name": "css_gpu_typography_readback", "passed": false, "error": error.localizedDescription])
        }
        return checks
    }

    #else
    static func runCacheChecks(renderer: GPURenderer) -> [[String: Any]] {
        let cache = GPUTextCache(renderer: renderer)
        defer { cache.reset() }
        let viewport = CGRect(x: 0, y: 0, width: 320, height: 200)
        let style = PageTextStyle(size: 20, bold: false)
        do {
            cache.beginFrame(scale: 2)
            var commands = [gpuCommand(rect: viewport, clip: viewport, color: [1,1,1,1])]
            try cache.append(text: "Latin office q\u{0307}\u{0323}\nمرحبا بالعالم\n東京 🙂", font: style.font, rect: viewport.insetBy(dx: 12, dy: 12),
                clip: viewport, color: [0,0,0,1], scale: 2, style: style, commands: &commands)
            try cache.endFrame()
            _ = try renderer.render(commands, viewport: viewport, scale: 2)
            let capture = try renderer.capture()
            return [["name": "ios_gpu_multilingual_glyph_readback", "passed": capture.width == 640 && capture.height == 400
                && capture.bytes.count == 640 * 400 * 4 && capture.bytes.enumerated().contains { $0.offset % 4 != 3 && $0.element < 240 }
                && commands.count > 1 && cache.textureBytes <= 16 * 1_048_576 && cache.shapeBytes <= 4 * 1_048_576,
                "statistics": cache.statistics]]
        } catch { return [["name": "ios_gpu_multilingual_glyph_readback", "passed": false, "error": error.localizedDescription]] }
    }
    #endif

    /// Variable outlines use the same GPU readback path as ordinary page text.
    /// Their positions come from one reference shape and never feed layout.
    #if os(macOS)
    private func outlineLRUIsConsistent() -> Bool {
        guard outlines.count <= 4096 else { return false }
        var visited = Set<OutlineKey>()
        var current = newestOutline
        var previous: OutlineKey?
        var unpinnedSeen = false
        while let key = current {
            guard visited.insert(key).inserted, let entry = outlines[key], entry.previous == previous else { return false }
            if entry.lastUsed != frame { unpinnedSeen = true }
            else if unpinnedSeen { return false }
            previous = key
            current = entry.next
        }
        return visited.count == outlines.count && previous == oldestOutline
            && outlineBytes == outlines.values.reduce(0) { $0 + $1.chargedBytes }
    }

    private static func runVariableGPUChecks(renderer: GPURenderer) -> [[String: Any]] {
        let cache = GPUTextCache(renderer: renderer)
        let capture = FileManager.default.temporaryDirectory.appendingPathComponent("mantle-variable-\(UUID().uuidString).png")
        defer { cache.reset(); try? FileManager.default.removeItem(at: capture) }
        var checks: [[String: Any]] = []
        let viewport = CGRect(x: 0, y: 0, width: 240, height: 90)
        let style = PageTextStyle(size: 36, bold: false, families: ["system-ui"], weight: 400, spatialWeight: true)
        func draw(weight: CGFloat, scale: CGFloat, text: String = "HHH") throws -> (ink: Int, points: [CGPoint], commands: [MantleGpuCommand]) {
            cache.beginFrame(scale: scale)
            var commands = [gpuCommand(rect: viewport, clip: viewport, color: [1,1,1,1])]
            var points: [CGPoint] = []
            try cache.append(text: text, font: style.font, rect: CGRect(x: 16, y: 18, width: 210, height: 55),
                clip: viewport, color: [0,0,0,1], scale: scale, style: style, weightProvider: { samples in
                    points = samples
                    return samples.map { _ in weight }
                }, commands: &commands)
            try cache.endFrame()
            _ = try renderer.render(commands, viewport: viewport, scale: scale)
            try renderer.capturePNG(to: capture)
            guard let bitmap = NSBitmapImageRep(data: try Data(contentsOf: capture)) else { throw CacheError.bitmap }
            var ink = 0
            for y in 0..<bitmap.pixelsHigh {
                for x in 0..<bitmap.pixelsWide {
                    if let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB), color.redComponent < 0.7 { ink += 1 }
                }
            }
            return (ink,points,commands)
        }
        do {
            for scale: CGFloat in [1,2] {
                let light = try draw(weight: 150, scale: scale)
                let heavy = try draw(weight: 850, scale: scale)
                checks.append(["name": "variable_outline_gpu_weight_\(Int(scale))x", "passed": light.ink > 0 && heavy.ink > light.ink
                    && light.points == heavy.points && heavy.commands.dropFirst().allSatisfy { $0.kind == 3 }
                    && (cache.statistics["glyphAtlasBytes"] as? Int == 0), "lightInkPixels": light.ink, "heavyInkPixels": heavy.ink])
                checks.append(["name": "variable_outline_frame_resources_\(Int(scale))x", "passed":
                    (cache.statistics["outlineEntries"] as? Int ?? Int.max) <= 2 && (cache.statistics["outlineBytes"] as? Int ?? Int.max) <= 4 * 1_048_576])
            }
            cache.beginFrame(scale: 1)
            var commands: [MantleGpuCommand] = []
            var samples: [CGPoint] = []
            var weights: [CGFloat] = []
            try cache.append(text: "MMMM", font: style.font, rect: CGRect(x: 10, y: 10, width: 220, height: 60), clip: viewport,
                color: [0,0,0,1], scale: 1, style: style, weightProvider: { points in
                    samples = points; weights = points.enumerated().map { 100 + CGFloat($0.offset) * 250 }; return weights
                }, commands: &commands)
            try cache.endFrame(); _ = try renderer.render(commands, viewport: viewport, scale: 1)
            checks.append(["name": "variable_outline_spatial_progression", "passed": samples.count == 4 && weights == [100,350,600,850]
                && zip(samples,samples.dropFirst()).allSatisfy { $0.x < $1.x }
                && commands.allSatisfy { $0.kind == 3 } && Set(commands.map(\.texture)).count == 4])
            let multilingual = "office q\u{0307}\u{0323} العربية 🙂"
            let reference = CTLineCreateWithAttributedString(NSAttributedString(string: multilingual, attributes: style.attributes))
            let positioned = cache.positionedGlyphs(line: reference, baseline: CGPoint(x: 4,y: 45), sourceText: multilingual)
            let markRange = (multilingual as NSString).range(of: "q\u{0307}\u{0323}")
            let marks = positioned.filter { $0.cluster == markRange.location }
            checks.append(["name": "variable_outline_reference_cluster_geometry", "passed": !marks.isEmpty && marks.allSatisfy { $0.sample == marks[0].sample }
                && positioned.count == CTLineGetGlyphCount(reference) && positioned.allSatisfy { $0.baseline.x.isFinite && $0.baseline.y.isFinite }])
            cache.beginFrame(scale: 1); commands.removeAll()
            try cache.append(line: reference, baseline: CGPoint(x: 4,y: 45), clip: CGRect(x: 0,y: 0,width: 600,height: 90), color: [0,0,0,1],
                scale: 1, sourceText: multilingual, weightProvider: { $0.map { _ in 650 } }, commands: &commands)
            try cache.endFrame()
            _ = try renderer.render(commands, viewport: CGRect(x: 0,y: 0,width: 600,height: 90), scale: 1)
            checks.append(["name": "variable_outline_multilingual_color_emoji", "passed": commands.contains { $0.kind == 3 }
                && commands.contains { $0.kind == 2 } && (cache.statistics["spatialClusters"] as? Int ?? 0) > 0])
            cache.beginFrame(scale: 1); commands.removeAll()
            let fixed = PageTextStyle(size: 24, bold: false, families: ["Times New Roman"], spatialWeight: true)
            try cache.append(text: "Fixed", font: fixed.font, rect: viewport, clip: viewport, color: [0,0,0,1], scale: 1, style: fixed,
                weightProvider: { $0.map { _ in 900 } }, commands: &commands)
            checks.append(["name": "variable_outline_nonvariable_reference_fallback", "passed": commands.allSatisfy { $0.kind == 3 }
                && (cache.statistics["spatialUnvaryingGlyphs"] as? Int ?? 0) > 0])
            let bounded = GPUTextCache(renderer: renderer, maximumOutlineBytes: 16)
            defer { bounded.reset() }
            bounded.beginFrame(scale: 1)
            var rejected = false
            do { try bounded.append(text: "H", font: style.font, rect: viewport, clip: viewport, color: [0,0,0,1], scale: 1, style: style,
                    weightProvider: { $0.map { _ in 600 } }, commands: &commands) }
            catch CacheError.exhausted { rejected = true }
            checks.append(["name": "variable_outline_memory_budget", "passed": rejected && (bounded.statistics["outlineBytes"] as? Int == 0)])
            let existingGPUBytes = renderer.statistics["outline_buffer_bytes"] as? Int ?? 0
            let lru = GPUTextCache(renderer: renderer, maximumOutlineBytes: 4096)
            defer { lru.reset() }
            var firstOutlineBytes = 0, lruBounded = true
            for index in 0..<48 {
                lru.beginFrame(scale: 1); commands.removeAll()
                try lru.append(text: "H", font: style.font, rect: viewport, clip: viewport, color: [0,0,0,1], scale: 1, style: style,
                    weightProvider: { $0.map { _ in 100 + CGFloat(index) * 16 } }, commands: &commands)
                try lru.endFrame(); _ = try renderer.render(commands, viewport: viewport, scale: 1)
                let bytes = lru.statistics["outlineBytes"] as? Int ?? Int.max
                if index == 0 { firstOutlineBytes = bytes }
                lruBounded = lruBounded && bytes <= 4096 && lru.statistics["glyphEntries"] as? Int == 0
                    && (renderer.statistics["outline_buffer_bytes"] as? Int ?? -1) - existingGPUBytes == bytes
                    && lru.outlineLRUIsConsistent()
            }
            checks.append(["name": "variable_outline_lru_evicts_old_frames", "passed": lruBounded
                && (lru.statistics["outlineEvictions"] as? UInt64 ?? 0) > 0, "statistics": lru.statistics])
            let pinned = GPUTextCache(renderer: renderer, maximumOutlineBytes: max(1, firstOutlineBytes))
            defer { pinned.reset() }
            pinned.beginFrame(scale: 1); commands.removeAll()
            var pinnedRejected = false
            do {
                try pinned.append(text: "HH", font: style.font, rect: viewport, clip: viewport, color: [0,0,0,1], scale: 1, style: style,
                    weightProvider: { $0.enumerated().map { 100 + CGFloat($0.offset) * 500 } }, commands: &commands)
            } catch CacheError.exhausted { pinnedRejected = true }
            checks.append(["name": "variable_outline_lru_pins_current_frame", "passed": pinnedRejected
                && (pinned.statistics["outlineEvictions"] as? UInt64 == 0)
                && (pinned.statistics["outlineEntries"] as? Int == 1) && pinned.outlineLRUIsConsistent()])

            // Derive the two-entry budget from actual glyph uploads rather than
            // assuming any installed font's outline segment count.
            let probe = GPUTextCache(renderer: renderer)
            defer { probe.reset() }
            func appendH(_ owner: GPUTextCache, weight: CGFloat) throws {
                try owner.append(text: "H", font: style.font, rect: viewport, clip: viewport, color: [0,0,0,1], scale: 1,
                    style: style, weightProvider: { $0.map { _ in weight } }, commands: &commands)
            }
            for weight: CGFloat in [100,400,700] {
                probe.beginFrame(scale: 1); commands.removeAll()
                try appendH(probe, weight: weight)
                try probe.endFrame(); _ = try renderer.render(commands, viewport: viewport, scale: 1)
            }
            let twoEntryBudget = probe.outlines.values.map(\.chargedBytes).sorted().suffix(2).reduce(0,+)
            probe.reset()
            let touched = GPUTextCache(renderer: renderer, maximumOutlineBytes: twoEntryBudget)
            defer { touched.reset() }
            touched.beginFrame(scale: 1); commands.removeAll()
            try appendH(touched, weight: 100)
            try appendH(touched, weight: 400)
            try touched.endFrame(); _ = try renderer.render(commands, viewport: viewport, scale: 1)
            let firstID = touched.outlines.first { $0.key.weight == 100 }?.value.id
            let oldSecondID = touched.outlines.first { $0.key.weight == 400 }?.value.id
            touched.beginFrame(scale: 1); commands.removeAll()
            try appendH(touched, weight: 100)
            let touchMovesTail = touched.oldestOutline?.weight == 400 && touched.newestOutline?.weight == 100
            // Repeated hits must update the same two records; there is no queue
            // that grows with the access count or needs an occasional compaction.
            for _ in 0..<1024 {
                commands.removeAll(keepingCapacity: true)
                try appendH(touched, weight: 100)
            }
            try appendH(touched, weight: 700)
            try touched.endFrame(); _ = try renderer.render(commands, viewport: viewport, scale: 1)
            checks.append(["name": "variable_outline_lru_touch_changes_eviction", "passed": touchMovesTail
                && firstID != nil && oldSecondID != nil
                && touched.outlines.first(where: { $0.key.weight == 100 })?.value.id == firstID
                && touched.outlines.allSatisfy { $0.key.weight != 400 }
                && touched.outlines.count == 2 && touched.outlineEvictions == 1 && touched.outlineLRUIsConsistent()])
            checks.append(["name": "variable_outline_lru_metadata_stays_bounded", "passed": touched.outlineLRUIsConsistent()
                && touched.outlines.count == 2 && (touched.statistics["outlineLRUMetadataBytes"] as? Int) == 4 * MemoryLayout<OutlineKey?>.stride])
            touched.reset()
            checks.append(["name": "variable_outline_lru_reset_releases_links", "passed": touched.outlineLRUIsConsistent()
                && touched.outlines.isEmpty && touched.oldestOutline == nil && touched.newestOutline == nil && touched.outlineBytes == 0
                && (touched.statistics["outlineLRUMetadataBytes"] as? Int) == 0])
            let curve = CGMutablePath(); curve.move(to: .zero); curve.addCurve(to: CGPoint(x: 60,y: 0), control1: CGPoint(x: 0,y: 80), control2: CGPoint(x: 60,y: 80)); curve.closeSubpath()
            let coarse = try flatten(path: curve,tolerance: 0.25), fine = try flatten(path: curve,tolerance: 0.125)
            var segmentRejected = false
            do { _ = try flatten(path: curve,tolerance: 0.125,maximumSegments: 1) }
            catch CacheError.exhausted { segmentRejected = true }
            checks.append(["name": "variable_outline_curve_tolerance_and_limit", "passed": fine.count >= coarse.count && fine.count <= 2048 * 4 && segmentRejected])
        } catch { checks.append(["name": "variable_outline_gpu_checks", "passed": false, "error": error.localizedDescription]) }
        return checks
    }

    /// GPU-only stress replay of eleven seeded stops at the shared 240 Hz clock.
    /// Simulated timestamps keep this reproducible without sleeping. The browser
    /// fixture independently verifies the real CSS/Rustscript clock integration.
    static func runGradientStressChecks(renderer: GPURenderer) -> [[String: Any]] {
        let cache = GPUTextCache(renderer: renderer)
        let capture = FileManager.default.temporaryDirectory.appendingPathComponent("mantle-gradient-\(UUID().uuidString).png")
        defer { cache.reset(); try? FileManager.default.removeItem(at: capture) }
        let style = PageTextStyle(size: 36,bold: false,families: ["system-ui"],weight: 400,spatialWeight: true)
        PageTextStyle.preloadDefaultAxes()
        let font = style.font
        let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
        let viewport = CGRect(x: 0,y: 0,width: 720,height: 90)
        let rect = CGRect(x: 12,y: 14,width: 696,height: 60)
        let input = GPUTextInput(frame: viewport)
        input.style = style; input.updateValue(text); input.setSelection(NSRange(location: 13,length: 0))
        let caret = input.caretRect
        defer { input.shutdown() }
        func random(seed: UInt32,tick: UInt32,stop: UInt32) -> CGFloat {
            var bits = seed ^ (tick &* 0x9e3779b9) ^ (stop &* 0x85ebca6b)
            bits ^= bits >> 16; bits = bits &* 0x7feb352d
            bits ^= bits >> 15; bits = bits &* 0x846ca68b; bits ^= bits >> 16
            return CGFloat(Double(bits) / 4_294_967_296)
        }
        func percentile(_ values: [Double],_ fraction: Double) -> Double {
            let sorted = values.sorted()
            return sorted[min(sorted.count - 1,Int((Double(sorted.count - 1) * fraction).rounded(.up)))]
        }
        var checks: [[String: Any]] = []
        let warmupFrames = 120, measuredFrames = 240
        let count = warmupFrames + measuredFrames
        let stageNames = ["fontVariationMs", "outlineFlattenMs", "outlineUploadMs", "spatialEvaluationMs",
                          "spatialPreparationMs", "outlinePreflightMs", "outlineEvictionMs"]
        for scale in [CGFloat(1), CGFloat(2), CGFloat(3)] {
            cache.reset()
            let evictionsBeforeWarmup = cache.outlineEvictions
            var timings: [Double] = [], captures: [Int: Data] = [:], captureTimes: [Double] = []
            var warmedTimings: [Double] = [], stageTotals = [Double](repeating: 0, count: stageNames.count)
            var measuredCacheBefore: [String: Any] = [:]
            var referencePoints: [CGPoint] = [], stable = true, bounded = true, allVectors = true, axesPreloaded = true
            var maxOutlineBytes = 0, maxShapes = 0, maxEntries = 0, totalDrawCommands = 0
            var ticks = Set<UInt32>()
            var temporalBoundaries = true
            let totalStart = ProcessInfo.processInfo.systemUptime
            do {
                for index in 0..<count {
                    if index == warmupFrames { measuredCacheBefore = cache.statistics }
                    let interval = spatialAnimationTickInterval
                    let seconds = index < 4 ? [0, interval * 0.999, interval, interval * 1.001][index] : (Double(index - 2) + 0.01) * interval
                    let tick = UInt32(floor(seconds * spatialAnimationUpdatesPerSecond)); ticks.insert(tick)
                    temporalBoundaries = temporalBoundaries && tick == UInt32(index < 4 ? index / 2 : index - 2)
                    let stops = (0...10).map { 100 + 800 * random(seed: 7,tick: tick,stop: UInt32($0)) }
                    let started = ProcessInfo.processInfo.systemUptime
                    let enumerations = PageTextStyle.fontCacheStatistics["variationAxisEnumerations"]
                    cache.beginFrame(scale: scale)
                    var commands = [gpuCommand(rect: viewport,clip: viewport,color: [1,1,1,1])]
                    var points: [CGPoint] = []
                    try cache.append(text: text,font: font,rect: rect,clip: viewport,color: [0,0,0,1],scale: scale,style: style,
                        weightProvider: { samples in
                            points = samples
                            return samples.map { point in
                                let progress = min(1,max(0,(point.x-rect.minX)/rect.width)) * 10
                                let lower = min(9,Int(floor(progress)))
                                let fraction = progress-CGFloat(lower)
                                return stops[lower] * (1-fraction) + stops[lower+1] * fraction
                            }
                        },commands: &commands)
                    try cache.endFrame()
                    axesPreloaded = axesPreloaded && PageTextStyle.fontCacheStatistics["variationAxisEnumerations"] == enumerations
                    _ = try renderer.render(commands,viewport: viewport,scale: scale)
                    let elapsed = (ProcessInfo.processInfo.systemUptime-started) * 1000
                    timings.append(elapsed)
                    if index >= warmupFrames {
                        warmedTimings.append(elapsed)
                        let stages = cache.frameWorkMilliseconds
                        let values = [stages.fontVariation, stages.outlineFlatten, stages.outlineUpload, stages.spatialEvaluation,
                                      stages.spatialPreparation, stages.outlinePreflight, stages.outlineEviction]
                        for stage in stageTotals.indices { stageTotals[stage] += values[stage] }
                    }
                    if index == 0 { referencePoints = points }
                    stable = stable && points == referencePoints && input.caretRect == caret
                    allVectors = allVectors && commands.dropFirst().allSatisfy { $0.kind == 3 }
                    totalDrawCommands += commands.count-1
                    let stats = cache.statistics
                    let bytes = stats["outlineBytes"] as? Int ?? Int.max
                    maxOutlineBytes = max(maxOutlineBytes,bytes)
                    maxEntries = max(maxEntries,stats["outlineEntries"] as? Int ?? Int.max)
                    maxShapes = max(maxShapes,stats["shapingChargedBytes"] as? Int ?? Int.max)
                    bounded = bounded && bytes <= 4 * 1_048_576 && maxShapes <= 4 * 1_048_576
                        && (stats["glyphAtlasBytes"] as? Int == 0) && (stats["glyphEntries"] as? Int == 0)
                    if [0,1,2,3,count-1].contains(index) {
                        let began = ProcessInfo.processInfo.systemUptime
                        try renderer.capturePNG(to: capture)
                        captures[index] = try Data(contentsOf: capture)
                        captureTimes.append((ProcessInfo.processInfo.systemUptime-began) * 1000)
                    }
                }
                let pixelsChanged = captures[0] != captures[2] && captures[0] != captures[count-1]
                let intervalsStable = captures[0] == captures[1] && captures[2] == captures[3]
                let finalStatistics = cache.statistics
                let stageSummary = Dictionary(uniqueKeysWithValues: zip(stageNames, stageTotals).map {
                    ($0.0, ["totalMs": $0.1, "meanMs": $0.1 / Double(measuredFrames)])
                })
                let measuredCacheDeltas = Dictionary(uniqueKeysWithValues:
                    ["outlineCacheHits", "outlineCacheMisses", "outlineUploads", "outlineEvictions"].map { key in
                        let before = (measuredCacheBefore[key] as? NSNumber)?.uint64Value ?? 0
                        let after = (finalStatistics[key] as? NSNumber)?.uint64Value ?? 0
                        return (key, after >= before ? after - before : 0)
                    })
                checks.append(["name": "spatial_gradient_stress_\(Int(scale))x", "passed": stable && bounded && allVectors && pixelsChanged && intervalsStable && axesPreloaded
                    && referencePoints.count == 26 && temporalBoundaries && ticks.count == count - 2,
                    "frames": count,"stops": 11,"updatesPerSecond": spatialAnimationUpdatesPerSecond,"distinctTicks": ticks.count,
                    "warmupFrames": warmupFrames,"measuredFrames": measuredFrames,
                    "warmupReachedEviction": ((measuredCacheBefore["outlineEvictions"] as? NSNumber)?.uint64Value ?? 0)
                        > evictionsBeforeWarmup,
                    "tickIntervalSeconds": spatialAnimationTickInterval, "tickBoundariesCorrect": temporalBoundaries,
                    "glyphSamplesPerFrame": referencePoints.count,"drawCommands": totalDrawCommands,
                    "referenceGeometryAndCaretStable": stable,"pixelsChangeAtBoundary": pixelsChanged,"pixelsStableWithinInterval": intervalsStable,
                    "variationAxesPreloadedBeforeGPUFrames": axesPreloaded,
                    "maximumOutlineBytes": maxOutlineBytes,"maximumOutlineEntries": maxEntries,"maximumShapingBytes": maxShapes,
                    "rasterGlyphEntries": cache.statistics["glyphEntries"] ?? -1,
                    "cpuFramePreparationAndSubmissionMs": ["minimum": timings.min()!,"median": percentile(timings,0.5),"p95": percentile(timings,0.95)],
                    "warmedCPUFramePreparationAndSubmissionMs": ["minimum": warmedTimings.min()!,"median": percentile(warmedTimings,0.5),"p95": percentile(warmedTimings,0.95)],
                    "warmedStageTimings": stageSummary,"warmedCacheDeltas": measuredCacheDeltas,
                    "textStatisticsAfterWarmup": measuredCacheBefore,
                    "captureAndGPUWaitMs": ["minimum": captureTimes.min()!,"median": percentile(captureTimes,0.5),"p95": percentile(captureTimes,0.95)],
                    "totalCompletedSequenceMs": (ProcessInfo.processInfo.systemUptime-totalStart) * 1000,
                    "finalTextStatistics": finalStatistics])
            } catch { checks.append(["name": "spatial_gradient_stress_\(Int(scale))x", "passed": false,"error": error.localizedDescription]) }
        }
        return checks
    }

    #endif

    /// Call before constructing a frame's command list. Scale changes discard
    /// old rasterization; no previous-frame command list may then be resubmitted.
    func beginFrame(scale: CGFloat) {
        if let backingScale, backingScale != scale { reset() }
        variedFonts.removeAll(keepingCapacity: true); weightAxes.removeAll(keepingCapacity: true)
        fontVariationMs = 0; outlineFlattenMs = 0; outlineUploadMs = 0
        spatialEvaluationMs = 0; spatialPreparationMs = 0; outlinePreflightMs = 0; outlineEvictionMs = 0
        sampledClusters = 0; nonvariableGlyphs = 0; nonvariableFonts.removeAll(keepingCapacity: true)
        backingScale = scale
        frame &+= 1
    }

    /// Read existing frame timers without constructing the statistics dictionary.
    var frameWorkMilliseconds: (fontVariation: Double, outlineFlatten: Double, outlineUpload: Double,
        spatialEvaluation: Double, spatialPreparation: Double, outlinePreflight: Double, outlineEviction: Double) {
        (fontVariationMs, outlineFlattenMs, outlineUploadMs,
         spatialEvaluationMs, spatialPreparationMs, outlinePreflightMs, outlineEvictionMs)
    }

    /// Flush once after all text commands have been appended, before submission.
    /// Current-frame pages stay pinned until the next beginFrame, so eviction
    /// cannot invalidate a texture referenced by this frame's commands.
    func endFrame() throws {
        for page in pages where page.dirty {
            try renderer.upload(id: page.id, width: page.extent, height: page.extent,
                                kind: page.kind, bytes: page.pixels)
            page.dirty = false
            uploads &+= 1
        }
    }

    private func clearOutlines() {
        for outline in outlines.values { renderer.remove(id: outline.id) }
        outlines.removeAll(keepingCapacity: true)
        newestOutline = nil; oldestOutline = nil
        outlineBytes = 0
    }

    private func unlinkOutline(_ key: OutlineKey, entry: OutlineGlyph) {
        if let previous = entry.previous { outlines[previous]?.next = entry.next }
        else { newestOutline = entry.next }
        if let next = entry.next { outlines[next]?.previous = entry.previous }
        else { oldestOutline = entry.previous }
    }

    private func retainNewestOutline(_ key: OutlineKey, entry: OutlineGlyph) {
        var entry = entry
        entry.previous = nil
        entry.next = newestOutline
        if let newestOutline { outlines[newestOutline]?.previous = key }
        else { oldestOutline = key }
        newestOutline = key
        outlines[key] = entry
    }

    private func touchOutline(_ key: OutlineKey, entry: OutlineGlyph) -> OutlineGlyph {
        var entry = entry
        entry.lastUsed = frame
        if newestOutline == key { outlines[key] = entry }
        else {
            unlinkOutline(key, entry: entry)
            retainNewestOutline(key, entry: entry)
        }
        return entry
    }

    private func evictOldestOutline() throws {
        // Every current-frame hit/insertion moves to the front. If the tail is
        // pinned, the whole list is pinned; no scan or temporary collection is
        // needed. Previous-frame entries remain eligible in actual access order.
        guard let key = oldestOutline, let entry = outlines[key], entry.lastUsed != frame else {
            throw CacheError.exhausted("pinned visible glyph outlines")
        }
        unlinkOutline(key, entry: entry)
        outlines.removeValue(forKey: key)
        renderer.remove(id: entry.id)
        outlineBytes -= entry.chargedBytes
        outlineEvictions &+= 1
    }

    func reset() {
        clearOutlines()
        variedFonts.removeAll(keepingCapacity: false); weightAxes.removeAll(keepingCapacity: false)
        for page in pages { renderer.remove(id: page.id) }
        pages.removeAll(keepingCapacity: false)
        glyphs.removeAll(keepingCapacity: false)
        shapes.removeAll(keepingCapacity: false)
        textureBytes = 0
        shapeBytes = 0
        backingScale = nil
    }

    /// The rectangle and clip use top-left page coordinates. Frame construction
    /// matches the existing CoreText measurement and wrapping contract exactly.
    func append(text: String, font: PageFont, rect: CGRect, clip: CGRect,
                color: [Double], scale: CGFloat, style: PageTextStyle? = nil,
                weightProvider: (([CGPoint]) throws -> [CGFloat])? = nil,
                commands: inout [MantleGpuCommand]) throws {
        let style = style ?? PageTextStyle(size: font.pointSize, bold: CTFontGetSymbolicTraits(font as CTFont).contains(.traitBold))
        guard !text.isEmpty, rect.width > 0,
              rect.insetBy(dx: -style.size, dy: -style.size * 2).intersects(clip) else { return }
        try validate(scale: scale)
        let key = ShapeKey(text: text, font: FontIdentity(font as CTFont), style: style, width: rect.width, height: rect.height)
        let positioned: [PositionedGlyph]
        if var shape = shapes[key] {
            shape.lastUsed = frame
            shapes[key] = shape
            positioned = shape.glyphs
        } else {
            var result: [PositionedGlyph] = []
            for positioned in style.positionedLines(text: text, size: rect.size, font: font) {
                result.append(contentsOf: positionedGlyphs(line: positioned.line, baseline: positioned.baseline, sourceText: text))
            }
            // Only flattened glyph geometry is retained; frames, lines, and
            // attributed strings are released. Conservatively charge two array
            // capacities plus text keys, font identities, and dictionary storage.
            let charged = 512 + text.utf8.count * 2 + text.utf16.count * 2
                + style.families.reduce(0) { $0 + $1.utf8.count * 2 }
                + style.variations.reduce(0) { $0 + $1.tag.utf8.count * 2 + MemoryLayout<PageFontVariation>.stride * 2 }
                + result.count * (MemoryLayout<PositionedGlyph>.stride * 2 + 96)
            guard charged <= maximumShapeBytes else { throw CacheError.exhausted("shaped text") }
            while shapeBytes + charged > maximumShapeBytes, let oldest = shapes.min(by: { $0.value.lastUsed < $1.value.lastUsed }) {
                shapeBytes -= oldest.value.chargedBytes
                shapes.removeValue(forKey: oldest.key)
                shapeEvictions &+= 1
            }
            shapes[key] = Shape(glyphs: result, chargedBytes: charged, lastUsed: frame)
            shapeBytes += charged
            positioned = result
        }
        try append(positioned: positioned, offset: rect.origin, clip: clip, color: color, scale: scale,
                   weightProvider: weightProvider, commands: &commands)
    }

    /// Single-line controls pass their CoreText line and its baseline in top-left
    /// page coordinates. Run positions are converted from CoreText's upward Y.
    func append(line: CTLine, baseline: CGPoint, clip: CGRect, color: [Double],
                scale: CGFloat, sourceText: String? = nil,
                weightProvider: (([CGPoint]) throws -> [CGFloat])? = nil,
                commands: inout [MantleGpuCommand]) throws {
        try validate(scale: scale)
        try append(positioned: positionedGlyphs(line: line, baseline: baseline, sourceText: sourceText), offset: .zero,
                   clip: clip, color: color, scale: scale, weightProvider: weightProvider, commands: &commands)
    }

    private func validate(scale: CGFloat) throws {
        guard scale.isFinite, scale > 0, scale <= 8 else { throw CacheError.invalidScale }
    }

    private func positionedGlyphs(line: CTLine, baseline: CGPoint, sourceText: String? = nil) -> [PositionedGlyph] {
        PageTextStyle.preloadAxes(in: line)
        var result: [PositionedGlyph] = []
        result.reserveCapacity(CTLineGetGlyphCount(line))
        let string = sourceText as NSString?
        for run in CTLineGetGlyphRuns(line) as! [CTRun] {
            let attributes = CTRunGetAttributes(run) as NSDictionary
            guard let value = attributes[kCTFontAttributeName] else { continue }
            let identity = FontIdentity(value as! CTFont)
            let count = CTRunGetGlyphCount(run)
            var ids = [CGGlyph](repeating: 0, count: count)
            var positions = [CGPoint](repeating: .zero, count: count)
            var indices = [CFIndex](repeating: 0, count: count)
            var advances = [CGSize](repeating: .zero, count: count)
            CTRunGetGlyphs(run, CFRange(location: 0, length: 0), &ids)
            CTRunGetPositions(run, CFRange(location: 0, length: 0), &positions)
            CTRunGetStringIndices(run, CFRange(location: 0, length: 0), &indices)
            CTRunGetAdvances(run, CFRange(location: 0, length: 0), &advances)
            for index in 0..<count {
                let stringIndex = indices[index]
                let cluster = string.flatMap { text in
                    (stringIndex >= 0 && stringIndex < text.length) ? text.rangeOfComposedCharacterSequence(at: stringIndex).location : nil
                } ?? stringIndex
                let point = CGPoint(x: baseline.x + positions[index].x, y: baseline.y - positions[index].y)
                result.append(PositionedGlyph(font: identity, glyph: ids[index], baseline: point,
                    cluster: cluster, sample: point, advance: advances[index].width))
            }
        }
        // Ligatures share their source index. Extended graphemes keep combining
        // marks with their base even when CoreText emits separate font runs.
        // For callers without source text, zero-advance marks share the closest
        // preceding source cluster; editor callers should pass sourceText.
        if string == nil {
            let bases = result.filter { abs($0.advance) > 0.0001 }
            result = result.map { glyph in
                guard abs(glyph.advance) <= 0.0001,
                      let base = bases.filter({ $0.cluster <= glyph.cluster }).max(by: { $0.cluster < $1.cluster }) else { return glyph }
                return PositionedGlyph(font: glyph.font, glyph: glyph.glyph, baseline: glyph.baseline,
                    cluster: base.cluster, sample: glyph.sample, advance: glyph.advance)
            }
        }
        var ranges: [Int: (CGFloat, CGFloat, CGFloat)] = [:]
        for glyph in result {
            let low = min(glyph.baseline.x, glyph.baseline.x + glyph.advance)
            let high = max(glyph.baseline.x, glyph.baseline.x + glyph.advance)
            if let old = ranges[glyph.cluster] { ranges[glyph.cluster] = (min(old.0, low), max(old.1, high), old.2) }
            else { ranges[glyph.cluster] = (low, high, glyph.baseline.y) }
        }
        for index in result.indices {
            let range = ranges[result[index].cluster]!
            result[index].sample = CGPoint(x: (range.0 + range.1) / 2, y: range.2)
        }
        return result
    }

    private func append(positioned: [PositionedGlyph], offset: CGPoint, clip: CGRect, color: [Double], scale: CGFloat,
                        weightProvider: (([CGPoint]) throws -> [CGFloat])?, commands: inout [MantleGpuCommand]) throws {
        guard let weightProvider else {
            for glyph in positioned { try append(glyph: glyph, offset: offset, clip: clip, color: color, scale: scale, commands: &commands) }
            return
        }
        let preparationStarted = ProcessInfo.processInfo.systemUptime
        let visible = positioned.filter { glyph in
            var id = glyph.glyph
            let bounds = CTFontGetBoundingRectsForGlyphs(glyph.font.font, .horizontal, &id, nil, 1)
            guard !bounds.isEmpty, !bounds.isNull else { return false }
            let ink = CGRect(x: glyph.baseline.x + offset.x + bounds.minX, y: glyph.baseline.y + offset.y - bounds.maxY,
                             width: bounds.width, height: bounds.height)
            let allowance = CTFontGetSize(glyph.font.font) * 0.25 + 1 / scale
            return ink.insetBy(dx: -allowance, dy: -allowance).intersects(clip)
        }
        var indices: [Int: Int] = [:]
        var points: [CGPoint] = []
        for glyph in visible where indices[glyph.cluster] == nil {
            indices[glyph.cluster] = points.count
            points.append(CGPoint(x: glyph.sample.x + offset.x, y: glyph.sample.y + offset.y))
        }
        spatialPreparationMs += (ProcessInfo.processInfo.systemUptime - preparationStarted) * 1000
        guard !points.isEmpty else { return }
        let weights: [CGFloat]
        do {
            let evaluationStarted = ProcessInfo.processInfo.systemUptime
            defer { spatialEvaluationMs += (ProcessInfo.processInfo.systemUptime - evaluationStarted) * 1000 }
            weights = try weightProvider(points)
        }
        guard weights.count == points.count, weights.allSatisfy({ $0.isFinite && (1...1000).contains($0) }) else { throw CacheError.invalidWeights }
        sampledClusters += weights.count
        for glyph in visible {
            if CTFontGetSymbolicTraits(glyph.font.font).contains(.traitColorGlyphs) {
                try append(glyph: glyph, offset: offset, clip: clip, color: color, scale: scale, commands: &commands)
                continue
            }
            let axes: [PageFontAxis]
            if let cached = weightAxes[glyph.font] { axes = cached }
            else {
                axes = PageTextStyle.axes(of: glyph.font.font)
                if weightAxes.count < 256 { weightAxes[glyph.font] = axes }
            }
            let hasWeight = axes.contains { $0.identifier == PageTextStyle.weightAxisID }
            if !hasWeight {
                nonvariableGlyphs += 1
                if nonvariableFonts.count < 32 { nonvariableFonts.insert(CTFontCopyPostScriptName(glyph.font.font) as String) }
            }
            try appendOutline(font: glyph.font, weight: hasWeight ? weights[indices[glyph.cluster]!] : nil,
                              glyph: glyph.glyph, baseline: CGPoint(x: glyph.baseline.x + offset.x, y: glyph.baseline.y + offset.y),
                              clip: clip, color: color, scale: scale, commands: &commands)
        }
    }

    private func appendOutline(font: FontIdentity, weight: CGFloat?, glyph: CGGlyph, baseline: CGPoint, clip: CGRect, color: [Double],
                               scale: CGFloat, commands: inout [MantleGpuCommand]) throws {
        let key = OutlineKey(font: font, glyph: glyph, scale: scale, weight: weight)
        let entry: OutlineGlyph
        if let cached = outlines[key] {
            entry = touchOutline(key, entry: cached)
            outlineCacheHits &+= 1
        }
        else {
            outlineCacheMisses &+= 1
            let fontStarted = ProcessInfo.processInfo.systemUptime
            let varied: CTFont
            if let weight {
                let variationKey = VariationKey(font: font,weight: weight)
                if let cached = variedFonts[variationKey] { varied = cached }
                else {
                    varied = PageTextStyle.variedFont(font.font,weight: weight,
                        knownAxes: weightAxes[font] ?? PageTextStyle.axes(of: font.font))
                    if variedFonts.count < 4096 { variedFonts[variationKey] = varied }
                }
            } else { varied = font.font }
            guard let path = CTFontCreatePathForGlyph(varied, glyph, nil) else { throw CacheError.invalidGlyph }
            fontVariationMs += (ProcessInfo.processInfo.systemUptime-fontStarted) * 1000
            let bounds = path.boundingBoxOfPath
            guard !bounds.isNull, !bounds.isEmpty else { return }
            let local = CGRect(x: bounds.minX, y: -bounds.maxY, width: bounds.width, height: bounds.height).insetBy(dx: -1 / scale, dy: -1 / scale)
            guard [local.minX,local.minY,local.width,local.height].allSatisfy({ $0.isFinite && abs($0) <= 100_000 }) else { throw CacheError.invalidGlyph }
            let document = local.offsetBy(dx: baseline.x, dy: baseline.y)
            guard document.intersects(clip) else { return }
            let flattenStarted = ProcessInfo.processInfo.systemUptime
            let segments = try Self.flatten(path: path, tolerance: 0.25 / scale)
            outlineFlattenMs += (ProcessInfo.processInfo.systemUptime-flattenStarted) * 1000
            guard !segments.isEmpty else { return }
            let bytes: Int
            do {
                let preflightStarted = ProcessInfo.processInfo.systemUptime
                defer { outlinePreflightMs += (ProcessInfo.processInfo.systemUptime - preflightStarted) * 1000 }
                bytes = try renderer.outlineBytes(segments: segments)
            }
            guard bytes <= maximumOutlineBytes else { throw CacheError.exhausted("visible glyph outlines") }
            if outlines.count >= 4096 || outlineBytes + bytes > maximumOutlineBytes {
                let evictionStarted = ProcessInfo.processInfo.systemUptime
                defer { outlineEvictionMs += (ProcessInfo.processInfo.systemUptime - evictionStarted) * 1000 }
                while outlines.count >= 4096 || outlineBytes + bytes > maximumOutlineBytes {
                    try evictOldestOutline()
                }
            }
            let id = renderer.allocateTextureID()
            let uploadStarted = ProcessInfo.processInfo.systemUptime
            try renderer.uploadOutline(id: id, segments: segments)
            outlineUploadMs += (ProcessInfo.processInfo.systemUptime-uploadStarted) * 1000
            entry = OutlineGlyph(id: id, bounds: local, chargedBytes: bytes, lastUsed: frame, previous: nil, next: nil)
            retainNewestOutline(key, entry: entry); outlineBytes += bytes; outlineUploads &+= 1
        }
        let bounds = entry.bounds.offsetBy(dx: baseline.x, dy: baseline.y)
        guard bounds.intersects(clip) else { return }
        var command = gpuCommand(rect: bounds, clip: clip, color: color, texture: entry.id, kind: 3)
        command.u0 = Float(entry.bounds.minX); command.v0 = Float(entry.bounds.minY)
        command.u1 = Float(entry.bounds.maxX); command.v1 = Float(entry.bounds.maxY)
        commands.append(command)
    }

    /// Adaptively flatten outlines in logical pixels; the requested tolerance
    /// bounds curve-to-segment deviation to one quarter of a physical pixel.
    static func flatten(path: CGPath, tolerance: CGFloat, maximumSegments: Int = 2048) throws -> [Float] {
        guard tolerance.isFinite, tolerance > 0, maximumSegments > 0, maximumSegments <= 2048 else { throw CacheError.invalidGlyph }
        var output: [Float] = []
        var current = CGPoint.zero, first = CGPoint.zero
        var active = false
        var failure: CacheError?
        func distance(_ point: CGPoint, _ a: CGPoint, _ b: CGPoint) -> CGFloat {
            let dx = b.x - a.x, dy = b.y - a.y
            let squaredLength = dx * dx + dy * dy
            guard squaredLength > 0.00000000000001 else { return hypot(point.x-a.x,point.y-a.y) }
            let along = min(1, max(0, ((point.x-a.x) * dx + (point.y-a.y) * dy) / squaredLength))
            return hypot(point.x-a.x-along * dx,point.y-a.y-along * dy)
        }
        func midpoint(_ a: CGPoint, _ b: CGPoint) -> CGPoint { CGPoint(x: (a.x+b.x)/2, y: (a.y+b.y)/2) }
        func emit(_ a: CGPoint, _ b: CGPoint) {
            guard failure == nil, a != b else { return }
            guard [a.x,a.y,b.x,b.y].allSatisfy({ $0.isFinite && abs($0) <= 100_000 }) else { failure = .invalidGlyph; return }
            guard output.count / 4 < maximumSegments else { failure = .exhausted("glyph outline segments"); return }
            output.append(contentsOf: [Float(a.x),Float(-a.y),Float(b.x),Float(-b.y)])
        }
        func quadratic(_ a: CGPoint, _ b: CGPoint, _ c: CGPoint, _ depth: Int) {
            guard failure == nil else { return }
            if distance(b,a,c) <= tolerance { emit(a,c); return }
            guard depth < 16 else { failure = .exhausted("outline subdivision depth"); return }
            let ab=midpoint(a,b), bc=midpoint(b,c), center=midpoint(ab,bc)
            quadratic(a,ab,center,depth+1); quadratic(center,bc,c,depth+1)
        }
        func cubic(_ a: CGPoint, _ b: CGPoint, _ c: CGPoint, _ d: CGPoint, _ depth: Int) {
            guard failure == nil else { return }
            if max(distance(b,a,d),distance(c,a,d)) <= tolerance { emit(a,d); return }
            guard depth < 16 else { failure = .exhausted("outline subdivision depth"); return }
            let ab=midpoint(a,b),bc=midpoint(b,c),cd=midpoint(c,d),abc=midpoint(ab,bc),bcd=midpoint(bc,cd),center=midpoint(abc,bcd)
            cubic(a,ab,abc,center,depth+1); cubic(center,bcd,cd,d,depth+1)
        }
        path.applyWithBlock { pointer in
            guard failure == nil else { return }
            let element=pointer.pointee
            switch element.type {
            case .moveToPoint:
                if active { emit(current,first) }
                current=element.points[0]; first=current; active=true
            case .addLineToPoint: emit(current,element.points[0]); current=element.points[0]
            case .addQuadCurveToPoint: quadratic(current,element.points[0],element.points[1],0); current=element.points[1]
            case .addCurveToPoint: cubic(current,element.points[0],element.points[1],element.points[2],0); current=element.points[2]
            case .closeSubpath: emit(current,first); current=first; active=false
            @unknown default: failure = .invalidGlyph
            }
        }
        if active { emit(current,first) }
        if let failure { throw failure }
        return output
    }

    private func append(glyph: PositionedGlyph, offset: CGPoint, clip: CGRect, color: [Double],
                        scale: CGFloat, commands: inout [MantleGpuCommand]) throws {
        let baseline = CGPoint(x: (glyph.baseline.x + offset.x) * scale,
                               y: (glyph.baseline.y + offset.y) * scale)
        guard baseline.x.isFinite, baseline.y.isFinite else { throw CacheError.invalidGlyph }
        let baseX = floor(baseline.x)
        let baseY = floor(baseline.y)
        let phaseX = min(3, max(0, Int(floor((baseline.x - baseX) * 4))))
        let phaseY = min(3, max(0, Int(floor((baseline.y - baseY) * 4))))
        let key = GlyphKey(font: glyph.font, glyph: glyph.glyph, scale: scale, phaseX: phaseX, phaseY: phaseY)
        var glyphID = glyph.glyph
        let bounds = CTFontGetBoundingRectsForGlyphs(glyph.font.font, .horizontal, &glyphID, nil, 1)
        guard !bounds.isNull, !bounds.isEmpty else { return } // Spaces need no atlas slot.
        guard bounds.minX.isFinite, bounds.maxX.isFinite, bounds.minY.isFinite, bounds.maxY.isFinite else { throw CacheError.invalidGlyph }
        // Cull using glyph ink, not just the baseline; accents and negative
        // bearings may extend beyond the nominal text rectangle.
        let ink = CGRect(x: (baseX + CGFloat(phaseX) / 4) / scale + bounds.minX,
                         y: (baseY + CGFloat(phaseY) / 4) / scale - bounds.maxY,
                         width: bounds.width, height: bounds.height)
        guard ink.insetBy(dx: -2 / scale, dy: -2 / scale).intersects(clip) else { return }
        let entry: Glyph
        if let cached = glyphs[key] {
            entry = cached
            cacheHits &+= 1
        } else {
            entry = try rasterize(key: key, bounds: bounds)
            glyphs[key] = entry
            cacheMisses &+= 1
        }
        guard let page = pages.first(where: { $0.id == entry.page }) else { throw CacheError.exhausted("missing glyph page") }
        page.lastUsed = frame
        var command = MantleGpuCommand()
        command.rect = MantleGpuRect(x: Float((baseX + CGFloat(entry.bearingX)) / scale),
                                    y: Float((baseY + CGFloat(entry.bearingY)) / scale),
                                    width: Float(CGFloat(entry.width) / scale), height: Float(CGFloat(entry.height) / scale))
        command.clip = MantleGpuRect(x: Float(clip.minX), y: Float(clip.minY), width: Float(clip.width), height: Float(clip.height))
        let rgba = color.count == 4 ? color : [0, 0, 0, 1]
        command.color = entry.kind == 2
            ? MantleGpuColor(r: 1, g: 1, b: 1, a: Float(rgba[3]))
            : MantleGpuColor(r: Float(rgba[0]), g: Float(rgba[1]), b: Float(rgba[2]), a: Float(rgba[3]))
        command.texture = entry.page
        command.kind = entry.kind
        command.u0 = Float(entry.x) / Float(page.extent)
        command.v0 = Float(entry.y) / Float(page.extent)
        command.u1 = Float(entry.x + entry.width) / Float(page.extent)
        command.v1 = Float(entry.y + entry.height) / Float(page.extent)
        commands.append(command)
    }

    private func rasterize(key: GlyphKey, bounds: CGRect) throws -> Glyph {
        let phaseX = CGFloat(key.phaseX) / 4
        let phaseY = CGFloat(key.phaseY) / 4
        let left = floor(bounds.minX * key.scale + phaseX) - 2
        let top = floor(-bounds.maxY * key.scale + phaseY) - 2
        let right = ceil(bounds.maxX * key.scale + phaseX) + 2
        let bottom = ceil(-bounds.minY * key.scale + phaseY) + 2
        guard right - left > 0, bottom - top > 0, right - left <= 2048, bottom - top <= 2048,
              abs(left) < 1_000_000, abs(top) < 1_000_000 else { throw CacheError.invalidGlyph }
        let width = Int(right - left)
        let height = Int(bottom - top)
        let kind: UInt32 = CTFontGetSymbolicTraits(key.font.font).contains(.traitColorGlyphs) ? 2 : 1
        let channels = kind == 1 ? 1 : 4
        var pixels = [UInt8](repeating: 0, count: width * height * channels)
        try pixels.withUnsafeMutableBytes { raw in
            let context: CGContext?
            if kind == 1 {
                context = CGContext(data: raw.baseAddress, width: width, height: height, bitsPerComponent: 8,
                                    bytesPerRow: width, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)
            } else {
                context = CGContext(data: raw.baseAddress, width: width, height: height, bitsPerComponent: 8,
                                    bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)
            }
            guard let context else { throw CacheError.bitmap }
            context.setAllowsFontSmoothing(false)
            context.setShouldSmoothFonts(false)
            context.setAllowsAntialiasing(true)
            context.setShouldAntialias(true)
            context.setAllowsFontSubpixelPositioning(true)
            context.setShouldSubpixelPositionFonts(true)
            context.textMatrix = .identity
            context.setFillColor(CGColor(gray: 1, alpha: 1))
            // Bitmap rows are top-down; CoreText glyph coordinates are Y-up.
            context.translateBy(x: -left + phaseX, y: CGFloat(height) + top - phaseY)
            context.scaleBy(x: key.scale, y: key.scale)
            var glyph = key.glyph
            var position = CGPoint.zero
            CTFontDrawGlyphs(key.font.font, &glyph, &position, 1, context)
        }
        if kind == 2 {
            // The GPU samples sRGB RGB and linear alpha, then premultiplies in
            // its shader. Upload straight-alpha bytes, never encoded premultiplied RGB.
            for index in stride(from: 0, to: pixels.count, by: 4) {
                let alpha = Int(pixels[index + 3])
                if alpha > 0 && alpha < 255 {
                    for component in 0..<3 {
                        pixels[index + component] = UInt8(min(255, (Int(pixels[index + component]) * 255 + alpha / 2) / alpha))
                    }
                }
            }
        }
        let (page, x, y) = try reserve(width: width, height: height, kind: kind)
        for row in 0..<height {
            let destination = ((y + row) * page.extent + x) * channels
            let source = row * width * channels
            page.pixels.replaceSubrange(destination..<(destination + width * channels),
                                        with: pixels[source..<(source + width * channels)])
        }
        page.dirty = true
        page.lastUsed = frame
        return Glyph(page: page.id, x: x, y: y, width: width, height: height,
                     bearingX: Int(left), bearingY: Int(top), kind: kind)
    }

    private func reserve(width: Int, height: Int, kind: UInt32) throws -> (AtlasPage, Int, Int) {
        for page in pages where page.kind == kind {
            if let (x, y) = page.reserve(width: width, height: height) { return (page, x, y) }
        }
        // A few emoji should not allocate a 4 MiB color page. Keep coverage
        // pages dense while growing color pages only when glyph bounds need it;
        // an explicitly smaller test extent still applies to both formats.
        var extent = kind == 1 ? defaultPageExtent : min(defaultPageExtent, 256)
        while extent < max(width, height) { extent *= 2 }
        let needed = extent * extent * (kind == 1 ? 1 : 4)
        guard needed <= maximumTextureBytes else { throw CacheError.exhausted("glyph atlas page") }
        while textureBytes + needed > maximumTextureBytes {
            guard let oldest = pages.filter({ $0.lastUsed != frame }).min(by: { $0.lastUsed < $1.lastUsed }) else {
                throw CacheError.exhausted("visible glyph atlas")
            }
            renderer.remove(id: oldest.id)
            textureBytes -= oldest.allocationBytes
            glyphs = glyphs.filter { $0.value.page != oldest.id }
            pages.removeAll { $0.id == oldest.id }
            pageEvictions &+= 1
        }
        let page = AtlasPage(id: renderer.allocateTextureID(), extent: extent, kind: kind)
        pages.append(page)
        textureBytes += page.allocationBytes
        guard let (x, y) = page.reserve(width: width, height: height) else { throw CacheError.invalidGlyph }
        return (page, x, y)
    }
}
