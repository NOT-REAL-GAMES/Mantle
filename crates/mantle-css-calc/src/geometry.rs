//! Coordinate spaces share document CSS-pixel coordinates. Relative x/y values
//! are fractions and deliberately remain unclamped outside the reference box.
use crate::{CalcError, HostValue, Type};
use std::{cell::RefCell, collections::BTreeMap};

pub const MAX_GEOMETRY_ELEMENTS: usize = 10_000;
pub const MAX_GEOMETRY_VIEWPORTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelativeRect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}
impl RelativeRect {
    pub fn new(rect: [f32; 4]) -> Result<Self, CalcError> {
        let [left, top, width, height] = rect.map(f64::from);
        let value = Self {
            left,
            top,
            width,
            height,
        };
        value.validate()?;
        Ok(value)
    }
    fn validate(self) -> Result<(), CalcError> {
        if [self.left, self.top, self.width, self.height]
            .into_iter()
            .any(|n| !n.is_finite() || n.abs() > 10_000_000.0)
            || self.width < 0.0
            || self.height < 0.0
        {
            return Err(CalcError::new(
                "relative rectangle exceeds finite coordinate limits",
            ));
        }
        Ok(())
    }
    pub fn sample(self, point: [f64; 2]) -> Result<RelativeValue, CalcError> {
        self.validate()?;
        if self.width == 0.0 || self.height == 0.0 {
            return Err(CalcError::new(
                "relative reference has zero width or height",
            ));
        }
        if point
            .into_iter()
            .any(|n| !n.is_finite() || n.abs() > 10_000_000.0)
        {
            return Err(CalcError::new(
                "relative sample exceeds finite coordinate limits",
            ));
        }
        Ok(RelativeValue {
            x: (point[0] - self.left) / self.width,
            y: (point[1] - self.top) / self.height,
            left: self.left,
            top: self.top,
            width: self.width,
            height: self.height,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RelativeValue {
    pub x: f64,
    pub y: f64,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}
impl RelativeValue {
    pub(crate) fn into_host(self) -> HostValue {
        HostValue::Record(vec![
            ("height".into(), HostValue::Number(self.height)),
            ("left".into(), HostValue::Number(self.left)),
            ("top".into(), HostValue::Number(self.top)),
            ("width".into(), HostValue::Number(self.width)),
            ("x".into(), HostValue::Number(self.x)),
            ("y".into(), HostValue::Number(self.y)),
        ])
    }
    pub fn fields(self) -> [(&'static str, f64); 6] {
        [
            ("height", self.height),
            ("left", self.left),
            ("top", self.top),
            ("width", self.width),
            ("x", self.x),
            ("y", self.y),
        ]
    }
}
pub(crate) fn relative_type() -> Type {
    Type::Record(
        ["height", "left", "top", "width", "x", "y"]
            .into_iter()
            .map(|name| (name.into(), Type::Number))
            .collect(),
    )
}

#[derive(Clone, Debug)]
pub struct RelativeGeometry {
    document: RelativeRect,
    elements: BTreeMap<u64, RelativeRect>,
    identifiers: BTreeMap<String, u64>,
    viewports: BTreeMap<String, RelativeRect>,
}
impl RelativeGeometry {
    pub fn new(document: RelativeRect) -> Result<Self, CalcError> {
        document.validate()?;
        Ok(Self {
            document,
            elements: BTreeMap::new(),
            identifiers: BTreeMap::new(),
            viewports: BTreeMap::new(),
        })
    }
    pub fn insert_element(
        &mut self,
        node: u64,
        identifier: Option<&str>,
        rect: RelativeRect,
    ) -> Result<(), CalcError> {
        rect.validate()?;
        if !self.elements.contains_key(&node) && self.elements.len() >= MAX_GEOMETRY_ELEMENTS {
            return Err(CalcError::new(
                "relative geometry element limit 10000 exceeded",
            ));
        }
        if identifier.is_some_and(|value| value.len() > 4096) {
            return Err(CalcError::new("relative identifier exceeds 4096 bytes"));
        }
        self.elements.insert(node, rect);
        if let Some(identifier) = identifier.filter(|value| !value.is_empty()) {
            if identifier.len() > 4096 {
                return Err(CalcError::new("relative identifier exceeds 4096 bytes"));
            }
            // Duplicate HTML identifiers resolve to the first element in DOM order.
            self.identifiers.entry(identifier.into()).or_insert(node);
        }
        Ok(())
    }
    pub fn insert_viewport(
        &mut self,
        identifier: &str,
        rect: RelativeRect,
    ) -> Result<(), CalcError> {
        rect.validate()?;
        if identifier.is_empty() || identifier.len() > 4096 {
            return Err(CalcError::new(
                "viewport identifier must contain 1..4096 bytes",
            ));
        }
        if !self.viewports.contains_key(identifier)
            && self.viewports.len() >= MAX_GEOMETRY_VIEWPORTS
        {
            return Err(CalcError::new("relative viewport limit 16 exceeded"));
        }
        self.viewports.insert(identifier.into(), rect);
        Ok(())
    }
    pub fn element(&self, node: u64) -> Option<RelativeRect> {
        self.elements.get(&node).copied()
    }
    pub fn dependency(&self, space: &str, target: &str, self_node: u64) -> RelativeDependency {
        RelativeDependency {
            axis: None,
            space: space.into(),
            node: if space == "erel" {
                if target.is_empty() {
                    Some(self_node)
                } else {
                    self.identifiers.get(target).copied()
                }
            } else {
                None
            },
        }
    }
    pub fn reference(
        &self,
        space: &str,
        target: &str,
        self_node: u64,
        viewport: RelativeRect,
    ) -> Result<RelativeRect, CalcError> {
        match space {
            "vrel" if target.is_empty() || target == "current" => {
                viewport.validate()?;
                Ok(viewport)
            }
            "vrel" => self
                .viewports
                .get(target)
                .copied()
                .ok_or_else(|| CalcError::new("unknown relative viewport identifier")),
            "drel" if target.is_empty() => Ok(self.document),
            "drel" => Err(CalcError::new("drel does not accept an identifier")),
            "erel" => {
                let node = if target.is_empty() {
                    self_node
                } else {
                    *self
                        .identifiers
                        .get(target)
                        .ok_or_else(|| CalcError::new("unknown relative element identifier"))?
                };
                self.elements
                    .get(&node)
                    .copied()
                    .ok_or_else(|| CalcError::new("relative element has no current layout box"))
            }
            _ => Err(CalcError::new("unknown relative coordinate space")),
        }
    }
    pub fn sample(
        &self,
        space: &str,
        target: &str,
        self_node: u64,
        viewport: RelativeRect,
        point: [f64; 2],
    ) -> Result<RelativeValue, CalcError> {
        self.reference(space, target, self_node, viewport)?
            .sample(point)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelativeDependency {
    pub space: String,
    pub node: Option<u64>,
    pub axis: Option<String>,
}

#[derive(Clone, Copy)]
pub struct GeometryContext<'a> {
    pub geometry: &'a RelativeGeometry,
    pub viewport: RelativeRect,
    pub self_node: u64,
    pub point: [f64; 2],
    pub time_seconds: f64,
    pub dependencies: Option<&'a RefCell<Vec<RelativeDependency>>>,
}
