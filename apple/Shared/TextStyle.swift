import Foundation
import CoreText
#if os(macOS)
import AppKit
typealias PageFont = NSFont
#else
import UIKit
typealias PageFont = UIFont
#endif

struct PageFontVariation: Hashable {
    let tag: String
    let value: CGFloat
}

struct PageFontAxis {
    let identifier: UInt32
    let minimum: CGFloat
    let maximum: CGFloat
    let defaultValue: CGFloat
}

/// CoreText variation-axis discovery can enter the font manager and costs far
/// more than copying a font with known axes. Both caches have a hard entry cap;
/// their platform-owned font objects are reported separately from glyph bytes.
private final class BoundedFontCache<Key: Hashable, Value> {
    private let lock = NSLock()
    private var entries: [Key: (value: Value, used: UInt64)] = [:]
    private var clock: UInt64 = 0
    private var misses = 0
    var count: Int { lock.withLock { entries.count } }
    var missCount: Int { lock.withLock { misses } }
    func value(for key: Key) -> Value? {
        lock.withLock {
            guard var entry = entries[key] else { misses += 1; return nil }
            clock &+= 1; entry.used = clock; entries[key] = entry
            return entry.value
        }
    }
    func insert(_ value: Value, for key: Key) {
        lock.withLock {
            if entries[key] == nil, entries.count >= 256,
               let oldest = entries.min(by: { $0.value.used < $1.value.used }) { entries.removeValue(forKey: oldest.key) }
            clock &+= 1; entries[key] = (value, clock)
        }
    }
}

private struct FontAxisCacheKey: Hashable {
    private let font: CTFont
    private let postScriptName: String
    private let source: String?
    private let fontHash: CFHashCode
    init(_ font: CTFont) {
        self.font = font
        postScriptName = CTFontCopyPostScriptName(font) as String
        source = (CTFontCopyAttribute(font, kCTFontURLAttribute) as? URL)?.absoluteString
        fontHash = source == nil ? CFHash(font) : 0
    }
    static func == (lhs: Self, rhs: Self) -> Bool {
        if lhs.source != nil || rhs.source != nil { return lhs.source == rhs.source && lhs.postScriptName == rhs.postScriptName }
        return CFEqual(lhs.font, rhs.font)
    }
    func hash(into hasher: inout Hasher) { hasher.combine(source); hasher.combine(postScriptName); hasher.combine(fontHash) }
}

/// One typography contract shared by layout measurement, GPU glyph placement,
/// and nonpainting input responders. All dimensions are logical CSS pixels.
struct PageTextStyle: Hashable {
    private struct FontSelection: Hashable {
        let size, weight: CGFloat
        let families: [String]
        let variations: [PageFontVariation]
    }
    private static let resolvedFonts = BoundedFontCache<FontSelection, PageFont>()
    private static let variationAxes = BoundedFontCache<FontAxisCacheKey, [PageFontAxis]>()
    static var fontCacheStatistics: [String: Int] {
        ["resolvedFontCacheEntries": resolvedFonts.count, "variationAxisCacheEntries": variationAxes.count,
         "resolvedFontCacheLimit": 256, "variationAxisCacheLimit": 256,
         "variationAxisEnumerations": variationAxes.missCount]
    }

    /// Prewarm metadata for the default installed families only. No glyphs or
    /// intermediate animation weights are generated; fallback faces join lazily.
    static func preloadDefaultAxes() {
        for family in ["system-ui", "serif", "monospace"] {
            _ = PageTextStyle(size: 16, bold: false, families: [family]).font
        }
    }

    static func preloadAxes(in line: CTLine) {
        for run in CTLineGetGlyphRuns(line) as! [CTRun] {
            let attributes = CTRunGetAttributes(run) as NSDictionary
            if let font = attributes[kCTFontAttributeName] { _ = axes(of: font as! CTFont) }
        }
    }
    let size: CGFloat
    let bold: Bool
    let weight: CGFloat
    let variations: [PageFontVariation]
    let spatialWeight: Bool
    let families: [String]
    let align: String
    let direction: String
    /// -1 is normal; zero is an explicit zero-height CSS line box.
    let lineHeight: CGFloat

    init(size: CGFloat, bold: Bool, families: [String] = [], align: String = "start",
         direction: String = "ltr", lineHeight: CGFloat = -1, weight: CGFloat? = nil,
         variations: [PageFontVariation] = [], spatialWeight: Bool = false) {
        self.size = size.isFinite ? min(512, max(1, size)) : 16
        let numericWeight = weight ?? (bold ? 700 : 400)
        self.weight = numericWeight.isFinite ? min(1000, max(1, numericWeight)) : 400
        self.bold = self.weight >= 600
        self.spatialWeight = spatialWeight
        var axes: [String: CGFloat] = [:]
        for axis in variations.prefix(16) where Self.axisIdentifier(axis.tag) != nil && axis.value.isFinite && abs(axis.value) <= 100_000 {
            axes[axis.tag] = axis.value
        }
        self.variations = axes.keys.sorted().map { PageFontVariation(tag: $0, value: axes[$0]!) }
        self.families = families.prefix(16).compactMap { family in
            let value = family.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !value.isEmpty, value.utf8.count <= 128,
                  !value.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else { return nil }
            return value
        }
        self.align = ["left", "right", "center", "justify", "start", "end"].contains(align) ? align : "start"
        self.direction = direction == "rtl" ? "rtl" : "ltr"
        self.lineHeight = lineHeight.isFinite && lineHeight >= 0 ? min(100_000, lineHeight) : -1
    }

    var font: PageFont {
        let key = FontSelection(size: size, weight: weight, families: families, variations: variations)
        if let cached = Self.resolvedFonts.value(for: key) { return cached }
        let resolved = resolveFont()
        _ = Self.axes(of: resolved as CTFont)
        Self.resolvedFonts.insert(resolved, for: key)
        return resolved
    }

    #if os(macOS)
    private func resolveFont() -> PageFont {
        let systemWeight = Self.systemWeight(weight)
        let managerWeight = Int((Self.interpolate(weight, anchors: [(100,2),(200,3),(300,4),(400,5),(500,6),(600,8),(700,9),(800,11),(900,12)] )).rounded())
        for family in families {
            let resolved: NSFont?
            switch family.lowercased() {
            case "system-ui", "sans-serif":
                resolved = NSFont.systemFont(ofSize: size, weight: systemWeight)
            case "serif":
                resolved = Self.installedFont(family: "Times", size: size, managerWeight: managerWeight)
                    ?? NSFont(name: bold ? "Times-Bold" : "Times-Roman", size: size)
            case "monospace": resolved = NSFont.monospacedSystemFont(ofSize: size, weight: systemWeight)
            default:
                // Installed fonts only: no font URL or download request.
                resolved = Self.installedFont(family: family, size: size, managerWeight: managerWeight)
                    ?? NSFont(name: family, size: size).map { bold ? NSFontManager.shared.convert($0, toHaveTrait: .boldFontMask) : $0 }
            }
            if let resolved { return Self.variedFont(resolved as CTFont, weight: weight, variations: variations) as NSFont }
        }
        return Self.variedFont(NSFont.systemFont(ofSize: size, weight: systemWeight) as CTFont,
                               weight: weight, variations: variations) as NSFont
    }

    /// CSS weight matching must not select a condensed or italic face solely
    /// because it has a closer weight. Preserve normal width/slant first.
    private static func installedFont(family: String, size: CGFloat, managerWeight: Int) -> NSFont? {
        guard let members = NSFontManager.shared.availableMembers(ofFontFamily: family) else { return nil }
        let candidates: [(String, Int)] = members.prefix(256).compactMap { member in
            guard member.count >= 4, let name = member[0] as? String, let weight = member[2] as? NSNumber,
                  let raw = member[3] as? NSNumber else { return nil }
            let traits = NSFontTraitMask(rawValue: raw.uintValue)
            let width = traits.intersection([.condensedFontMask,.expandedFontMask]).isEmpty ? 0 : 100
            let slant = traits.contains(.italicFontMask) ? 1000 : 0
            return (name,slant + width + abs(weight.intValue-managerWeight))
        }
        for candidate in candidates.sorted(by: { $0.1 == $1.1 ? $0.0 < $1.0 : $0.1 < $1.1 }) {
            if let font = NSFont(name: candidate.0,size: size) { return font }
        }
        return nil
    }
    #else
    private func resolveFont() -> PageFont {
        let system = UIFont.systemFont(ofSize: size, weight: Self.systemWeight(weight))
        for family in families {
            let resolved: UIFont?
            switch family.lowercased() {
            case "system-ui", "sans-serif": resolved = system
            case "serif":
                resolved = system.fontDescriptor.withDesign(.serif).map { UIFont(descriptor: $0, size: size) }
            case "monospace": resolved = UIFont.monospacedSystemFont(ofSize: size, weight: Self.systemWeight(weight))
            default: resolved = Self.installedFont(family: family, size: size, weight: weight) ?? UIFont(name: family, size: size)
            }
            if let resolved { return Self.variedFont(resolved as CTFont, weight: weight, variations: variations) as UIFont }
        }
        return Self.variedFont(system as CTFont, weight: weight, variations: variations) as UIFont
    }

    /// UIKit's installed families differ from macOS. Match local faces using
    /// CoreText traits and never request downloaded fonts for CSS family names.
    private static func installedFont(family: String, size: CGFloat, weight: CGFloat) -> UIFont? {
        let target = systemWeight(weight).rawValue
        let candidates: [(UIFont, CGFloat)] = UIFont.fontNames(forFamilyName: family).prefix(256).compactMap { name in
            guard let font = UIFont(name: name, size: size) else { return nil }
            let traits = CTFontGetSymbolicTraits(font as CTFont)
            let width: CGFloat = traits.intersection([.traitCondensed, .traitExpanded]).isEmpty ? 0 : 100
            let slant: CGFloat = traits.contains(.traitItalic) ? 1000 : 0
            let numeric = (CTFontCopyTraits(font as CTFont) as NSDictionary)[kCTFontWeightTrait] as? NSNumber
            return (font, width + slant + abs(CGFloat(numeric?.doubleValue ?? 0) - target))
        }
        return candidates.min { $0.1 == $1.1 ? $0.0.fontName < $1.0.fontName : $0.1 < $1.1 }?.0
    }
    #endif

    static let weightAxisID: UInt32 = 0x77676874

    static func axisIdentifier(_ tag: String) -> UInt32? {
        let bytes = Array(tag.utf8)
        guard bytes.count == 4, bytes.allSatisfy({ (0x20...0x7e).contains($0) }) else { return nil }
        return bytes.reduce(UInt32(0)) { ($0 << 8) | UInt32($1) }
    }

    static func axes(of font: CTFont) -> [PageFontAxis] {
        let key = FontAxisCacheKey(font)
        if let cached = variationAxes.value(for: key) { return cached }
        let raw = CTFontCopyVariationAxes(font) as? [[CFString: Any]] ?? []
        let axes: [PageFontAxis] = raw.prefix(64).compactMap { axis in
            guard let identifier = axis[kCTFontVariationAxisIdentifierKey] as? NSNumber,
                  let minimum = axis[kCTFontVariationAxisMinimumValueKey] as? NSNumber,
                  let maximum = axis[kCTFontVariationAxisMaximumValueKey] as? NSNumber,
                  let normal = axis[kCTFontVariationAxisDefaultValueKey] as? NSNumber else { return nil }
            let low = CGFloat(minimum.doubleValue), high = CGFloat(maximum.doubleValue), initial = CGFloat(normal.doubleValue)
            guard low.isFinite, high.isFinite, initial.isFinite, low <= high else { return nil }
            return PageFontAxis(identifier: identifier.uint32Value, minimum: low, maximum: high, defaultValue: initial)
        }
        variationAxes.insert(axes, for: key)
        return axes
    }

    /// CoreText exposes variation copying through the font descriptor, rather
    /// than a CTFontCreateCopyWithVariations function. Preserve all resolved run
    /// attributes and clamp only supported axes to their advertised range.
    static func variedFont(_ font: CTFont, weight: CGFloat?, variations: [PageFontVariation] = [],
                           knownAxes: [PageFontAxis]? = nil) -> CTFont {
        let axes = knownAxes ?? Self.axes(of: font)
        guard !axes.isEmpty else { return font }
        var values = (CTFontCopyVariation(font) as? [NSNumber: NSNumber]) ?? [:]
        if let weight, weight.isFinite, let axis = axes.first(where: { $0.identifier == weightAxisID }) {
            let cssWeight = min(1000, max(1, weight))
            // Legacy GX fonts such as Skia advertise a relative wght scale.
            // Keep their default at CSS400 and map each side independently.
            let mapped: CGFloat
            if axis.maximum < 100 && axis.defaultValue < 10 {
                mapped = cssWeight <= 400
                    ? axis.minimum + (axis.defaultValue - axis.minimum) * (cssWeight - 1) / 399
                    : axis.defaultValue + (axis.maximum - axis.defaultValue) * (cssWeight - 400) / 600
            } else { mapped = cssWeight }
            values[NSNumber(value: weightAxisID)] = NSNumber(value: Double(min(axis.maximum, max(axis.minimum, mapped))))
        }
        for variation in variations.prefix(16) {
            guard variation.value.isFinite, let identifier = axisIdentifier(variation.tag),
                  let axis = axes.first(where: { $0.identifier == identifier }) else { continue }
            values[NSNumber(value: identifier)] = NSNumber(value: Double(min(axis.maximum, max(axis.minimum, variation.value))))
        }
        guard !values.isEmpty else { return font }
        let attributes = [kCTFontVariationAttribute: values] as CFDictionary
        let descriptor = CTFontDescriptorCreateCopyWithAttributes(CTFontCopyFontDescriptor(font), attributes)
        let result = CTFontCreateCopyWithAttributes(font, CTFontGetSize(font), nil, descriptor)
        // Spatial copies already carry known metadata and live only for a frame.
        // Do not retain every intermediate weight in the shared face cache.
        if knownAxes == nil { variationAxes.insert(axes, for: FontAxisCacheKey(result)) }
        return result
    }

    private static func interpolate(_ value: CGFloat, anchors: [(CGFloat, CGFloat)]) -> CGFloat {
        if value <= anchors[0].0 { return anchors[0].1 }
        for index in 1..<anchors.count where value <= anchors[index].0 {
            let left = anchors[index - 1], right = anchors[index]
            return left.1 + (right.1 - left.1) * (value - left.0) / (right.0 - left.0)
        }
        return anchors.last!.1
    }
    static func systemWeight(_ value: CGFloat) -> PageFont.Weight {
        PageFont.Weight(rawValue: interpolate(value, anchors: [(100,-0.8),(200,-0.6),(300,-0.4),(400,0),(500,0.23),(600,0.3),(700,0.4),(800,0.56),(900,0.62)]))
    }

    var resolvedAlignment: NSTextAlignment {
        switch align {
        case "left": return .left
        case "right": return .right
        case "center": return .center
        case "justify": return .justified
        case "end": return direction == "rtl" ? .left : .right
        default: return direction == "rtl" ? .right : .left
        }
    }

    var attributes: [NSAttributedString.Key: Any] { attributes(font: font) }

    func attributes(font: PageFont) -> [NSAttributedString.Key: Any] {
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = resolvedAlignment
        paragraph.baseWritingDirection = direction == "rtl" ? .rightToLeft : .leftToRight
        paragraph.lineBreakMode = .byWordWrapping
        if lineHeight > 0 {
            paragraph.minimumLineHeight = lineHeight
            paragraph.maximumLineHeight = lineHeight
        }
        return [.font: font, .paragraphStyle: paragraph]
    }

    func measure(text: String, maxWidth: CGFloat) -> CGSize {
        let font = self.font
        let framesetter = CTFramesetterCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes(font: font)))
        let measured = CTFramesetterSuggestFrameSizeWithConstraints(framesetter, CFRange(location: 0, length: 0), nil,
            CGSize(width: max(1, maxWidth), height: .greatestFiniteMagnitude), nil)
        let minimum = lineHeight >= 0 ? lineHeight : font.ascender - font.descender
        return CGSize(width: ceil(measured.width), height: lineHeight == 0 ? 0 : max(ceil(measured.height), ceil(minimum)))
    }

    /// Baselines use top-left coordinates. Extra CoreText frame height lets ink
    /// overflow short line boxes; the actual ancestor/viewport clip is applied
    /// by the GPU caller. CSS distributes half the leading above and below ink.
    func positionedLines(text: String, size: CGSize, font override: PageFont? = nil) -> [(line: CTLine, baseline: CGPoint)] {
        guard !text.isEmpty, size.width > 0 else { return [] }
        let font = override ?? self.font
        let framesetter = CTFramesetterCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes(font: font)))
        let measured = CTFramesetterSuggestFrameSizeWithConstraints(framesetter, CFRange(location: 0, length: 0), nil,
            CGSize(width: size.width, height: .greatestFiniteMagnitude), nil)
        let frameHeight = max(1, measured.height, size.height) + max(512, self.size * 4)
        let path = CGPath(rect: CGRect(x: 0, y: 0, width: size.width, height: frameHeight), transform: nil)
        let frame = CTFramesetterCreateFrame(framesetter, CFRange(location: 0, length: 0), path, nil)
        let lines = CTFrameGetLines(frame) as! [CTLine]
        var origins = [CGPoint](repeating: .zero, count: lines.count)
        CTFrameGetLineOrigins(frame, CFRange(location: 0, length: 0), &origins)
        return lines.enumerated().map { index, line in
            Self.preloadAxes(in: line)
            var baseline = CGPoint(x: origins[index].x, y: frameHeight - origins[index].y)
            if lineHeight >= 0 {
                var ascent = font.ascender
                var descent = -font.descender
                for run in CTLineGetGlyphRuns(line) as! [CTRun] {
                    var runAscent: CGFloat = 0, runDescent: CGFloat = 0
                    _ = CTRunGetTypographicBounds(run, CFRange(location: 0, length: 0), &runAscent, &runDescent, nil)
                    ascent = max(ascent, runAscent); descent = max(descent, runDescent)
                }
                baseline.y = CGFloat(index) * lineHeight + (lineHeight - ascent - descent) / 2 + ascent
            }
            return (line, baseline)
        }
    }

    /// A single-line editor uses the same resolved alignment. Overflow is
    /// scrolled independently; justified single lines align to their start edge.
    func singleLineOffset(line: CTLine, width: CGFloat) -> CGFloat {
        let lineWidth = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
        guard lineWidth <= width else { return 0 }
        let flush: CGFloat
        switch resolvedAlignment {
        case .right: flush = 1
        case .center: flush = 0.5
        case .justified: flush = direction == "rtl" ? 1 : 0
        default: flush = 0
        }
        return CTLineGetPenOffsetForFlush(line, flush, width)
    }

    #if os(macOS)
    /// CoreText and responder geometry checks; these do not paint native pixels.
    static func runChecks() -> [[String: Any]] {
        var results: [[String: Any]] = []
        func check(_ name: String, _ passed: Bool) { results.append(["name": name, "passed": passed]) }
        preloadDefaultAxes()
        let beforePreloadReplay = fontCacheStatistics["variationAxisEnumerations"]
        preloadDefaultAxes()
        check("font_variation_default_metadata_preloaded", beforePreloadReplay == fontCacheStatistics["variationAxisEnumerations"])
        let bounded = BoundedFontCache<Int, Int>()
        for index in 0..<300 { bounded.insert(index, for: index) }
        check("font_metadata_cache_is_bounded", bounded.count == 256 && bounded.value(for: 0) == nil && bounded.value(for: 299) == 299)
        let fallback = PageTextStyle(size: 18, bold: false, families: ["Mantle Font That Does Not Exist", "monospace"])
        check("css_font_family_installed_fallback", fallback.font.fontName == NSFont.monospacedSystemFont(ofSize: 18, weight: .regular).fontName)
        let named = PageTextStyle(size: 18, bold: true, families: ["Times New Roman", "sans-serif"])
        check("css_font_family_named_bold", named.font.familyName == "Times New Roman" && NSFontManager.shared.traits(of: named.font).contains(.boldFontMask))
        let numericLight = PageTextStyle(size: 32, bold: false, families: ["system-ui"], weight: 150)
        let numericHeavy = PageTextStyle(size: 32, bold: false, families: ["system-ui"], weight: 850)
        let weightAxis = Self.axes(of: numericLight.font as CTFont).first { $0.identifier == weightAxisID }
        let lightValues = CTFontCopyVariation(numericLight.font as CTFont) as? [NSNumber: NSNumber]
        let heavyValues = CTFontCopyVariation(numericHeavy.font as CTFont) as? [NSNumber: NSNumber]
        check("css_variable_weight_axis_discovered", weightAxis != nil)
        check("css_numeric_weight_preserves_continuous_axis", lightValues?[NSNumber(value: weightAxisID)]?.doubleValue == 150
            && heavyValues?[NSNumber(value: weightAxisID)]?.doubleValue == 850 && !CFEqual(numericLight.font, numericHeavy.font))
        let explicit = PageTextStyle(size: 32, bold: false, families: ["system-ui"], weight: 200,
            variations: [PageFontVariation(tag: "wght", value: 725), PageFontVariation(tag: "wdth", value: 9999), PageFontVariation(tag: "bad", value: 1)])
        let explicitValues = CTFontCopyVariation(explicit.font as CTFont) as? [NSNumber: NSNumber]
        let widthAxis = Self.axes(of: explicit.font as CTFont).first { $0.identifier == axisIdentifier("wdth") }
        check("css_explicit_variation_axes_override_and_clamp", explicit.variations.count == 2
            && explicitValues?[NSNumber(value: weightAxisID)]?.doubleValue == 725
            && explicitValues?[NSNumber(value: axisIdentifier("wdth")!)]?.doubleValue == widthAxis.map { Double($0.maximum) })
        let fixedLight = PageTextStyle(size: 24, bold: false, families: ["Helvetica Neue"], weight: 300)
        let fixedHeavy = PageTextStyle(size: 24, bold: false, families: ["Helvetica Neue"], weight: 800)
        check("css_nonvariable_nearest_face_weight", Self.axes(of: fixedLight.font as CTFont).isEmpty
            && fixedLight.font.fontName != fixedHeavy.font.fontName && fixedLight.font.familyName == fixedHeavy.font.familyName)
        let text = "One two three four five six seven eight nine ten eleven twelve"
        let width: CGFloat = 160
        let size = CGSize(width: width, height: 300)
        let left = PageTextStyle(size: 18, bold: false, align: "left").positionedLines(text: text, size: size)
        let center = PageTextStyle(size: 18, bold: false, align: "center").positionedLines(text: text, size: size)
        let right = PageTextStyle(size: 18, bold: false, align: "right").positionedLines(text: text, size: size)
        check("css_wrapped_text_alignment", left.count > 1 && left.count == center.count && left.count == right.count && left.indices.allSatisfy { i in
            let offset = CTLineGetPenOffsetForFlush(left[i].line, 1, width)
            return abs(center[i].baseline.x - offset / 2) < 0.01 && abs(right[i].baseline.x - offset) < 0.01
        })
        let justified = PageTextStyle(size: 18, bold: false, align: "justify").positionedLines(text: text, size: size)
        check("css_justify_leaves_last_line", justified.count > 1
            && abs(CGFloat(CTLineGetTypographicBounds(justified[0].line, nil, nil, nil)) - CTLineGetTrailingWhitespaceWidth(justified[0].line) - width) < 0.5
            && CGFloat(CTLineGetTypographicBounds(justified.last!.line, nil, nil, nil)) < width)
        let fixed = PageTextStyle(size: 18, bold: false, lineHeight: 32)
        let lines = fixed.positionedLines(text: text, size: size)
        check("css_resolved_line_height_measurement", lines.count > 1 && fixed.measure(text: text, maxWidth: width).height == CGFloat(lines.count) * 32
            && zip(lines, lines.dropFirst()).allSatisfy { abs($1.baseline.y - $0.baseline.y - 32) < 0.01 })
        let zero = PageTextStyle(size: 18, bold: false, lineHeight: 0)
        let zeroLines = zero.positionedLines(text: text, size: CGSize(width: width, height: 0))
        check("css_zero_line_height_retains_glyphs", zero.measure(text: text, maxWidth: width).height == 0 && zeroLines.count == left.count
            && zeroLines.allSatisfy { abs($0.baseline.y - zeroLines[0].baseline.y) < 0.01 })
        let rtlStart = PageTextStyle(size: 18, bold: false, align: "start", direction: "rtl")
        let rtlEnd = PageTextStyle(size: 18, bold: false, align: "end", direction: "rtl")
        let rtlText = "مرحبا بالعالم"
        let starts = rtlStart.positionedLines(text: rtlText, size: size)
        let ends = rtlEnd.positionedLines(text: rtlText, size: size)
        check("css_rtl_start_end", starts.count == 1 && ends.count == 1 && starts[0].baseline.x > 0 && abs(ends[0].baseline.x) < 0.01)
        let input = GPUTextInput(frame: CGRect(x: 0, y: 0, width: 200, height: 40))
        defer { input.shutdown() }
        input.style = PageTextStyle(size: 18, bold: false, align: "center")
        input.updateValue("Hello"); input.setSelection(NSRange(location: 0, length: 0))
        let expected = input.textClipRect.minX + input.style!.singleLineOffset(line: input.textLine, width: input.textClipRect.width - 1)
        check("css_input_aligned_caret", abs(input.caretRect.minX - expected) < 0.01)
        input.style = rtlStart; input.updateValue(rtlText); input.setSelection(NSRange(location: 0, length: 0))
        check("css_input_rtl_start_caret", abs(input.caretRect.minX - (input.textClipRect.maxX - 1)) < 0.1)
        input.style = PageTextStyle(size: 18, bold: false, align: "center")
        input.updateValue(String(repeating: "W", count: 100)); input.moveToEndOfLine(nil)
        check("css_input_alignment_overflow_scroll", input.horizontalOffset > 0 && input.caretRect.minX <= input.textClipRect.maxX)
        input.updateValue("Hello"); input.setSelection(NSRange(location: 0, length: 0))
        input.contentInsets = NSEdgeInsets(top: 3, left: 25, bottom: 7, right: 5)
        let insetOffset = input.style!.singleLineOffset(line: input.textLine, width: input.textClipRect.width - 1)
        check("css_input_content_box_alignment", input.textClipRect == CGRect(x: 25, y: 3, width: 170, height: 30)
            && abs(input.caretRect.minX - (25 + insetOffset)) < 0.01)
        return results
    }
    #else
    /// These checks use the fonts installed on the current iOS runtime; they do
    /// not assume macOS family names or prove physical-device presentation.
    static func runChecks() -> [[String: Any]] {
        preloadDefaultAxes()
        let style = PageTextStyle(size: 20, bold: false, families: ["Mantle Missing Font", "system-ui"])
        let samples = ["Latin office q\u{0307}\u{0323}", "مرحبا بالعالم", "東京", "🙂"]
        let measured = samples.map { style.measure(text: $0, maxWidth: 260) }
        let lines = samples.flatMap { style.positionedLines(text: $0, size: CGSize(width: 260, height: 60)) }
        let centered = PageTextStyle(size: 20, bold: false, align: "center")
            .positionedLines(text: "Hello", size: CGSize(width: 260, height: 60))
        let light = PageTextStyle(size: 32, bold: false, weight: 150).font
        let heavy = PageTextStyle(size: 32, bold: false, weight: 850).font
        let hasWeight = axes(of: light as CTFont).contains { $0.identifier == weightAxisID }
        let low = (CTFontCopyVariation(light as CTFont) as? [NSNumber: NSNumber])?[NSNumber(value: weightAxisID)]?.doubleValue
        let high = (CTFontCopyVariation(heavy as CTFont) as? [NSNumber: NSNumber])?[NSNumber(value: weightAxisID)]?.doubleValue
        return [
            ["name": "ios_coretext_multilingual_measurement", "passed": measured.allSatisfy { $0.width.isFinite && $0.height.isFinite && $0.width > 0 && $0.height > 0 }
                && lines.count >= samples.count && lines.allSatisfy { $0.baseline.x.isFinite && $0.baseline.y.isFinite }],
            ["name": "ios_coretext_center_alignment", "passed": centered.count == 1 && centered[0].baseline.x > 0],
            ["name": "ios_font_weight_resolves_installed_faces", "passed": hasWeight ? low == 150 && high == 850 : !CFEqual(light, heavy), "variableWeightAxis": hasWeight],
            ["name": "ios_font_metadata_cache_bounded", "passed": fontCacheStatistics["resolvedFontCacheEntries"]! <= 256 && fontCacheStatistics["variationAxisCacheEntries"]! <= 256],
        ]
    }
    #endif
}
