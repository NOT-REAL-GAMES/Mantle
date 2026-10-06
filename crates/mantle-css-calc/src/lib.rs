//! Pure CSS calculations compiled to the existing Rustscript compiler and VM.
//! Ordinary CSS arithmetic retains affine percentages until layout knows the
//! containing block. The nonstandard block form supplies bounded computation:
//! `calc({ function f(n: number): number { return n * 2; } return css.px(f(8)); })`.

mod arithmetic;
mod geometry;
pub use geometry::{
    GeometryContext, RelativeDependency, RelativeGeometry, RelativeRect, RelativeValue,
};

use rustscript_compiler::{COMPUTED_RESULT_HOST, CompileLimits, compile_computed_with_defaults};
use rustscript_vm::bytecode::{Constant, HostSignature, Op, Program, Type};
use rustscript_vm::{CompletionId, Host, HostResult, HostValue, Limits, Step, VerifiedProgram, Vm};
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

pub const MAX_SOURCE_BYTES: usize = 8192;
pub const MAX_CACHE_ENTRIES: usize = 64;
pub const MAX_CACHE_BYTES: usize = 512 * 1024;
pub const EVALUATION_FUEL: u64 = 20_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalcContext {
    pub font_size: f64,
    pub root_font_size: f64,
    pub viewport_width: f64,
    pub viewport_height: f64,
}

impl Default for CalcContext {
    fn default() -> Self {
        Self {
            font_size: 16.0,
            root_font_size: 16.0,
            viewport_width: 1024.0,
            viewport_height: 768.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcKind {
    Number,
    Length,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalcValue {
    Number(f64),
    /// Percentage is an affine coefficient: 100% is 1.0.
    Length {
        px: f64,
        percent: f64,
    },
}

impl CalcValue {
    pub fn kind(self) -> CalcKind {
        match self {
            Self::Number(_) => CalcKind::Number,
            Self::Length { .. } => CalcKind::Length,
        }
    }
    fn finite(self) -> Result<Self, CalcError> {
        let finite = match self {
            Self::Number(n) => n.is_finite(),
            Self::Length { px, percent } => px.is_finite() && percent.is_finite(),
        };
        if finite {
            Ok(self)
        } else {
            Err(CalcError::new("calculation produced a non-finite value"))
        }
    }
    fn into_host(self) -> HostValue {
        match self {
            Self::Number(value) => HostValue::Number(value),
            Self::Length { px, percent } => HostValue::Record(vec![
                ("percent".into(), HostValue::Number(percent)),
                ("px".into(), HostValue::Number(px)),
            ]),
        }
    }
    fn from_host(value: &HostValue) -> Result<Self, CalcError> {
        match value {
            HostValue::Number(number) => Self::Number(*number).finite(),
            HostValue::Record(fields) => match fields.as_slice() {
                [
                    (percent_name, HostValue::Number(percent)),
                    (px_name, HostValue::Number(px)),
                ] if percent_name == "percent" && px_name == "px" => Self::Length {
                    px: *px,
                    percent: *percent,
                }
                .finite(),
                _ => Err(CalcError::new(
                    "calculation length must have exactly percent and px numeric fields",
                )),
            },
            _ => Err(CalcError::new(
                "calculation must return a number or CSS length",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalcError {
    pub message: String,
}
impl CalcError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into().chars().take(512).collect(),
        }
    }
}
impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CalcError {}

fn length_type() -> Type {
    Type::Record(vec![
        ("percent".into(), Type::Number),
        ("px".into(), Type::Number),
    ])
}

fn signatures() -> Vec<HostSignature> {
    let mut hosts = Vec::new();
    for unit in [
        "px", "em", "rem", "vw", "vh", "vmin", "vmax", "percent", "inch", "cm", "mm", "q", "pt",
        "pc",
    ] {
        hosts.push(HostSignature {
            name: format!("css.{unit}"),
            params: vec![Type::Number],
            result: length_type(),
            is_async: false,
        });
    }
    for name in ["add", "sub"] {
        hosts.push(HostSignature {
            name: format!("css.{name}"),
            params: vec![length_type(), length_type()],
            result: length_type(),
            is_async: false,
        });
    }
    for name in ["scale", "mul", "div"] {
        hosts.push(HostSignature {
            name: format!("css.{name}"),
            params: vec![length_type(), Type::Number],
            result: length_type(),
            is_async: false,
        });
    }
    // Ordinary scalar CSS division needs a denominator check. This pure helper
    // is also available to programmable bodies; ordinary numeric Rustscript
    // operations otherwise retain their existing language semantics.
    hosts.push(HostSignature {
        name: "css.divide".into(),
        params: vec![Type::Number, Type::Number],
        result: Type::Number,
        is_async: false,
    });
    for name in ["vrel", "drel", "erel"] {
        let params = if name == "drel" {
            vec![]
        } else {
            vec![Type::String]
        };
        hosts.push(HostSignature {
            name: name.into(),
            params,
            result: geometry::relative_type(),
            is_async: false,
        });
        let mut params = vec![Type::Number, Type::String];
        if name != "drel" {
            params.push(Type::String);
        }
        hosts.push(HostSignature {
            name: format!("css.{name}"),
            params,
            result: length_type(),
            is_async: false,
        });
    }
    hosts.push(HostSignature {
        name: "css.random".into(),
        params: vec![Type::Number, Type::Number, Type::Number],
        result: Type::Number,
        is_async: false,
    });
    hosts.push(HostSignature {
        name: "css.time".into(),
        params: vec![],
        result: Type::Number,
        is_async: false,
    });
    hosts
}

pub struct CalcProgram {
    program: VerifiedProgram,
    kind: CalcKind,
    charged_bytes: usize,
    uses_geometry: bool,
    uses_time: bool,
}
impl fmt::Debug for CalcProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CalcProgram")
            .field("kind", &self.kind)
            .field("charged_bytes", &self.charged_bytes)
            .finish()
    }
}

impl CalcProgram {
    pub fn charged_bytes(&self) -> usize {
        self.charged_bytes
    }
    pub fn kind(&self) -> CalcKind {
        self.kind
    }

    pub fn uses_geometry(&self) -> bool {
        self.uses_geometry
    }
    pub fn uses_time(&self) -> bool {
        self.uses_time
    }

    pub fn evaluate(&self, context: CalcContext) -> Result<CalcValue, CalcError> {
        self.evaluate_with_geometry(context, None, EVALUATION_FUEL)
    }

    pub fn evaluate_geometry(
        &self,
        context: CalcContext,
        geometry: GeometryContext<'_>,
        fuel: u64,
    ) -> Result<CalcValue, CalcError> {
        self.evaluate_with_geometry(context, Some(geometry), fuel.min(EVALUATION_FUEL))
    }

    fn evaluate_with_geometry(
        &self,
        context: CalcContext,
        geometry: Option<GeometryContext<'_>>,
        fuel: u64,
    ) -> Result<CalcValue, CalcError> {
        for value in [
            context.font_size,
            context.root_font_size,
            context.viewport_width,
            context.viewport_height,
        ] {
            if !value.is_finite() || !(0.0..=100_000.0).contains(&value) {
                return Err(CalcError::new(
                    "calculation context must contain finite dimensions between 0 and 100000",
                ));
            }
        }
        let mut host = CalcHost {
            context,
            geometry,
            signatures: &self.program.hosts,
            result: None,
        };
        let mut vm = Vm::new_verified(
            &self.program,
            Limits {
                fuel,
                quantum: 1024,
                max_frames: 32,
                max_tasks: 1,
                max_heap_bytes: 128 * 1024,
                max_registers: 4096,
                max_wall_time: Duration::from_millis(50),
            },
        )
        .map_err(|e| CalcError::new(e.to_string()))?;
        loop {
            match vm
                .step(&mut host)
                .map_err(|e| CalcError::new(e.to_string()))?
            {
                Step::Runnable => {}
                Step::Waiting => return Err(CalcError::new("calculation cannot suspend")),
                Step::Finished(_) => break,
            }
        }
        host.result
            .ok_or_else(|| CalcError::new("calculation returned no result"))?
            .finite()
    }
}

struct CacheEntry {
    source: String,
    result: Result<Arc<CalcProgram>, CalcError>,
    charged: usize,
}

/// A document-owned bounded LRU of compiled programs and compile failures.
/// Results are intentionally not cached here: font/viewport context is supplied
/// on every evaluation and the engine owns its per-layout aggregate budget.
#[derive(Default)]
pub struct CalcEvaluator {
    cache: VecDeque<CacheEntry>,
    cache_bytes: usize,
}

impl CalcEvaluator {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cache_entries(&self) -> usize {
        self.cache.len()
    }
    pub fn cache_bytes(&self) -> usize {
        self.cache_bytes
    }
    pub fn evaluate(&mut self, source: &str, context: CalcContext) -> Result<CalcValue, CalcError> {
        self.compile(source)?.evaluate(context)
    }
    pub fn compile(&mut self, source: &str) -> Result<Arc<CalcProgram>, CalcError> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(CalcError::new("calculation source exceeds 8192 bytes"));
        }
        if let Some(index) = self.cache.iter().position(|entry| entry.source == source) {
            let entry = self.cache.remove(index).expect("known cache entry");
            let result = entry.result.clone();
            self.cache.push_back(entry);
            return result;
        }
        let result = compile(source).map(Arc::new);
        let charged = source
            .len()
            .saturating_mul(2)
            .saturating_add(256)
            .saturating_add(match &result {
                Ok(program) => program.charged_bytes,
                Err(error) => error.message.len().saturating_mul(2),
            });
        if charged <= MAX_CACHE_BYTES {
            while self.cache.len() >= MAX_CACHE_ENTRIES
                || self.cache_bytes.saturating_add(charged) > MAX_CACHE_BYTES
            {
                let old = self.cache.pop_front().expect("nonempty bounded cache");
                self.cache_bytes -= old.charged;
            }
            self.cache.push_back(CacheEntry {
                source: source.into(),
                result: result.clone(),
                charged,
            });
            self.cache_bytes += charged;
        }
        result
    }
}

fn compile(source: &str) -> Result<CalcProgram, CalcError> {
    let source = source.trim();
    if source.len() < 6
        || !source
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("calc("))
        || !source.ends_with(')')
    {
        return Err(CalcError::new("expected calc(...)"));
    }
    let contents = source[5..source.len() - 1].trim();
    let body = if contents.starts_with('{') {
        if !contents.ends_with('}') {
            return Err(CalcError::new(
                "calculation block is missing its closing brace",
            ));
        }
        contents[1..contents.len() - 1].to_owned()
    } else {
        format!("return {};", arithmetic::lower(contents)?)
    };
    let program = compile_computed_with_defaults(
        &body,
        signatures(),
        CompileLimits {
            // Lowered unit calls can expand a small CSS expression. This compiler
            // budget bounds that generated input independently of author source.
            max_source_bytes: 64 * 1024,
            max_tokens: 4096,
            max_nesting: 32,
            max_registers: 4096,
            max_instructions: 8192,
            max_functions: 32,
        },
        &["vrel", "erel", "css.vrel", "css.erel"]
            .map(|name| (name.to_string(), vec![Constant::String(String::new())])),
    )
    .map_err(|e| CalcError::new(e.to_string()))?;
    let result = &program.hosts.last().expect("computed capture host").params[0];
    let kind = if result == &Type::Number {
        CalcKind::Number
    } else if result == &length_type() {
        CalcKind::Length
    } else {
        return Err(CalcError::new(
            "calculation must return a number or CSS length",
        ));
    };
    let uses_geometry = program.functions.iter().any(|function| function.code.iter().any(|instruction| {
        matches!(&instruction.op, Op::HostCall { host, .. } if matches!(program.hosts[*host].name.as_str(), "vrel" | "erel" | "drel" | "css.vrel" | "css.erel" | "css.drel"))
    }));
    let uses_time = program.functions.iter().any(|function| function.code.iter().any(|instruction| {
        matches!(&instruction.op, Op::HostCall { host, .. } if program.hosts[*host].name == "css.time")
    }));
    let charged_bytes = program_bytes(&program) + std::mem::size_of::<CalcProgram>() + 128;
    Ok(CalcProgram {
        program: VerifiedProgram::new(program)
            .map_err(|error| CalcError::new(error.to_string()))?,
        kind,
        charged_bytes,
        uses_geometry,
        uses_time,
    })
}

/// Charge every owned allocation's capacity, including recursively duplicated
/// register/result types. Fixed padding per allocation covers allocator/Arc
/// bookkeeping without pretending all record types fit a fixed-size slot.
fn program_bytes(program: &Program) -> usize {
    fn allocation<T>(capacity: usize) -> usize {
        if capacity == 0 {
            0
        } else {
            capacity * std::mem::size_of::<T>() + 64
        }
    }
    fn string(value: &String) -> usize {
        allocation::<u8>(value.capacity())
    }
    fn ty(value: &Type) -> usize {
        match value {
            Type::Array(inner) | Type::Task(inner) => allocation::<Type>(1) + ty(inner),
            Type::Record(fields) => {
                allocation::<(String, Type)>(fields.capacity())
                    + fields
                        .iter()
                        .map(|(name, value)| string(name) + ty(value))
                        .sum::<usize>()
            }
            _ => 0,
        }
    }
    fn op(value: &Op) -> usize {
        match value {
            Op::Constant {
                value: Constant::String(value),
                ..
            } => string(value),
            Op::Call { args, .. } | Op::HostCall { args, .. } => {
                allocation::<usize>(args.capacity())
            }
            Op::Array { items, .. } => allocation::<usize>(items.capacity()),
            Op::Record { fields, .. } => allocation::<usize>(fields.capacity()),
            _ => 0,
        }
    }
    allocation::<rustscript_vm::bytecode::Function>(program.functions.capacity())
        + program
            .functions
            .iter()
            .map(|function| {
                string(&function.name)
                    + ty(&function.result)
                    + allocation::<Type>(function.registers.capacity())
                    + function.registers.iter().map(ty).sum::<usize>()
                    + allocation::<rustscript_vm::bytecode::Instruction>(function.code.capacity())
                    + function
                        .code
                        .iter()
                        .map(|instruction| op(&instruction.op))
                        .sum::<usize>()
            })
            .sum::<usize>()
        + allocation::<HostSignature>(program.hosts.capacity())
        + program
            .hosts
            .iter()
            .map(|host| {
                string(&host.name)
                    + ty(&host.result)
                    + allocation::<Type>(host.params.capacity())
                    + host.params.iter().map(ty).sum::<usize>()
            })
            .sum::<usize>()
}

struct CalcHost<'a> {
    context: CalcContext,
    geometry: Option<GeometryContext<'a>>,
    signatures: &'a [HostSignature],
    result: Option<CalcValue>,
}
impl Host for CalcHost<'_> {
    fn matches_signatures(&self, expected: &[HostSignature]) -> bool {
        self.signatures == expected
    }
    fn signatures(&self) -> Vec<HostSignature> {
        self.signatures.to_vec()
    }
    fn call(
        &mut self,
        signature: &HostSignature,
        args: &[HostValue],
        _: CompletionId,
    ) -> Result<HostResult, String> {
        let result = self
            .call_pure(signature.name.as_str(), args)
            .map_err(|e| e.to_string())?;
        Ok(HostResult::Ready(result))
    }
}
impl CalcHost<'_> {
    fn call_pure(&mut self, name: &str, args: &[HostValue]) -> Result<HostValue, CalcError> {
        if name == COMPUTED_RESULT_HOST {
            if self.result.is_some() {
                return Err(CalcError::new("calculation returned more than once"));
            }
            let [value] = args else {
                return Err(CalcError::new("invalid calculation result"));
            };
            self.result = Some(CalcValue::from_host(value)?);
            return Ok(HostValue::Void);
        }
        let number = |value: &HostValue| -> Result<f64, CalcError> {
            match value {
                HostValue::Number(n) if n.is_finite() => Ok(*n),
                _ => Err(CalcError::new("calculation requires a finite number")),
            }
        };
        let length = |value: &HostValue| -> Result<(f64, f64), CalcError> {
            match CalcValue::from_host(value)? {
                CalcValue::Length { px, percent } => Ok((px, percent)),
                _ => Err(CalcError::new("calculation requires a CSS length")),
            }
        };
        if name == "css.random" {
            let [seed, tick, stop] = args else {
                return Err(CalcError::new("css.random requires seed, tick and stop"));
            };
            let integer = |value: &HostValue| -> Result<u32, CalcError> {
                let value = number(value)?;
                if value.fract() != 0.0 || !(0.0..=f64::from(u32::MAX)).contains(&value) {
                    return Err(CalcError::new(
                        "css.random inputs must be integers from 0 to 4294967295",
                    ));
                }
                Ok(value as u32)
            };
            let mut bits = integer(seed)?
                ^ integer(tick)?.wrapping_mul(0x9e37_79b9)
                ^ integer(stop)?.wrapping_mul(0x85eb_ca6b);
            bits ^= bits >> 16;
            bits = bits.wrapping_mul(0x7feb_352d);
            bits ^= bits >> 15;
            bits = bits.wrapping_mul(0x846c_a68b);
            bits ^= bits >> 16;
            return Ok(HostValue::Number(f64::from(bits) / 4_294_967_296.0));
        }
        if name == "css.time" {
            let time = self
                .geometry
                .ok_or_else(|| CalcError::new("css.time requires an effect sampling context"))?
                .time_seconds;
            if !time.is_finite() || time < 0.0 {
                return Err(CalcError::new("effect time must be finite and nonnegative"));
            }
            return Ok(HostValue::Number(time));
        }
        if matches!(
            name,
            "vrel" | "drel" | "erel" | "css.vrel" | "css.drel" | "css.erel"
        ) {
            let context = self.geometry.ok_or_else(|| {
                CalcError::new("relative calculation requires a finalized reference geometry")
            })?;
            let text = |value: &HostValue| -> Result<String, CalcError> {
                if let HostValue::String(value) = value {
                    Ok(value.clone())
                } else {
                    Err(CalcError::new(
                        "relative identifier and axis must be strings",
                    ))
                }
            };
            if let Some(space) = name.strip_prefix("css.") {
                let (percent, axis, target) = match args {
                    [percent, axis] if space == "drel" => {
                        (number(percent)?, text(axis)?, String::new())
                    }
                    [percent, axis, target] if space != "drel" => {
                        (number(percent)?, text(axis)?, text(target)?)
                    }
                    _ => return Err(CalcError::new("invalid relative length arguments")),
                };
                if let Some(dependencies) = context.dependencies {
                    let mut dependency =
                        context
                            .geometry
                            .dependency(space, &target, context.self_node);
                    dependency.axis = Some(axis.clone());
                    let mut dependencies = dependencies.borrow_mut();
                    if !dependencies.contains(&dependency) {
                        if dependencies.len() >= 64 {
                            return Err(CalcError::new("relative dependency limit 64 exceeded"));
                        }
                        dependencies.push(dependency);
                    }
                }
                let rect = context.geometry.reference(
                    space,
                    &target,
                    context.self_node,
                    context.viewport,
                )?;
                // Even a query for a single axis rejects a degenerate reference.
                rect.sample(context.point)?;
                let dimension = match axis.as_str() {
                    "x" => rect.width,
                    "y" => rect.height,
                    _ => return Err(CalcError::new("relative length axis must be x or y")),
                };
                return CalcValue::Length {
                    px: percent * dimension / 100.0,
                    percent: 0.0,
                }
                .finite()
                .map(CalcValue::into_host);
            }
            let target = match args {
                [] if name == "drel" => String::new(),
                [target] if name != "drel" => text(target)?,
                _ => return Err(CalcError::new("invalid relative coordinate arguments")),
            };
            if let Some(dependencies) = context.dependencies {
                let dependency = context
                    .geometry
                    .dependency(name, &target, context.self_node);
                let mut dependencies = dependencies.borrow_mut();
                if !dependencies.contains(&dependency) {
                    if dependencies.len() >= 64 {
                        return Err(CalcError::new("relative dependency limit 64 exceeded"));
                    }
                    dependencies.push(dependency);
                }
            }
            return context
                .geometry
                .sample(
                    name,
                    &target,
                    context.self_node,
                    context.viewport,
                    context.point,
                )
                .map(RelativeValue::into_host);
        }
        let result = match (name, args) {
            ("css.add" | "css.sub", [left, right]) => {
                let (left_px, left_percent) = length(left)?;
                let (right_px, right_percent) = length(right)?;
                let sign = if name == "css.add" { 1.0 } else { -1.0 };
                CalcValue::Length {
                    px: left_px + sign * right_px,
                    percent: left_percent + sign * right_percent,
                }
            }
            ("css.scale" | "css.mul" | "css.div", [value, scalar]) => {
                let (px, percent) = length(value)?;
                let scalar = number(scalar)?;
                if name == "css.div" && scalar == 0.0 {
                    return Err(CalcError::new("calculation division by zero"));
                }
                let factor = if name == "css.div" {
                    1.0 / scalar
                } else {
                    scalar
                };
                CalcValue::Length {
                    px: px * factor,
                    percent: percent * factor,
                }
            }
            ("css.divide", [left, right]) => {
                let right = number(right)?;
                if right == 0.0 {
                    return Err(CalcError::new("calculation division by zero"));
                }
                CalcValue::Number(number(left)? / right)
            }
            (unit, [value]) => {
                let value = number(value)?;
                let factor = match unit {
                    "css.px" => 1.0,
                    "css.em" => self.context.font_size,
                    "css.rem" => self.context.root_font_size,
                    "css.vw" => self.context.viewport_width / 100.0,
                    "css.vh" => self.context.viewport_height / 100.0,
                    "css.vmin" => {
                        self.context
                            .viewport_width
                            .min(self.context.viewport_height)
                            / 100.0
                    }
                    "css.vmax" => {
                        self.context
                            .viewport_width
                            .max(self.context.viewport_height)
                            / 100.0
                    }
                    "css.inch" => 96.0,
                    "css.cm" => 96.0 / 2.54,
                    "css.mm" => 96.0 / 25.4,
                    "css.q" => 96.0 / 101.6,
                    "css.pt" => 96.0 / 72.0,
                    "css.pc" => 16.0,
                    "css.percent" => {
                        return CalcValue::Length {
                            px: 0.0,
                            percent: value / 100.0,
                        }
                        .finite()
                        .map(CalcValue::into_host);
                    }
                    _ => return Err(CalcError::new("unknown pure calculation host")),
                };
                CalcValue::Length {
                    px: value * factor,
                    percent: 0.0,
                }
            }
            _ => return Err(CalcError::new("invalid pure calculation arguments")),
        };
        result.finite().map(CalcValue::into_host)
    }
}
