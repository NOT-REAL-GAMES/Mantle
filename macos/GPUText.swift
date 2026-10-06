import AppKit
import CoreText

/// CoreText performs shaping and fallback; page pixels are only submitted as GPU
/// quads. No language, Unicode range, or font is preloaded: visible shaped glyphs
/// populate the atlas on demand, including glyphs in fallback fonts.
final class GPUTextCache {
    enum CacheError: LocalizedError {
        case invalidScale
        case invalidGlyph
        case exhausted(String)
        case bitmap

        var errorDescription: String? {
            switch self {
            case .invalidScale: return "Invalid glyph backing scale"
            case .invalidGlyph: return "Glyph dimensions exceed the bounded raster atlas"
            case .exhausted(let resource): return "GPU text resource limit exceeded: \(resource)"
            case .bitmap: return "Could not rasterize a CoreText glyph"
            }
        }
    }

    private final class FontIdentity: Hashable {
        let font: CTFont
        init(_ font: CTFont) { self.font = font }
        static func == (lhs: FontIdentity, rhs: FontIdentity) -> Bool { CFEqual(lhs.font, rhs.font) }
        func hash(into hasher: inout Hasher) { hasher.combine(CFHash(font)) }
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

    /// Smaller limits/page extents are useful for exercising eviction in native
    /// readback tests. Production pages start at 1024 for coverage and 256 for
    /// color glyphs, within the fixed 16 MiB / 4 MiB defaults.
    init(renderer: GPURenderer, maximumTextureBytes: Int = 16 * 1_048_576,
         maximumShapeBytes: Int = 4 * 1_048_576, pageExtent: Int = 1024) {
        self.renderer = renderer
        self.maximumTextureBytes = max(1, maximumTextureBytes)
        self.maximumShapeBytes = max(1, maximumShapeBytes)
        defaultPageExtent = max(16, min(2048, pageExtent))
    }

    var statistics: [String: Any] {
        ["glyphAtlasBytes": textureBytes, "glyphAtlasCPUBytes": textureBytes,
         "glyphAtlasPages": pages.count, "glyphEntries": glyphs.count,
         "shapingChargedBytes": shapeBytes, "shapingEntries": shapes.count,
         "glyphCacheHits": cacheHits, "glyphCacheMisses": cacheMisses,
         "glyphPageEvictions": pageEvictions, "shapingEvictions": shapeEvictions,
         "glyphPageUploads": uploads]
    }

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

    /// Call before constructing a frame's command list. Scale changes discard
    /// old rasterization; no previous-frame command list may then be resubmitted.
    func beginFrame(scale: CGFloat) {
        if let backingScale, backingScale != scale { reset() }
        backingScale = scale
        frame &+= 1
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

    func reset() {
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
    func append(text: String, font: NSFont, rect: CGRect, clip: CGRect,
                color: [Double], scale: CGFloat, style: PageTextStyle? = nil,
                commands: inout [MantleGpuCommand]) throws {
        let style = style ?? PageTextStyle(size: font.pointSize, bold: NSFontManager.shared.traits(of: font).contains(.boldFontMask))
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
                result.append(contentsOf: positionedGlyphs(line: positioned.line, baseline: positioned.baseline))
            }
            // Only flattened glyph geometry is retained; frames, lines, and
            // attributed strings are released. Conservatively charge two array
            // capacities plus text keys, font identities, and dictionary storage.
            let charged = 512 + text.utf8.count * 2 + text.utf16.count * 2
                + style.families.reduce(0) { $0 + $1.utf8.count * 2 }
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
        for glyph in positioned {
            try append(glyph: glyph, offset: rect.origin, clip: clip, color: color, scale: scale, commands: &commands)
        }
    }

    /// Single-line controls pass their CoreText line and its baseline in top-left
    /// page coordinates. Run positions are converted from CoreText's upward Y.
    func append(line: CTLine, baseline: CGPoint, clip: CGRect, color: [Double],
                scale: CGFloat, commands: inout [MantleGpuCommand]) throws {
        try validate(scale: scale)
        for glyph in positionedGlyphs(line: line, baseline: baseline) {
            try append(glyph: glyph, offset: .zero, clip: clip, color: color, scale: scale, commands: &commands)
        }
    }

    private func validate(scale: CGFloat) throws {
        guard scale.isFinite, scale > 0, scale <= 8 else { throw CacheError.invalidScale }
    }

    private func positionedGlyphs(line: CTLine, baseline: CGPoint) -> [PositionedGlyph] {
        var result: [PositionedGlyph] = []
        result.reserveCapacity(CTLineGetGlyphCount(line))
        for run in CTLineGetGlyphRuns(line) as! [CTRun] {
            let attributes = CTRunGetAttributes(run) as NSDictionary
            // CoreText always supplies the actual resolved font in a shaped run,
            // including fallback fonts. Do not substitute the requested font.
            guard let value = attributes[kCTFontAttributeName] else { continue }
            let identity = FontIdentity(value as! CTFont)
            let count = CTRunGetGlyphCount(run)
            var ids = [CGGlyph](repeating: 0, count: count)
            var positions = [CGPoint](repeating: .zero, count: count)
            CTRunGetGlyphs(run, CFRange(location: 0, length: 0), &ids)
            CTRunGetPositions(run, CFRange(location: 0, length: 0), &positions)
            for index in 0..<count {
                result.append(PositionedGlyph(font: identity, glyph: ids[index],
                    baseline: CGPoint(x: baseline.x + positions[index].x, y: baseline.y - positions[index].y)))
            }
        }
        return result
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
