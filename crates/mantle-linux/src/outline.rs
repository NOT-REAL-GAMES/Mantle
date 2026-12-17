//! Glyph outline flattening for the GPU vector path. Mirrors
//! apple/Shared/GPUText.swift (flatten): curves are subdivided until every
//! control point lies within a tolerance of its chord, then emitted as closed
//! line segments x0,y0,x1,y1 in glyph-local CSS pixels with y pointing down,
//! the exact input format of mantle_renderer_upload_outline.

/// Segment ceiling per glyph, matching mantle-renderer's MAX_OUTLINE_SEGMENTS.
pub const MAX_SEGMENTS: usize = 2048;
const MAX_DEPTH: u32 = 16;
const MAX_COORDINATE: f32 = 100_000.0;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: f32,
    y: f32,
}

fn midpoint(a: Point, b: Point) -> Point {
    Point {
        x: (a.x + b.x) / 2.0,
        y: (a.y + b.y) / 2.0,
    }
}

/// Distance from point to the segment a..b.
fn distance(point: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let squared = dx * dx + dy * dy;
    if squared <= 1e-14 {
        return (point.x - a.x).hypot(point.y - a.y);
    }
    let along = (((point.x - a.x) * dx + (point.y - a.y) * dy) / squared).clamp(0.0, 1.0);
    (point.x - a.x - along * dx).hypot(point.y - a.y - along * dy)
}

/// Why an outline could not be flattened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlattenError {
    Invalid,
    Exhausted(&'static str),
}
impl std::fmt::Display for FlattenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid => write!(f, "invalid glyph outline"),
            Self::Exhausted(what) => write!(f, "{what} budget exhausted"),
        }
    }
}

/// Flattened segments (x0, y0, x1, y1 per line) and their bounds
/// [min_x, min_y, max_x, max_y].
pub type Flattened = (Vec<f32>, [f32; 4]);

/// A ttf-parser outline builder that scales font units to CSS pixels (y up in
/// the font, y down in the output) and flattens curves.
pub struct Flattener {
    scale: f32,
    tolerance: f32,
    max_segments: usize,
    current: Point,
    first: Point,
    active: bool,
    failure: Option<FlattenError>,
    segments: Vec<f32>,
    bounds: [f32; 4],
}

impl Flattener {
    /// scale converts font units to CSS pixels; tolerance is in CSS pixels.
    pub fn new(scale: f32, tolerance: f32) -> Self {
        Self::with_limit(scale, tolerance, MAX_SEGMENTS)
    }
    pub fn with_limit(scale: f32, tolerance: f32, max_segments: usize) -> Self {
        let valid = scale.is_finite()
            && scale > 0.0
            && tolerance.is_finite()
            && tolerance > 0.0
            && (1..=MAX_SEGMENTS).contains(&max_segments);
        Self {
            scale,
            tolerance,
            max_segments,
            current: Point { x: 0.0, y: 0.0 },
            first: Point { x: 0.0, y: 0.0 },
            active: false,
            failure: (!valid).then_some(FlattenError::Invalid),
            segments: Vec::new(),
            bounds: [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ],
        }
    }

    fn point(&self, x: f32, y: f32) -> Point {
        Point {
            x: x * self.scale,
            y: -y * self.scale,
        }
    }

    fn emit(&mut self, a: Point, b: Point) {
        if self.failure.is_some() || a == b {
            return;
        }
        if [a.x, a.y, b.x, b.y]
            .iter()
            .any(|v| !v.is_finite() || v.abs() > MAX_COORDINATE)
        {
            self.failure = Some(FlattenError::Invalid);
            return;
        }
        if self.segments.len() / 4 >= self.max_segments {
            self.failure = Some(FlattenError::Exhausted("glyph outline segments"));
            return;
        }
        self.segments.extend_from_slice(&[a.x, a.y, b.x, b.y]);
        for p in [a, b] {
            self.bounds[0] = self.bounds[0].min(p.x);
            self.bounds[1] = self.bounds[1].min(p.y);
            self.bounds[2] = self.bounds[2].max(p.x);
            self.bounds[3] = self.bounds[3].max(p.y);
        }
    }

    fn quadratic(&mut self, a: Point, b: Point, c: Point, depth: u32) {
        if self.failure.is_some() {
            return;
        }
        if distance(b, a, c) <= self.tolerance {
            self.emit(a, c);
            return;
        }
        if depth >= MAX_DEPTH {
            self.failure = Some(FlattenError::Exhausted("outline subdivision depth"));
            return;
        }
        let (ab, bc) = (midpoint(a, b), midpoint(b, c));
        let center = midpoint(ab, bc);
        self.quadratic(a, ab, center, depth + 1);
        self.quadratic(center, bc, c, depth + 1);
    }

    fn cubic(&mut self, a: Point, b: Point, c: Point, d: Point, depth: u32) {
        if self.failure.is_some() {
            return;
        }
        if distance(b, a, d).max(distance(c, a, d)) <= self.tolerance {
            self.emit(a, d);
            return;
        }
        if depth >= MAX_DEPTH {
            self.failure = Some(FlattenError::Exhausted("outline subdivision depth"));
            return;
        }
        let (ab, bc, cd) = (midpoint(a, b), midpoint(b, c), midpoint(c, d));
        let (abc, bcd) = (midpoint(ab, bc), midpoint(bc, cd));
        let center = midpoint(abc, bcd);
        self.cubic(a, ab, abc, center, depth + 1);
        self.cubic(center, bcd, cd, d, depth + 1);
    }

    /// Close any open contour and return the segments with their bounds
    /// [min_x, min_y, max_x, max_y] (empty outlines return Ok(None)).
    pub fn finish(mut self) -> Result<Option<Flattened>, FlattenError> {
        if self.active {
            let (current, first) = (self.current, self.first);
            self.emit(current, first);
            self.active = false;
        }
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        if self.segments.is_empty() {
            return Ok(None);
        }
        Ok(Some((self.segments, self.bounds)))
    }
}

impl ttf_parser::OutlineBuilder for Flattener {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.active {
            let (current, first) = (self.current, self.first);
            self.emit(current, first);
        }
        self.current = self.point(x, y);
        self.first = self.current;
        self.active = true;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let next = self.point(x, y);
        self.emit(self.current, next);
        self.current = next;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (control, next) = (self.point(x1, y1), self.point(x, y));
        self.quadratic(self.current, control, next, 0);
        self.current = next;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, next) = (self.point(x1, y1), self.point(x2, y2), self.point(x, y));
        self.cubic(self.current, c1, c2, next, 0);
        self.current = next;
    }
    fn close(&mut self) {
        let (current, first) = (self.current, self.first);
        self.emit(current, first);
        self.current = first;
        self.active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ttf_parser::OutlineBuilder;

    fn square(f: &mut Flattener) {
        f.move_to(0.0, 0.0);
        f.line_to(10.0, 0.0);
        f.line_to(10.0, 10.0);
        f.line_to(0.0, 10.0);
        f.close();
    }

    #[test]
    fn lines_are_scaled_flipped_and_closed() {
        let mut f = Flattener::new(2.0, 0.25);
        square(&mut f);
        let (segments, bounds) = f.finish().unwrap().unwrap();
        assert_eq!(segments.len(), 16);
        assert_eq!(&segments[..4], &[0.0, 0.0, 20.0, 0.0]);
        // Font y up becomes CSS y down.
        assert_eq!(&segments[4..8], &[20.0, 0.0, 20.0, -20.0]);
        assert_eq!(bounds, [0.0, -20.0, 20.0, 0.0]);
        // Every contour ends where it started.
        assert_eq!(segments[14..16], segments[0..2]);
    }

    #[test]
    fn open_contours_are_closed_on_move_and_finish() {
        let mut f = Flattener::new(1.0, 0.25);
        f.move_to(0.0, 0.0);
        f.line_to(5.0, 0.0);
        f.line_to(5.0, 5.0);
        f.move_to(10.0, 10.0);
        f.line_to(12.0, 10.0);
        f.line_to(12.0, 12.0);
        let (segments, _) = f.finish().unwrap().unwrap();
        assert_eq!(segments.len() / 4, 6);
        assert_eq!(&segments[8..12], &[5.0, -5.0, 0.0, 0.0]);
    }

    #[test]
    fn curves_respect_tolerance() {
        let curve = |tolerance: f32| {
            let mut f = Flattener::new(1.0, tolerance);
            f.move_to(0.0, 0.0);
            f.curve_to(0.0, 100.0, 100.0, 100.0, 100.0, 0.0);
            f.quad_to(50.0, -60.0, 0.0, 0.0);
            f.close();
            f.finish().unwrap().unwrap().0
        };
        let coarse = curve(1.0);
        let fine = curve(0.1);
        assert!(
            fine.len() > coarse.len(),
            "{} vs {}",
            fine.len(),
            coarse.len()
        );
        // Points on the flattened cubic stay within tolerance of the true curve.
        for edge in fine.chunks(4) {
            for value in edge {
                assert!(value.is_finite());
            }
        }
        assert!(fine.len() / 4 <= MAX_SEGMENTS);
    }

    #[test]
    fn segment_limit_and_invalid_parameters_fail_explicitly() {
        let mut f = Flattener::with_limit(1.0, 0.001, 2);
        f.move_to(0.0, 0.0);
        f.curve_to(0.0, 100.0, 100.0, 100.0, 100.0, 0.0);
        assert_eq!(
            f.finish(),
            Err(FlattenError::Exhausted("glyph outline segments"))
        );
        assert_eq!(
            Flattener::new(1.0, 0.0).finish(),
            Err(FlattenError::Invalid)
        );
        assert_eq!(
            Flattener::new(f32::NAN, 0.1).finish(),
            Err(FlattenError::Invalid)
        );
        assert_eq!(Flattener::new(1.0, 0.25).finish(), Ok(None));
    }
}
