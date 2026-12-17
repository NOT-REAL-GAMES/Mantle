//! Single-line text editing for the address bar: caret, selection anchor,
//! horizontal scrolling, pointer drag and multi-click selection. Geometry is
//! supplied as caret stops (byte index, x from the text start, CSS pixels)
//! computed by the Linux text system, so hit testing matches painted glyphs.
use std::ops::Range;
use std::time::{Duration, Instant};

/// Longest editable address, in bytes.
pub const MAX_TEXT: usize = 8192;
/// Presses closer together than this (time and distance) count as one
/// multi-click gesture.
pub const MULTI_CLICK_TIME: Duration = Duration::from_millis(500);
pub const MULTI_CLICK_DISTANCE: f32 = 4.0;
/// Pixels kept between the caret and the trailing edge when scrolling.
const CARET_MARGIN: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Separator,
}

fn class(c: char) -> Class {
    if c.is_alphanumeric() {
        Class::Word
    } else if c.is_whitespace() {
        Class::Space
    } else {
        Class::Separator
    }
}

#[derive(Clone, Debug)]
pub struct LineEditor {
    text: String,
    caret: usize,
    anchor: usize,
    /// Horizontal scroll of the text inside its box, CSS pixels.
    pub scroll: f32,
    dragging: bool,
    last_press: Option<(Instant, f32, f32)>,
    clicks: u8,
}

impl LineEditor {
    /// Start editing text with the caret at the end.
    pub fn new(text: &str) -> Self {
        let mut text = text.replace(['\r', '\n'], "");
        if text.len() > MAX_TEXT {
            let mut end = MAX_TEXT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        let end = text.len();
        Self {
            text,
            caret: end,
            anchor: end,
            scroll: 0.0,
            dragging: false,
            last_press: None,
            clicks: 0,
        }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn caret(&self) -> usize {
        self.caret
    }
    pub fn anchor(&self) -> usize {
        self.anchor
    }
    pub fn selection(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }
    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }
    pub fn selected_text(&self) -> Option<&str> {
        self.has_selection().then(|| &self.text[self.selection()])
    }
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    fn set(&mut self, index: usize, extend: bool) {
        self.caret = index.min(self.text.len());
        if !extend {
            self.anchor = self.caret;
        }
    }
    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }
    /// Select [start, end) with the caret at end.
    pub fn select(&mut self, start: usize, end: usize) {
        self.anchor = start.min(self.text.len());
        self.caret = end.min(self.text.len());
    }

    fn previous(&self, index: usize) -> usize {
        self.text[..index]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }
    fn next(&self, index: usize) -> usize {
        self.text[index..]
            .chars()
            .next()
            .map_or(self.text.len(), |c| index + c.len_utf8())
    }
    /// Start of the word left of index (skipping separators first).
    fn word_left(&self, index: usize) -> usize {
        let mut i = index;
        while i > 0 {
            let p = self.previous(i);
            if class(self.text[p..].chars().next().unwrap_or(' ')) == Class::Word {
                break;
            }
            i = p;
        }
        while i > 0 {
            let p = self.previous(i);
            if class(self.text[p..].chars().next().unwrap_or(' ')) != Class::Word {
                break;
            }
            i = p;
        }
        i
    }
    /// End of the word right of index (skipping separators first).
    fn word_right(&self, index: usize) -> usize {
        let mut i = index;
        let len = self.text.len();
        while i < len && class(self.text[i..].chars().next().unwrap_or(' ')) != Class::Word {
            i = self.next(i);
        }
        while i < len && class(self.text[i..].chars().next().unwrap_or(' ')) == Class::Word {
            i = self.next(i);
        }
        i
    }
    /// The run of same-class characters (a word or a URL separator run) at index.
    pub fn segment_at(&self, index: usize) -> Range<usize> {
        if self.text.is_empty() {
            return 0..0;
        }
        let mut probe = index.min(self.text.len());
        if probe == self.text.len() {
            probe = self.previous(probe);
        }
        let kind = class(self.text[probe..].chars().next().unwrap_or(' '));
        let mut start = probe;
        while start > 0 {
            let p = self.previous(start);
            if class(self.text[p..].chars().next().unwrap_or(' ')) != kind {
                break;
            }
            start = p;
        }
        let mut end = probe;
        while end < self.text.len() && class(self.text[end..].chars().next().unwrap_or(' ')) == kind
        {
            end = self.next(end);
        }
        start..end
    }

    pub fn move_left(&mut self, extend: bool, word: bool) {
        if self.has_selection() && !extend && !word {
            let start = self.selection().start;
            self.set(start, false);
            return;
        }
        let target = if word {
            self.word_left(self.caret)
        } else {
            self.previous(self.caret)
        };
        self.set(target, extend);
    }
    pub fn move_right(&mut self, extend: bool, word: bool) {
        if self.has_selection() && !extend && !word {
            let end = self.selection().end;
            self.set(end, false);
            return;
        }
        let target = if word {
            self.word_right(self.caret)
        } else {
            self.next(self.caret)
        };
        self.set(target, extend);
    }
    pub fn home(&mut self, extend: bool) {
        self.set(0, extend);
    }
    pub fn end(&mut self, extend: bool) {
        let len = self.text.len();
        self.set(len, extend);
    }

    fn delete_range(&mut self, range: Range<usize>) -> bool {
        if range.is_empty() {
            return false;
        }
        self.text.replace_range(range.clone(), "");
        self.set(range.start, false);
        true
    }
    pub fn delete_selection(&mut self) -> bool {
        let range = self.selection();
        self.delete_range(range)
    }
    /// Backspace: the selection, else the previous character or word.
    pub fn backspace(&mut self, word: bool) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        let start = if word {
            self.word_left(self.caret)
        } else {
            self.previous(self.caret)
        };
        self.delete_range(start..self.caret)
    }
    /// Delete: the selection, else the next character or word.
    pub fn delete(&mut self, word: bool) -> bool {
        if self.has_selection() {
            return self.delete_selection();
        }
        let end = if word {
            self.word_right(self.caret)
        } else {
            self.next(self.caret)
        };
        self.delete_range(self.caret..end)
    }
    /// Replace the selection with text (line breaks and controls removed).
    /// Returns false when nothing fits.
    pub fn insert(&mut self, text: &str) -> bool {
        let clean: String = text
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        let range = self.selection();
        let room = MAX_TEXT.saturating_sub(self.text.len() - range.len());
        let mut end = clean.len().min(room);
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        if end == 0 && !range.is_empty() {
            self.delete_range(range);
            return true;
        }
        if end == 0 {
            return false;
        }
        self.text.replace_range(range.clone(), &clean[..end]);
        self.set(range.start + end, false);
        true
    }
    /// Remove and return the selection.
    pub fn cut(&mut self) -> Option<String> {
        let selected = self.selected_text()?.to_string();
        self.delete_selection();
        Some(selected)
    }

    /// Pointer press at caret index (from index_at). Returns the click count
    /// of the gesture: 1 places the caret (Shift extends) and starts a drag,
    /// 2 selects the word or separator run, 3 selects everything.
    pub fn press(&mut self, index: usize, x: f32, y: f32, now: Instant, shift: bool) -> u8 {
        let repeated = self.last_press.is_some_and(|(at, px, py)| {
            now.saturating_duration_since(at) <= MULTI_CLICK_TIME
                && (x - px).abs() <= MULTI_CLICK_DISTANCE
                && (y - py).abs() <= MULTI_CLICK_DISTANCE
        });
        self.clicks = if repeated && !shift {
            (self.clicks + 1).min(3)
        } else {
            1
        };
        self.last_press = Some((now, x, y));
        match self.clicks {
            1 => {
                self.set(index, shift);
                self.dragging = true;
            }
            2 => {
                let segment = self.segment_at(index);
                self.select(segment.start, segment.end);
                self.dragging = false;
            }
            _ => {
                self.select_all();
                self.dragging = false;
            }
        }
        self.clicks
    }
    /// Pointer motion with the primary button held: extend from the anchor.
    pub fn drag(&mut self, index: usize) -> bool {
        if !self.dragging {
            return false;
        }
        let before = self.caret;
        self.set(index, true);
        before != self.caret
    }
    pub fn release(&mut self) {
        self.dragging = false;
    }

    /// The caret index nearest to x (CSS pixels from the box's left edge,
    /// before scrolling) among caret stops.
    pub fn index_at(&self, stops: &[(usize, f32)], x: f32) -> usize {
        let x = x + self.scroll;
        let mut best = (self.text.len(), f32::INFINITY);
        for &(index, stop) in stops {
            let distance = (stop - x).abs();
            if distance < best.1 {
                best = (index, distance);
            }
        }
        best.0.min(self.text.len())
    }
    /// x of a caret index from the text start.
    pub fn x_of(stops: &[(usize, f32)], index: usize) -> f32 {
        stops
            .iter()
            .find(|(i, _)| *i >= index)
            .or(stops.last())
            .map_or(0.0, |(_, x)| *x)
    }
    /// Scroll so the caret stays inside a box of the given width.
    pub fn ensure_visible(&mut self, stops: &[(usize, f32)], width: f32) {
        let caret = Self::x_of(stops, self.caret);
        let total = stops.last().map_or(0.0, |(_, x)| *x);
        let width = width.max(1.0);
        if caret - self.scroll > width - CARET_MARGIN {
            self.scroll = caret - width + CARET_MARGIN;
        }
        if caret < self.scroll {
            self.scroll = caret;
        }
        let max = (total - width + CARET_MARGIN).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monospace stops: 8px per character.
    fn stops(text: &str) -> Vec<(usize, f32)> {
        let mut out: Vec<(usize, f32)> = text
            .char_indices()
            .enumerate()
            .map(|(n, (i, _))| (i, n as f32 * 8.0))
            .collect();
        out.push((text.len(), text.chars().count() as f32 * 8.0));
        out
    }

    const URL: &str = "https://example.com/path/to?q=1";

    #[test]
    fn click_places_caret_at_the_nearest_glyph_edge() {
        let mut e = LineEditor::new(URL);
        let s = stops(URL);
        let t = Instant::now();
        // x = 27 is nearest the edge after "htt" (24) not "http" (32).
        let index = e.index_at(&s, 27.0);
        assert_eq!(index, 3);
        assert_eq!(e.press(index, 27.0, 10.0, t, false), 1);
        assert_eq!(e.caret(), 3);
        assert!(!e.has_selection());
        assert_eq!(e.index_at(&s, 29.0), 4);
        assert_eq!(e.index_at(&s, -50.0), 0);
        assert_eq!(e.index_at(&s, 10_000.0), URL.len());
        // Scrolling shifts hit testing.
        e.scroll = 80.0;
        assert_eq!(e.index_at(&s, 0.0), 10);
    }

    #[test]
    fn clicking_while_editing_keeps_typed_text() {
        let mut e = LineEditor::new("example.org");
        e.select_all();
        assert!(e.insert("mantle"));
        assert_eq!(e.text(), "mantle");
        let s = stops(e.text());
        let t = Instant::now();
        let index = e.index_at(&s, 16.0);
        e.press(index, 16.0, 5.0, t, false);
        e.release();
        assert_eq!(e.text(), "mantle");
        assert_eq!(e.caret(), 2);
        assert!(e.insert("X"));
        assert_eq!(e.text(), "maXntle");
    }

    #[test]
    fn shift_click_extends_from_the_anchor() {
        let mut e = LineEditor::new(URL);
        let t = Instant::now();
        e.press(2, 16.0, 0.0, t, false);
        e.release();
        e.press(10, 80.0, 0.0, t + Duration::from_secs(2), true);
        assert_eq!(e.selection(), 2..10);
        assert_eq!(e.selected_text(), Some("tps://ex"));
    }

    #[test]
    fn dragging_selects_between_anchor_and_pointer() {
        let mut e = LineEditor::new(URL);
        let s = stops(URL);
        let t = Instant::now();
        let start = e.index_at(&s, 64.0);
        e.press(start, 64.0, 0.0, t, false);
        assert!(e.is_dragging());
        assert!(e.drag(e.index_at(&s, 152.0)));
        assert_eq!(e.selection(), 8..19);
        assert_eq!(e.selected_text(), Some("example.com"));
        // Dragging back past the anchor selects leftwards.
        e.drag(e.index_at(&s, 40.0));
        assert_eq!(e.selection(), 5..8);
        assert_eq!(e.caret(), 5);
        e.release();
        assert!(!e.drag(0));
        assert_eq!(e.selection(), 5..8);
    }

    #[test]
    fn double_click_selects_a_url_segment_and_triple_selects_all() {
        let mut e = LineEditor::new(URL);
        let s = stops(URL);
        let t = Instant::now();
        let x = 100.0; // inside "example"
        let index = e.index_at(&s, x);
        assert_eq!(e.press(index, x, 3.0, t, false), 1);
        e.release();
        assert_eq!(
            e.press(index, x + 1.0, 3.0, t + Duration::from_millis(200), false),
            2
        );
        assert_eq!(e.selected_text(), Some("example"));
        assert_eq!(
            e.press(index, x, 3.0, t + Duration::from_millis(400), false),
            3
        );
        assert_eq!(e.selection(), 0..URL.len());
        // A slow press starts a new gesture.
        assert_eq!(e.press(index, x, 3.0, t + Duration::from_secs(3), false), 1);
        assert!(!e.has_selection());
        // Far presses also start a new gesture.
        e.press(index, x, 3.0, t + Duration::from_millis(3100), false);
        let far = e.press(0, x + 40.0, 3.0, t + Duration::from_millis(3200), false);
        assert_eq!(far, 1);
        // Double-click on separators selects the separator run.
        let mut e = LineEditor::new(URL);
        e.press(6, 48.0, 0.0, t, false);
        e.press(6, 48.0, 0.0, t + Duration::from_millis(100), false);
        assert_eq!(e.selected_text(), Some("://"));
        // Double-click at the very end selects the last segment.
        let mut e = LineEditor::new(URL);
        let end = URL.len();
        e.press(end, 0.0, 0.0, t, false);
        e.press(end, 0.0, 0.0, t + Duration::from_millis(100), false);
        assert_eq!(e.selected_text(), Some("1"));
    }

    #[test]
    fn arrows_home_end_and_word_jumps() {
        let mut e = LineEditor::new(URL);
        e.home(false);
        assert_eq!(e.caret(), 0);
        e.move_right(true, false);
        e.move_right(true, false);
        assert_eq!(e.selected_text(), Some("ht"));
        // A plain arrow collapses the selection to its edge.
        e.move_left(false, false);
        assert_eq!((e.caret(), e.has_selection()), (0, false));
        e.move_right(false, true);
        assert_eq!(e.caret(), 5, "end of https");
        e.move_right(false, true);
        assert_eq!(e.caret(), 15, "end of example");
        e.move_right(true, true);
        assert_eq!(e.selected_text(), Some(".com"));
        e.move_left(false, true);
        assert_eq!(e.caret(), 16, "start of com");
        e.end(true);
        assert_eq!(e.selected_text(), Some("com/path/to?q=1"));
        e.home(true);
        assert_eq!(e.selection(), 0..16);
        e.end(false);
        assert_eq!((e.caret(), e.has_selection()), (URL.len(), false));
        e.move_left(true, true);
        assert_eq!(e.selected_text(), Some("1"));
    }

    #[test]
    fn backspace_delete_and_word_deletion() {
        let mut e = LineEditor::new("https://exämple.com/a");
        assert!(e.backspace(false));
        assert_eq!(e.text(), "https://exämple.com/");
        assert!(e.backspace(true));
        assert_eq!(e.text(), "https://exämple.");
        e.home(false);
        assert!(e.delete(false));
        assert_eq!(e.text(), "ttps://exämple.");
        assert!(e.delete(true));
        assert_eq!(e.text(), "://exämple.");
        // Multibyte characters delete whole.
        e.select(5, 7);
        assert_eq!(e.selected_text(), Some("ä"));
        assert!(e.backspace(false));
        assert_eq!(e.text(), "://exmple.");
        e.home(false);
        assert!(!e.backspace(false));
        e.end(false);
        assert!(!e.delete(false));
        e.select_all();
        assert!(e.delete(false));
        assert_eq!(e.text(), "");
    }

    #[test]
    fn select_all_typing_cut_and_limits() {
        let mut e = LineEditor::new("old\npage");
        assert_eq!(e.text(), "oldpage");
        e.select_all();
        assert_eq!(e.selection(), 0..7);
        assert!(e.insert("mantle\r\n://fixture"));
        assert_eq!(e.text(), "mantle://fixture");
        e.select(0, 6);
        assert_eq!(e.cut().as_deref(), Some("mantle"));
        assert_eq!(e.text(), "://fixture");
        assert_eq!(e.cut(), None);
        let mut e = LineEditor::new(&"a".repeat(MAX_TEXT));
        assert!(!e.insert("b"));
        e.select(0, 1);
        assert!(e.insert("éé"), "replacement fits only up to the limit");
        assert!(e.text().len() <= MAX_TEXT);
        assert!(e.text().starts_with('a') || e.text().starts_with('é'));
    }

    #[test]
    fn horizontal_scroll_keeps_the_caret_visible() {
        let long = "https://example.com/".repeat(5);
        let mut e = LineEditor::new(&long);
        let s = stops(&long);
        e.ensure_visible(&s, 200.0);
        let total = s.last().unwrap().1;
        assert!((e.scroll - (total - 198.0)).abs() < 0.01, "{}", e.scroll);
        e.home(false);
        e.ensure_visible(&s, 200.0);
        assert_eq!(e.scroll, 0.0);
        let mut short = LineEditor::new("a.b");
        short.ensure_visible(&stops("a.b"), 200.0);
        assert_eq!(short.scroll, 0.0);
    }
}
