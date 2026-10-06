import AppKit
import CoreText

/// One typography contract shared by layout measurement, GPU glyph placement,
/// and nonpainting input responders. All dimensions are logical CSS pixels.
struct PageTextStyle: Hashable {
    let size: CGFloat
    let bold: Bool
    let families: [String]
    let align: String
    let direction: String
    /// -1 is normal; zero is an explicit zero-height CSS line box.
    let lineHeight: CGFloat

    init(size: CGFloat, bold: Bool, families: [String] = [], align: String = "start",
         direction: String = "ltr", lineHeight: CGFloat = -1) {
        self.size = size.isFinite ? min(512, max(1, size)) : 16
        self.bold = bold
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

    var font: NSFont {
        for family in families {
            let resolved: NSFont?
            switch family.lowercased() {
            case "system-ui", "sans-serif":
                resolved = NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular)
            case "serif": resolved = NSFont(name: bold ? "Times-Bold" : "Times-Roman", size: size)
            case "monospace": resolved = NSFont.monospacedSystemFont(ofSize: size, weight: bold ? .bold : .regular)
            default:
                // These queries resolve installed fonts only. No font URL,
                // download request, or page-provided font data is accepted.
                resolved = NSFontManager.shared.font(withFamily: family, traits: bold ? [.boldFontMask] : [], weight: bold ? 9 : 5, size: size)
                    ?? NSFont(name: family, size: size).map { bold ? NSFontManager.shared.convert($0, toHaveTrait: .boldFontMask) : $0 }
            }
            if let resolved { return resolved }
        }
        return NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular)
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

    func attributes(font: NSFont) -> [NSAttributedString.Key: Any] {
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
    func positionedLines(text: String, size: CGSize, font override: NSFont? = nil) -> [(line: CTLine, baseline: CGPoint)] {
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

    /// CoreText and responder geometry checks; these do not paint native pixels.
    static func runChecks() -> [[String: Any]] {
        var results: [[String: Any]] = []
        func check(_ name: String, _ passed: Bool) { results.append(["name": name, "passed": passed]) }
        let fallback = PageTextStyle(size: 18, bold: false, families: ["Mantle Font That Does Not Exist", "monospace"])
        check("css_font_family_installed_fallback", fallback.font.fontName == NSFont.monospacedSystemFont(ofSize: 18, weight: .regular).fontName)
        let named = PageTextStyle(size: 18, bold: true, families: ["Times New Roman", "sans-serif"])
        check("css_font_family_named_bold", named.font.familyName == "Times New Roman" && NSFontManager.shared.traits(of: named.font).contains(.boldFontMask))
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
}
