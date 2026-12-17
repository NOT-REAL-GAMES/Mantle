//! Number- and BigInt-content integer-indexed exotic objects (ECMA-262 edition 16).
//! A view owns no bytes: its buffer identity is a GC edge. All reads reacquire
//! bounds after observable conversions; no backing borrow crosses a callback.
use super::*;
use binary_data::ViewElement;
#[path = "typed_array_helpers.rs"]
mod helpers;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Element {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float16,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}
impl Element {
    pub const ALL: [Self; 12] = [
        Self::Int8,
        Self::Uint8,
        Self::Uint8Clamped,
        Self::Int16,
        Self::Uint16,
        Self::Int32,
        Self::Uint32,
        Self::Float16,
        Self::Float32,
        Self::Float64,
        Self::BigInt64,
        Self::BigUint64,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Int8 => "Int8Array",
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int16 => "Int16Array",
            Self::Uint16 => "Uint16Array",
            Self::Int32 => "Int32Array",
            Self::Uint32 => "Uint32Array",
            Self::Float16 => "Float16Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
            Self::BigInt64 => "BigInt64Array",
            Self::BigUint64 => "BigUint64Array",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Int8Array" => Self::Int8,
            "Uint8Array" => Self::Uint8,
            "Uint8ClampedArray" => Self::Uint8Clamped,
            "Int16Array" => Self::Int16,
            "Uint16Array" => Self::Uint16,
            "Int32Array" => Self::Int32,
            "Uint32Array" => Self::Uint32,
            "Float16Array" => Self::Float16,
            "Float32Array" => Self::Float32,
            "Float64Array" => Self::Float64,
            "BigInt64Array" => Self::BigInt64,
            "BigUint64Array" => Self::BigUint64,
            _ => return None,
        })
    }
    pub(super) fn codec(self) -> ViewElement {
        match self {
            Self::Int8 => ViewElement::Int8,
            Self::Uint8 | Self::Uint8Clamped => ViewElement::Uint8,
            Self::Int16 => ViewElement::Int16,
            Self::Uint16 => ViewElement::Uint16,
            Self::Int32 => ViewElement::Int32,
            Self::Uint32 => ViewElement::Uint32,
            Self::Float16 => ViewElement::Float16,
            Self::Float32 => ViewElement::Float32,
            Self::Float64 => ViewElement::Float64,
            Self::BigInt64 => ViewElement::BigInt64,
            Self::BigUint64 => ViewElement::BigUint64,
        }
    }
    pub(super) fn read(self, bytes: &[u8]) -> JsValue {
        self.codec()
            .read_value(bytes, cfg!(target_endian = "little"))
    }
    pub(super) fn is_bigint(self) -> bool {
        self.codec().is_bigint()
    }
    pub fn width(self) -> usize {
        self.codec().width()
    }
    fn write(self, value: &JsValue) -> Result<([u8; 8], usize), JsError> {
        if self != Self::Uint8Clamped {
            return self
                .codec()
                .write_value(value, cfg!(target_endian = "little"))
                .ok_or_else(invalid);
        }
        let JsValue::Number(number) = value else {
            return Err(invalid());
        };
        let n = *number;
        let n = if n.is_nan() || n <= 0.0 {
            0.0
        } else if n >= 255.0 {
            255.0
        } else {
            let floor = n.floor();
            let fraction = n - floor;
            if fraction > 0.5 || fraction == 0.5 && !(floor as u16).is_multiple_of(2) {
                floor + 1.0
            } else {
                floor
            }
        };
        Ok(self.codec().write(n, cfg!(target_endian = "little")))
    }
}
// Constructor/prototype pairs precede private helper roots. Keep the layout
// derived from the installed element family, not hardcoded Number-only offsets.
pub(super) const TYPED_HELPER_SLOT: usize = 2 + Element::ALL.len() * 2;
pub(super) const TYPED_ALGORITHM_SLOT: usize = TYPED_HELPER_SLOT + 1;
pub(super) const TYPED_METHOD_SLOT: usize = TYPED_HELPER_SLOT + 2;
pub(super) const TYPED_INTRINSIC_COUNT: usize = TYPED_HELPER_SLOT + 3;

#[derive(Clone, Copy, Debug)]
pub(super) struct TypedView {
    pub buffer: u64,
    pub offset: u64,
    pub length: Option<u64>,
    pub element: Element,
}
fn invalid() -> JsError {
    JsError::Verification("invalid typed-array intrinsic arguments".into())
}
fn range(message: &str) -> Fault {
    JsException::new("RangeError", message).into()
}
fn id(value: &JsValue) -> Result<u64, Fault> {
    match value {
        JsValue::Object(id) => Ok(*id),
        _ => Err(JsException::type_error("receiver is not a typed array").into()),
    }
}
fn index(value: &JsValue) -> Result<u64, Fault> {
    match value {
        JsValue::Number(n)
            if n.is_finite()
                && *n >= 0.0
                && *n <= array_like::MAX_LENGTH as f64
                && n.fract() == 0.0 =>
        {
            Ok(*n as u64)
        }
        _ => Err(invalid().into()),
    }
}

/// Canonical names are at most 25 ASCII units under Number::toString's decimal
/// representation (including signed exponent). Reject longer/non-ASCII names
/// before parsing, rather than copying arbitrary property strings.
pub(super) fn canonical_index(name: &Key) -> Option<f64> {
    let Key::String(units) = name else {
        return None;
    };
    canonical_units(units)
}
pub(super) fn canonical_units(units: &[u16]) -> Option<f64> {
    if units == [45, 48] {
        return Some(-0.0);
    }
    if units.is_empty() || units.len() > 25 || !matches!(units[0], 45 | 48..=57 | 73 | 78) {
        return None;
    }
    let mut bytes = [0u8; 25];
    for (dst, unit) in bytes.iter_mut().zip(units) {
        if *unit > 127 {
            return None;
        }
        *dst = *unit as u8;
    }
    let text = std::str::from_utf8(&bytes[..units.len()]).ok()?;
    let n = match text {
        "NaN" => f64::NAN,
        "Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ => text.parse::<f64>().ok()?,
    };
    (number_string(n) == text).then_some(n)
}

impl JsRuntime {
    pub(super) fn initialize_typed_arrays(&mut self) -> Result<(), JsError> {
        let abstract_ctor = self.builtin("TypedArray")?;
        let JsValue::Object(ctor) = abstract_ctor else {
            return Err(invalid());
        };
        let JsValue::Object(proto) = self.ordinary()? else {
            return Err(invalid());
        };
        self.typed_intrinsics[0] = ctor;
        self.typed_intrinsics[1] = proto;
        self.hidden(ctor, "prototype", JsValue::Object(proto))?;
        self.typed_immutable(ctor, &pkey("prototype"))?;
        self.hidden(proto, "constructor", JsValue::Object(ctor))?;
        for name in ["buffer", "byteLength", "byteOffset", "length"] {
            let getter = self.builtin(&format!("TypedArray.prototype.get {name}"))?;
            self.binary_accessor(proto, pkey(name), getter)?;
        }
        let getter = self.builtin("TypedArray.prototype.get [Symbol.toStringTag]")?;
        self.binary_accessor(
            proto,
            Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            getter,
        )?;
        let getter = self.builtin("TypedArray.get [Symbol.species]")?;
        self.binary_accessor(
            ctor,
            Key::Symbol(JsWellKnownSymbol::Species.symbol()),
            getter,
        )?;
        for element in Element::ALL {
            let JsValue::Object(p) = self.object(ObjectKind::Ordinary, Some(proto))? else {
                return Err(invalid());
            };
            let function = self.builtin(element.name())?;
            let JsValue::Object(c) = function else {
                return Err(invalid());
            };
            self.get_object_mut(c)?.prototype = Some(ctor);
            self.typed_intrinsics[2 + element as usize * 2] = c;
            self.typed_intrinsics[3 + element as usize * 2] = p;
            self.hidden(c, "prototype", JsValue::Object(p))?;
            self.typed_immutable(c, &pkey("prototype"))?;
            self.hidden(p, "constructor", function.clone())?;
            for target in [c, p] {
                self.hidden(
                    target,
                    "BYTES_PER_ELEMENT",
                    JsValue::Number(element.width() as f64),
                )?;
                self.typed_immutable(target, &pkey("BYTES_PER_ELEMENT"))?;
            }
            self.define_global(element.name(), function);
        }
        self.initialize_typed_algorithms()
    }
    fn typed_immutable(&mut self, target: u64, name: &Key) -> Result<(), JsError> {
        let p = self
            .get_object_mut(target)?
            .properties
            .iter_mut()
            .find(|p| p.key == *name)
            .ok_or_else(invalid)?;
        p.writable = false;
        p.enumerable = false;
        p.configurable = false;
        Ok(())
    }
    pub(super) fn typed_view(&self, target: u64) -> Result<Option<TypedView>, JsError> {
        Ok(match self.get_object(target)?.kind {
            ObjectKind::TypedArray(view) => Some(view),
            _ => None,
        })
    }
    pub(super) fn typed_length(&self, view: TypedView) -> Result<Option<u64>, JsError> {
        if view.buffer == 0 {
            return Ok(None);
        }
        let ObjectKind::ArrayBuffer(buffer) = &self.get_object(view.buffer)?.kind else {
            return Err(invalid());
        };
        let Some(len) = buffer.attached_length() else {
            return Ok(None);
        };
        if view.offset > len {
            return Ok(None);
        }
        let available = (len - view.offset) / view.element.width() as u64;
        Ok(match view.length {
            Some(length) if length > available => None,
            Some(length) => Some(length),
            None => Some(available),
        })
    }
    pub(super) fn typed_valid(&self, view: TypedView, n: f64) -> Result<bool, JsError> {
        Ok(n.is_finite()
            && n >= 0.0
            && !(n == 0.0 && n.is_sign_negative())
            && n.fract() == 0.0
            && self
                .typed_length(view)?
                .is_some_and(|length| n < (length as f64)))
    }
    pub(super) fn typed_descriptor(
        &self,
        view: TypedView,
        name: &Key,
        n: f64,
    ) -> Result<Option<Property>, JsError> {
        if !self.typed_valid(view, n)? {
            return Ok(None);
        }
        Ok(Some(Property {
            key: name.clone(),
            value: self.typed_read_value(view, n as u64)?,
            getter: None,
            setter: None,
            accessor: false,
            writable: true,
            enumerable: true,
            configurable: true,
        }))
    }
    pub(super) fn typed_read_value(&self, view: TypedView, index: u64) -> Result<JsValue, JsError> {
        let ObjectKind::ArrayBuffer(buffer) = &self.get_object(view.buffer)?.kind else {
            return Err(invalid());
        };
        let start = view
            .offset
            .checked_add(
                index
                    .checked_mul(view.element.width() as u64)
                    .ok_or_else(invalid)?,
            )
            .ok_or_else(invalid)?;
        let data = buffer
            .read_scalar(start, view.element.width())
            .ok_or_else(invalid)?;
        Ok(view.element.read(&data[..view.element.width()]))
    }
    #[cfg(test)]
    pub(super) fn typed_read(&self, view: TypedView, index: u64) -> Result<f64, JsError> {
        match self.typed_read_value(view, index)? {
            JsValue::Number(number) => Ok(number),
            _ => Err(invalid()),
        }
    }
    #[cfg(test)]
    pub(super) fn typed_write_number(
        &mut self,
        target: u64,
        n: f64,
        value: f64,
    ) -> Result<(), JsError> {
        self.typed_write_value(target, n, &JsValue::Number(value))
    }
    /// The caller has already completed ToNumber/ToBigInt. Recheck live bounds
    /// after those callbacks; conversion may have detached or resized storage.
    pub(super) fn typed_write_value(
        &mut self,
        target: u64,
        n: f64,
        value: &JsValue,
    ) -> Result<(), JsError> {
        let view = self.typed_view(target)?.ok_or_else(invalid)?;
        let (bytes, width) = view.element.write(value)?;
        if !self.typed_valid(view, n)? {
            return Ok(());
        }
        self.charge(width as u64 + 1)?;
        let start = view
            .offset
            .checked_add((n as u64).checked_mul(width as u64).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let ObjectKind::ArrayBuffer(buffer) = &mut self.get_object_mut(view.buffer)?.kind else {
            return Err(invalid());
        };
        buffer
            .write_scalar(start, &bytes[..width])
            .ok_or_else(invalid)?;
        Ok(())
    }
    pub(super) fn typed_numeric(
        &self,
        target: &JsValue,
        name: &Key,
    ) -> Result<Option<(u64, f64)>, JsError> {
        let JsValue::Object(id) = target else {
            return Ok(None);
        };
        Ok(if self.typed_view(*id)?.is_some() {
            canonical_index(name).map(|n| (*id, n))
        } else {
            None
        })
    }
    // An invalid integer-indexed prototype intercepts [[Set]] without touching
    // the receiver or coercing its value. Ordinary own properties stop traversal.
    pub(super) fn typed_set_ignored(
        &mut self,
        mut target: u64,
        name: &Key,
    ) -> Result<bool, JsError> {
        let Some(n) = canonical_index(name) else {
            return Ok(false);
        };
        // Common ordinary chains need only prototype links. Delay property
        // scans until an integer-indexed barrier is actually found; otherwise
        // this compatibility hook would duplicate every ordinary write scan.
        let first = target;
        for _ in 0..128 {
            self.charge(1)?;
            let object = self.get_object(target)?;
            if let ObjectKind::TypedArray(view) = object.kind {
                if self.typed_valid(view, n)? {
                    return Ok(false);
                }
                let mut current = first;
                while current != target {
                    let work = self
                        .get_object(current)?
                        .properties
                        .iter()
                        .fold(1u64, |sum, p| {
                            let units = match (&p.key, name) {
                                (Key::String(a), Key::String(b)) if a.len() == b.len() => {
                                    a.len() as u64
                                }
                                _ => 0,
                            };
                            sum.saturating_add(1 + units)
                        });
                    self.charge(work)?;
                    let object = self.get_object(current)?;
                    if Self::object_own_descriptor(object, name).is_some() {
                        return Ok(false);
                    }
                    current = object.prototype.ok_or_else(invalid)?;
                }
                return Ok(true);
            }
            let Some(parent) = object.prototype else {
                return Ok(false);
            };
            target = parent;
        }
        // The ordinary descriptor walk retains its existing depth rule, and
        // may find an own property before reaching that limit.
        Ok(false)
    }
    pub(super) fn typed_set_call(
        &mut self,
        target: u64,
        n: f64,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let view = self.typed_view(target)?.ok_or_else(invalid)?;
        if view.element.is_bigint() && matches!(&value, JsValue::BigInt(_)) {
            self.typed_write_value(target, n, &value)?;
            return Ok(InvocationResult::Value(JsValue::Object(target)));
        }
        if !view.element.is_bigint() && !is_object(&value) {
            let value = JsValue::Number(self.number_value(&value)?);
            self.typed_write_value(target, n, &value)?;
            return Ok(InvocationResult::Value(JsValue::Object(target)));
        }
        self.typed_helper_call(
            "set",
            JsValue::Object(target),
            vec![JsValue::Number(n), value],
            JsValue::Undefined,
            destination,
            host,
        )
    }
    /// Shared receiver-content conversion for descriptor/Reflect/method paths.
    /// Strings and objects may suspend; no bounds check precedes conversion.
    pub(super) fn typed_convert_call(
        &mut self,
        target: u64,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.typed_view(target)?.ok_or_else(invalid)?;
        self.typed_helper_call(
            "convert",
            JsValue::Object(target),
            vec![value],
            JsValue::Undefined,
            destination,
            host,
        )
    }
    pub(super) fn typed_same_content(
        &self,
        left: TypedView,
        right: TypedView,
    ) -> Result<(), Fault> {
        if left.element.is_bigint() != right.element.is_bigint() {
            return Err(JsException::type_error("typed-array content types differ").into());
        }
        Ok(())
    }
    pub(super) fn typed_create_data(
        &mut self,
        target: JsValue,
        name: &Key,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<Option<InvocationResult>, Fault> {
        // CreateDataPropertyOrThrow on a Proxy runs its defineProperty trap.
        if self.is_proxy(&target) {
            return self
                .proxy_run(
                    "createData",
                    vec![target, name.to_value(), value],
                    destination,
                    host,
                )
                .map(Some);
        }
        let Some((id, n)) = self.typed_numeric(&target, name)? else {
            return Ok(None);
        };
        let view = self.typed_view(id)?.ok_or_else(invalid)?;
        if !self.typed_valid(view, n)? {
            return Err(JsException::type_error("invalid typed-array element definition").into());
        }
        self.typed_set_call(id, n, value, destination, host)
            .map(Some)
    }
    pub(super) fn typed_define_descriptor(
        &mut self,
        target: JsValue,
        name: &Key,
        descriptor: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<Option<InvocationResult>, Fault> {
        let Some(allowed) = self.typed_descriptor_compatible(&target, name, &descriptor, host)?
        else {
            return Ok(None);
        };
        if !allowed {
            return Err(JsException::type_error("invalid typed-array element definition").into());
        }
        if self.has(&descriptor, &pkey("value"), host)? {
            let value = self.get(&descriptor, &pkey("value"), host)?;
            let (id, n) = self.typed_numeric(&target, name)?.ok_or_else(invalid)?;
            return self
                .typed_set_call(id, n, value, destination, host)
                .map(Some);
        }
        Ok(Some(InvocationResult::Value(target)))
    }

    /// Normalized descriptor admission; value conversion occurs only after all
    /// integer-indexed compatibility checks have succeeded.
    pub(super) fn typed_descriptor_compatible(
        &mut self,
        target: &JsValue,
        name: &Key,
        descriptor: &JsValue,
        host: &mut impl JsHost,
    ) -> Result<Option<bool>, Fault> {
        let Some((id, n)) = self.typed_numeric(target, name)? else {
            return Ok(None);
        };
        if !self.typed_valid(self.typed_view(id)?.ok_or_else(invalid)?, n)? {
            return Ok(Some(false));
        }
        for field in ["configurable", "enumerable", "writable"] {
            if self.has(descriptor, &pkey(field), host)?
                && !self.get(descriptor, &pkey(field), host)?.is_truthy()
            {
                return Ok(Some(false));
            }
        }
        if self.has(descriptor, &pkey("get"), host)? || self.has(descriptor, &pkey("set"), host)? {
            return Ok(Some(false));
        }
        Ok(Some(true))
    }
    pub(super) fn typed_integrity(
        &mut self,
        id: u64,
        operation: &str,
    ) -> Result<Option<bool>, Fault> {
        let Some(view) = self.typed_view(id)? else {
            return Ok(None);
        };
        let length = self.typed_length(view)?.unwrap_or(0);
        let extensible = self.get_object(id)?.extensible;
        if matches!(operation, "Object.isFrozen" | "Object.isSealed") && (extensible || length != 0)
        {
            return Ok(Some(false));
        }
        if matches!(
            operation,
            "Object.preventExtensions" | "Object.seal" | "Object.freeze"
        ) {
            if self.buffer(view.buffer)?.max.is_some() {
                return Err(JsException::type_error(
                    "resizable typed arrays cannot prevent extensions",
                )
                .into());
            }
            self.get_object_mut(id)?.extensible = false;
            if operation != "Object.preventExtensions" && length != 0 {
                return Err(JsException::type_error(
                    "typed-array elements cannot be made non-configurable",
                )
                .into());
            }
        }
        Ok(None)
    }
    pub(super) fn new_typed_list(&mut self) -> Result<JsValue, JsError> {
        if self
            .frames
            .last()
            .is_none_or(|frame| frame.typed_list.is_some())
        {
            return Err(invalid());
        }
        let list = self.arguments_new()?;
        let JsValue::Object(id) = list else {
            return Err(invalid());
        };
        // No fallible operation or safepoint lies between allocation and claim.
        self.frames
            .last_mut()
            .expect("validated typed constructor frame")
            .typed_list = Some(id);
        Ok(list)
    }
    pub(super) fn release_typed_list(&mut self, list: u64) {
        if let Err(error) = self.arguments_drop(&JsValue::Object(list)) {
            self.deferred_fault = Some(error);
        }
    }
    pub(super) fn construct_typed_array(
        &mut self,
        element: Element,
        args: Vec<JsValue>,
        target: Option<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let target = target
            .ok_or_else(|| JsException::type_error("typed-array constructor requires new"))?;
        self.typed_helper_call(
            "construct",
            JsValue::Number(element as u8 as f64),
            args,
            target,
            destination,
            host,
        )
    }
    pub(super) fn call_typed_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[typedArray]]" {
            return self.typed_operation(args, destination, host);
        }
        if name == "TypedArray" {
            return Err(JsException::type_error("abstract TypedArray constructor").into());
        }
        if name == "TypedArray.get [Symbol.species]" {
            return Ok(InvocationResult::Value(this));
        }
        let Some(property) = name.strip_prefix("TypedArray.prototype.get ") else {
            return Err(invalid().into());
        };
        let view = match this {
            JsValue::Object(id) => self.typed_view(id)?,
            _ => None,
        };
        if property == "[Symbol.toStringTag]" {
            return Ok(InvocationResult::Value(
                view.map_or(JsValue::Undefined, |v| JsValue::string(v.element.name())),
            ));
        }
        let view = view.ok_or_else(|| JsException::type_error("receiver is not a typed array"))?;
        let length = self.typed_length(view)?.unwrap_or(0);
        let result = match property {
            "buffer" => JsValue::Object(view.buffer),
            "length" => JsValue::Number(length as f64),
            "byteLength" => JsValue::Number((length * view.element.width() as u64) as f64),
            "byteOffset" => JsValue::Number(if self.typed_length(view)?.is_some() {
                view.offset as f64
            } else {
                0.0
            }),
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }
}

#[cfg(test)]
#[path = "typed_array_exotic_tests.rs"]
mod tests;
