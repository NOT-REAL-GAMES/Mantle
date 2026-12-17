//! Nonshared ES2025 ArrayBuffer/DataView storage. Views trace the buffer's heap
//! identity; no byte borrow survives guest conversion, construction, or a yield.
use super::*;
#[path = "binary_numeric.rs"]
mod binary_numeric;
#[path = "binary_helpers.rs"]
mod helpers;
pub(super) use binary_numeric::{ViewElement, round_to_half};

#[derive(Clone, Debug)]
pub(super) struct Buffer {
    // Backing ownership stays in this module. Existing VM tests also inspect
    // this field; production scalar/copy callers use the accessors below.
    pub data: Option<Vec<u8>>,
    pub max: Option<u64>,
    // Private construction state; never returned until initialized.
    pub pending: Option<u64>,
    // Shared backing of a SharedArrayBuffer. `data` is then None, and the
    // buffer can never be detached. `max` is Some for a growable buffer.
    pub shared: Option<std::sync::Arc<shared_cluster::SharedBuffer>>,
}
impl Buffer {
    pub fn length(&self) -> u64 {
        self.attached_length().unwrap_or(0)
    }
    pub(super) fn attached_length(&self) -> Option<u64> {
        if let Some(shared) = &self.shared {
            return Some(shared.byte_length());
        }
        self.data.as_ref().map(|data| data.len() as u64)
    }
    pub(super) fn is_detached(&self) -> bool {
        self.shared.is_none() && self.data.is_none()
    }
    pub fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.data.as_ref().map_or(0, Vec::capacity)
    }

    // These synchronous accessors never lend storage to the caller. Guest
    // coercion, view validation, work admission and yields belong outside them.
    // Keep scalar access distinct from raw byte-copy operations. Shared backing
    // integration must additionally distinguish DataView from typed-array element
    // access for no-tear policy; these methods do not imply Atomics ordering.
    fn byte_range(offset: u64, length: usize) -> Option<std::ops::Range<usize>> {
        let start = usize::try_from(offset).ok()?;
        Some(start..start.checked_add(length)?)
    }
    pub(super) fn read_scalar(&self, offset: u64, width: usize) -> Option<[u8; 8]> {
        if !matches!(width, 1 | 2 | 4 | 8) {
            return None;
        }
        let mut bytes = [0; 8];
        if let Some(shared) = &self.shared {
            // An aligned element lies in one atomic cell and cannot tear.
            shared.read_bytes(offset, &mut bytes[..width]).ok()?;
            return Some(bytes);
        }
        let range = Self::byte_range(offset, width)?;
        let source = self.data.as_ref()?.get(range)?;
        bytes[..width].copy_from_slice(source);
        Some(bytes)
    }
    pub(super) fn write_scalar(&mut self, offset: u64, bytes: &[u8]) -> Option<()> {
        if !matches!(bytes.len(), 1 | 2 | 4 | 8) {
            return None;
        }
        if let Some(shared) = &self.shared {
            return shared.write_bytes(offset, bytes).ok();
        }
        let range = Self::byte_range(offset, bytes.len())?;
        self.data.as_mut()?.get_mut(range)?.copy_from_slice(bytes);
        Some(())
    }
    pub(super) fn read_byte(&self, offset: u64) -> Option<u8> {
        if let Some(shared) = &self.shared {
            let mut byte = [0];
            shared.read_bytes(offset, &mut byte).ok()?;
            return Some(byte[0]);
        }
        self.data
            .as_ref()?
            .get(usize::try_from(offset).ok()?)
            .copied()
    }
    pub(super) fn write_byte(&mut self, offset: u64, byte: u8) -> Option<()> {
        if let Some(shared) = &self.shared {
            return shared.write_bytes(offset, &[byte]).ok();
        }
        *self.data.as_mut()?.get_mut(usize::try_from(offset).ok()?)? = byte;
        Some(())
    }
    /// Copies one admitted native chunk into caller-owned storage. Uninitialized
    /// capacity is never addressable; even an empty copy requires attached data.
    pub(super) fn read_bytes(&self, offset: u64, output: &mut [u8]) -> Option<()> {
        if output.len() > 4096 {
            return None;
        }
        if let Some(shared) = &self.shared {
            return shared.read_bytes(offset, output).ok();
        }
        let range = Self::byte_range(offset, output.len())?;
        output.copy_from_slice(self.data.as_ref()?.get(range)?);
        Some(())
    }
    pub(super) fn write_bytes(&mut self, offset: u64, input: &[u8]) -> Option<()> {
        if input.len() > 4096 {
            return None;
        }
        if let Some(shared) = &self.shared {
            return shared.write_bytes(offset, input).ok();
        }
        let range = Self::byte_range(offset, input.len())?;
        self.data.as_mut()?.get_mut(range)?.copy_from_slice(input);
        Some(())
    }
}
#[derive(Clone, Copy, Debug)]
pub(super) struct View {
    pub buffer: u64,
    pub offset: u64,
    pub length: Option<u64>,
}
const MAX_INDEX: f64 = 9_007_199_254_740_991.0;
const TYPES: [&str; 11] = [
    "Int8",
    "Uint8",
    "Int16",
    "Uint16",
    "Int32",
    "Uint32",
    "Float16",
    "Float32",
    "Float64",
    "BigInt64",
    "BigUint64",
];
fn invalid() -> JsError {
    JsError::Verification("invalid binary data intrinsic arguments".into())
}
fn resource() -> JsError {
    JsError::Resource("binary data storage exhausted".into())
}
fn range(message: &str) -> Fault {
    JsException::new("RangeError", message).into()
}
fn numeric(value: JsValue) -> Result<f64, Fault> {
    if let JsValue::Number(number) = value {
        Ok(number)
    } else {
        Err(invalid().into())
    }
}
fn index(value: JsValue) -> Result<u64, Fault> {
    let number = numeric(value)?;
    if (0.0..=MAX_INDEX).contains(&number) && number.fract() == 0.0 {
        Ok(number as u64)
    } else {
        Err(invalid().into())
    }
}
fn object_id(value: &JsValue) -> Result<u64, Fault> {
    if let JsValue::Object(id) = value {
        Ok(*id)
    } else {
        Err(JsException::type_error("incompatible binary data receiver").into())
    }
}

impl JsRuntime {
    pub(super) fn initialize_binary_data(&mut self) -> Result<(), JsError> {
        let buffer_proto = self.ordinary()?;
        let view_proto = self.ordinary()?;
        let JsValue::Object(bp) = buffer_proto else {
            return Err(invalid());
        };
        let JsValue::Object(vp) = view_proto else {
            return Err(invalid());
        };
        self.buffer_prototype = bp;
        self.view_prototype = vp;
        for (name, proto) in [("ArrayBuffer", bp), ("DataView", vp)] {
            let constructor = self.builtin(name)?;
            let JsValue::Object(id) = constructor else {
                return Err(invalid());
            };
            if name == "ArrayBuffer" {
                self.buffer_constructor = id;
            } else {
                self.view_constructor = id;
            }
            self.hidden(id, "prototype", JsValue::Object(proto))?;
            let descriptor = self
                .get_object_mut(id)?
                .properties
                .iter_mut()
                .find(|p| p.key == key("prototype"))
                .ok_or_else(invalid)?;
            descriptor.writable = false;
            descriptor.configurable = false;
            self.hidden(proto, "constructor", constructor.clone())?;
            self.define_global(name, constructor);
            self.own_set(
                proto,
                Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
                JsValue::string(name),
            )?;
            let tag = self
                .get_object_mut(proto)?
                .properties
                .last_mut()
                .ok_or_else(invalid)?;
            tag.writable = false;
            tag.enumerable = false;
        }
        let species = self.builtin("ArrayBuffer.get [Symbol.species]")?;
        self.binary_accessor(
            self.buffer_constructor,
            Key::Symbol(JsWellKnownSymbol::Species.symbol()),
            species,
        )?;
        self.method(self.buffer_constructor, "isView", "ArrayBuffer.isView")?;
        for name in ["byteLength", "maxByteLength", "resizable", "detached"] {
            let getter = self.builtin(&format!("ArrayBuffer.prototype.get {name}"))?;
            self.binary_accessor(bp, pkey(name), getter)?;
        }
        for name in ["slice", "resize", "transfer", "transferToFixedLength"] {
            self.method(bp, name, &format!("ArrayBuffer.prototype.{name}"))?;
        }
        for name in ["buffer", "byteLength", "byteOffset"] {
            let getter = self.builtin(&format!("DataView.prototype.get {name}"))?;
            self.binary_accessor(vp, pkey(name), getter)?;
        }
        for kind in TYPES {
            for operation in ["get", "set"] {
                let name = format!("{operation}{kind}");
                self.method(vp, &name, &format!("DataView.prototype.{name}"))?;
            }
        }
        Ok(())
    }
    pub(super) fn binary_accessor(
        &mut self,
        target: u64,
        key: Key,
        getter: JsValue,
    ) -> Result<(), JsError> {
        self.define_accessor(target, key.clone(), Some(getter), None)?;
        let property = self
            .get_object_mut(target)?
            .properties
            .iter_mut()
            .find(|p| p.key == key)
            .ok_or_else(invalid)?;
        property.enumerable = false;
        property.configurable = true;
        Ok(())
    }
    /// Creates a callable for trusted test/embedding setup, never a page global.
    /// A supplied second key must equal the ordinary buffer's undefined key.
    pub fn create_array_buffer_detacher(&mut self) -> Result<JsValue, JsError> {
        self.builtin("test262.detachArrayBuffer")
    }
    pub(super) fn buffer(&self, id: u64) -> Result<&Buffer, Fault> {
        match &self.get_object(id)?.kind {
            ObjectKind::ArrayBuffer(buffer) => Ok(buffer),
            _ => Err(JsException::type_error("receiver is not an ArrayBuffer").into()),
        }
    }
    /// An ArrayBuffer, which a SharedArrayBuffer is not.
    fn array_buffer(&self, id: u64) -> Result<&Buffer, Fault> {
        let buffer = self.buffer(id)?;
        if buffer.shared.is_some() {
            return Err(JsException::type_error("receiver is a SharedArrayBuffer").into());
        }
        Ok(buffer)
    }
    pub(super) fn buffer_mut(&mut self, id: u64) -> Result<&mut Buffer, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::ArrayBuffer(buffer) => Ok(buffer),
            _ => Err(invalid()),
        }
    }
    fn view(&self, value: &JsValue) -> Result<View, Fault> {
        let id = object_id(value)?;
        match self.get_object(id)?.kind {
            ObjectKind::DataView(view) => Ok(view),
            _ => Err(JsException::type_error("receiver is not a DataView").into()),
        }
    }
    pub(super) fn attached_length(&self, id: u64) -> Result<u64, Fault> {
        self.buffer(id)?
            .attached_length()
            .ok_or_else(|| JsException::type_error("ArrayBuffer is detached").into())
    }
    fn view_length(&self, view: View) -> Result<u64, Fault> {
        let length = self.attached_length(view.buffer)?;
        if view.offset > length || view.length.is_some_and(|n| n > length - view.offset) {
            return Err(JsException::type_error("DataView is out of bounds").into());
        }
        Ok(view.length.unwrap_or(length - view.offset))
    }
    fn release_buffer_capacity(&mut self, bytes: usize) -> Result<(), JsError> {
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(|| JsError::Internal("buffer capacity accounting underflow".into()))?;
        Ok(())
    }
    pub(super) fn new_buffer(
        &mut self,
        length: u64,
        max: Option<u64>,
        proto: u64,
    ) -> Result<JsValue, Fault> {
        if max.is_some_and(|n| length > n) {
            return Err(range("byteLength exceeds maxByteLength"));
        }
        // The portable backend also targets wasm32 Vec's signed byte indexing.
        // This representation limit is independent of fuel and accounted heap.
        if length > i32::MAX as u64 {
            return Err(range("binary backing block exceeds backend addressability"));
        }
        let value = self.object(
            ObjectKind::ArrayBuffer(Box::new(Buffer {
                data: Some(Vec::new()),
                max,
                pending: Some(length),
                shared: None,
            })),
            Some(proto),
        )?;
        let count = usize::try_from(length).map_err(|_| resource())?;
        // Reject before asking the allocator: an admission attempt is not a
        // live backing block and must not inflate the measured retained peak.
        if self
            .stats
            .owned_heap_bytes
            .checked_add(count)
            .is_none_or(|total| total > self.limits.heap_bytes)
        {
            return Err(JsError::Resource("accounted heap exhausted".into()).into());
        }
        self.charge_bytes(count)?;
        let mut data = Vec::new();
        if data.try_reserve_exact(count).is_err() {
            self.release_buffer_capacity(count)?;
            return Err(resource().into());
        }
        let extra = data.capacity().checked_sub(count).ok_or_else(resource)?;
        if let Err(error) = self.charge_bytes(extra) {
            self.release_buffer_capacity(data.capacity())?;
            return Err(error.into());
        }
        self.buffer_mut(object_id(&value)?)?.data = Some(data);
        Ok(value)
    }
    pub(super) fn fill_buffer_chunk(&mut self, id: u64) -> Result<bool, Fault> {
        let buffer = self.buffer(id)?;
        let Some(pending) = buffer.pending else {
            return Ok(true);
        };
        let initialized = buffer.length();
        if initialized > pending {
            return Err(invalid().into());
        }
        let count = (pending - initialized).min(4096) as usize;
        self.charge(count as u64 + 1)?;
        let buffer = self.buffer_mut(id)?;
        let data = buffer.data.as_mut().ok_or_else(invalid)?;
        let end = data.len().checked_add(count).ok_or_else(resource)?;
        if end > data.capacity() {
            return Err(invalid().into());
        }
        data.extend_from_slice(&[0u8; 4096][..count]);
        if end as u64 == pending {
            // AllocateArrayBuffer step8a follows actual initial allocation.
            if buffer.max.is_some_and(|n| n > i32::MAX as u64) {
                return Err(range(
                    "maximum backing block exceeds backend addressability",
                ));
            }
            buffer.pending = None;
            return Ok(true);
        }
        Ok(false)
    }
    fn detach_buffer(&mut self, id: u64) -> Result<(), Fault> {
        self.buffer(id)?;
        let state = self.buffer_mut(id)?;
        state.pending = None;
        let old = state.data.take();
        if let Some(data) = old {
            self.release_buffer_capacity(data.capacity())?;
        }
        Ok(())
    }
    pub(super) fn claim_binary_scratch(&mut self, value: JsValue) -> ResultValue {
        let id = object_id(&value)?;
        let frame = self.frames.last_mut().ok_or_else(invalid)?;
        if frame.binary_scratch.is_some() {
            return Err(invalid().into());
        }
        frame.binary_scratch = Some(id);
        Ok(value)
    }
    pub(super) fn publish_binary_scratch(&mut self, id: u64) -> Result<(), JsError> {
        let frame = self.frames.last_mut().ok_or_else(invalid)?;
        if frame.binary_scratch != Some(id) {
            return Err(invalid());
        }
        frame.binary_scratch = None;
        Ok(())
    }
    pub(super) fn release_binary_scratch(&mut self, id: u64) {
        // This buffer has never escaped the native helper's owning frame.
        // Clearing it also makes subsequent collection an exact single release.
        if let Err(error) = self.detach_buffer(id) {
            self.deferred_fault = Some(match error {
                Fault::Fatal(error) => error,
                _ => JsError::Internal("missing binary scratch owner".into()),
            });
        }
    }
    /// GetPrototypeFromConstructor's choice between the `prototype` value
    /// read from `target` and the fallback intrinsic of `target`'s realm.
    pub(super) fn binary_prototype(
        &self,
        value: JsValue,
        target: &JsValue,
        fallback: u64,
    ) -> Result<u64, Fault> {
        match value {
            JsValue::Object(id) => {
                self.get_object(id)?;
                Ok(id)
            }
            JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsException::unsupported(
                "native binary data prototypes are not implemented",
            )
            .into()),
            _ => self.fallback_prototype(target, fallback),
        }
    }
    pub(super) fn copy_buffer_chunk(
        &mut self,
        source: u64,
        target: u64,
        start: u64,
        count: u64,
        cursor: u64,
    ) -> Result<u64, Fault> {
        if cursor > count {
            return Err(invalid().into());
        }
        let size = (count - cursor).min(4096) as usize;
        self.charge(size as u64 + 1)?;
        // Preserve the backend-addressability error before storage validation.
        usize::try_from(cursor).map_err(|_| resource())?;
        let start = start.checked_add(cursor).ok_or_else(resource)?;
        usize::try_from(start).map_err(|_| resource())?;
        let mut scratch = [0u8; 4096];
        self.buffer(source)?
            .read_bytes(start, &mut scratch[..size])
            .ok_or_else(invalid)?;
        self.buffer_mut(target)?
            .write_bytes(cursor, &scratch[..size])
            .ok_or_else(invalid)?;
        Ok(cursor + size as u64)
    }

    pub(super) fn call_binary_constructor(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        new_target: Option<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(target) = new_target else {
            return Err(JsException::type_error("binary data constructor requires new").into());
        };
        self.binary_helper_call(name, JsValue::Undefined, args, target, destination, host)
    }
    pub(super) fn call_binary_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |n| args.get(n).cloned().unwrap_or(JsValue::Undefined);
        if name == "[[binaryData]]" {
            return self.binary_operation(args);
        }
        if name == "ArrayBuffer.get [Symbol.species]" {
            return Ok(InvocationResult::Value(this));
        }
        if name == "ArrayBuffer.isView" {
            let value = matches!(arg(0), JsValue::Object(id) if self.get_object(id).is_ok_and(|o|matches!(o.kind,ObjectKind::DataView(_) | ObjectKind::TypedArray(_))));
            return Ok(InvocationResult::Value(JsValue::Boolean(value)));
        }
        if name == "test262.detachArrayBuffer" {
            let id = object_id(&arg(0))?;
            self.array_buffer(id)?;
            if !matches!(arg(1), JsValue::Undefined) {
                return Err(
                    JsException::type_error("ArrayBuffer detach key does not match").into(),
                );
            }
            self.detach_buffer(id)?;
            return Ok(InvocationResult::Value(JsValue::Undefined));
        }
        if let Some(property) = name.strip_prefix("ArrayBuffer.prototype.get ") {
            let buffer = self.array_buffer(object_id(&this)?)?;
            return Ok(InvocationResult::Value(match property {
                "byteLength" => JsValue::Number(buffer.length() as f64),
                "maxByteLength" => JsValue::Number(if buffer.is_detached() {
                    0
                } else {
                    buffer.max.unwrap_or(buffer.length())
                } as f64),
                "resizable" => JsValue::Boolean(buffer.max.is_some()),
                "detached" => JsValue::Boolean(buffer.is_detached()),
                _ => return Err(invalid().into()),
            }));
        }
        if let Some(property) = name.strip_prefix("DataView.prototype.get ") {
            let view = self.view(&this)?;
            return Ok(InvocationResult::Value(match property {
                "buffer" => JsValue::Object(view.buffer),
                "byteLength" => JsValue::Number(self.view_length(view)? as f64),
                "byteOffset" => {
                    self.view_length(view)?;
                    JsValue::Number(view.offset as f64)
                }
                _ => return Err(invalid().into()),
            }));
        }
        self.binary_helper_call(name, this, args, JsValue::Undefined, destination, host)
    }
    fn binary_operation(&mut self, args: Vec<JsValue>) -> Result<InvocationResult, Fault> {
        let arg = |n| args.get(n).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(operation) = arg(0) else {
            return Err(invalid().into());
        };
        let operation = String::from_utf16(&operation).map_err(|_| invalid())?;
        let value = match operation.as_str() {
            "index" => {
                let n = self.number_value(&arg(1))?;
                let n = number_builtins::to_integer_or_infinity(n);
                if !(0.0..=MAX_INDEX).contains(&n) {
                    return Err(range("invalid binary data index"));
                }
                JsValue::Number(n)
            }
            "number" => JsValue::Number(self.number_value(&arg(1))?),
            "integer" => {
                let n = self.number_value(&arg(1))?;
                JsValue::Number(number_builtins::to_integer_or_infinity(n))
            }
            "isObject" => JsValue::Boolean(is_object(&arg(1))),
            "isConstructor" => JsValue::Boolean(self.array_from_is_constructor(arg(1))?),
            "checkMax" => {
                if !matches!(arg(2), JsValue::Undefined) && index(arg(1))? > index(arg(2))? {
                    return Err(range("byteLength exceeds maxByteLength"));
                }
                JsValue::Undefined
            }
            "newBuffer" => {
                let max = if matches!(arg(2), JsValue::Undefined) {
                    None
                } else {
                    Some(index(arg(2))?)
                };
                let proto = self.binary_prototype(arg(3), &arg(4), self.buffer_prototype)?;
                let value = self.new_buffer(index(arg(1))?, max, proto)?;
                self.claim_binary_scratch(value)?
            }
            "brandBuffer" => {
                let id = object_id(&arg(1))?;
                self.buffer(id)?;
                JsValue::Number(self.buffer(id)?.length() as f64)
            }
            "attached" => JsValue::Number(self.attached_length(object_id(&arg(1))?)? as f64),
            "arrayBuffer" => {
                self.array_buffer(object_id(&arg(1))?)?;
                JsValue::Undefined
            }
            "resizeBrand" => {
                if self.buffer(object_id(&arg(1))?)?.max.is_none() {
                    return Err(JsException::type_error("ArrayBuffer is not resizable").into());
                }
                JsValue::Undefined
            }
            "publish" => {
                let id = object_id(&arg(1))?;
                if self.buffer(id)?.pending.is_some() {
                    return Err(invalid().into());
                }
                self.publish_binary_scratch(id)?;
                arg(1)
            }
            "fill" => JsValue::Boolean(self.fill_buffer_chunk(object_id(&arg(1))?)?),
            "copy" => JsValue::Number(self.copy_buffer_chunk(
                object_id(&arg(1))?,
                object_id(&arg(2))?,
                index(arg(3))?,
                index(arg(4))?,
                index(arg(5))?,
            )? as f64),
            "resizeStart" => {
                let id = object_id(&arg(1))?;
                let len = index(arg(2))?;
                self.attached_length(id)?;
                let max = self.buffer(id)?.max.ok_or_else(invalid)?;
                if len > max {
                    return Err(range("new length exceeds maxByteLength"));
                }
                if len == self.buffer(id)?.length() {
                    JsValue::Undefined
                } else {
                    let value = self.new_buffer(len, None, self.buffer_prototype)?;
                    self.claim_binary_scratch(value)?
                }
            }
            "copyLength" => JsValue::Number(
                self.attached_length(object_id(&arg(1))?)?
                    .min(self.attached_length(object_id(&arg(2))?)?) as f64,
            ),
            "resizeCommit" => {
                let original = object_id(&arg(1))?;
                let temporary = object_id(&arg(2))?;
                if original == temporary {
                    return Err(invalid().into());
                }
                self.attached_length(original)?;
                let length = self.attached_length(temporary)?;
                if self.buffer(temporary)?.pending.is_some()
                    || self.buffer(original)?.max.is_none_or(|max| length > max)
                {
                    return Err(invalid().into());
                }
                let replacement = self
                    .buffer_mut(temporary)?
                    .data
                    .take()
                    .ok_or_else(invalid)?;
                let previous = self
                    .buffer_mut(original)?
                    .data
                    .replace(replacement)
                    .ok_or_else(invalid)?;
                self.release_buffer_capacity(previous.capacity())?;
                self.publish_binary_scratch(temporary)?;
                JsValue::Undefined
            }
            "transferStart" => {
                let id = object_id(&arg(1))?;
                let len = index(arg(2))?;
                self.attached_length(id)?;
                let max = if arg(3).is_truthy() {
                    self.buffer(id)?.max
                } else {
                    None
                };
                let value = self.new_buffer(len, max, self.buffer_prototype)?;
                self.claim_binary_scratch(value)?
            }
            "transferCommit" => {
                let source = object_id(&arg(1))?;
                let target = object_id(&arg(2))?;
                if source == target || self.buffer(target)?.pending.is_some() {
                    return Err(invalid().into());
                }
                self.attached_length(source)?;
                self.attached_length(target)?;
                self.detach_buffer(source)?;
                self.publish_binary_scratch(target)?;
                arg(2)
            }
            "viewStart" => {
                let id = object_id(&arg(1))?;
                let offset = index(arg(2))?;
                let len = self.attached_length(id)?;
                if offset > len {
                    return Err(range("DataView offset exceeds buffer length"));
                }
                JsValue::Number(len as f64)
            }
            "viewLength" => {
                let id = object_id(&arg(1))?;
                let offset = index(arg(2))?;
                let old = index(arg(4))?;
                if offset > old {
                    return Err(invalid().into());
                }
                if matches!(arg(3), JsValue::Undefined) {
                    if self.buffer(id)?.max.is_some() {
                        JsValue::Undefined
                    } else {
                        JsValue::Number((old - offset) as f64)
                    }
                } else {
                    let len = index(arg(3))?;
                    if len > old - offset {
                        return Err(range("DataView length exceeds buffer length"));
                    }
                    JsValue::Number(len as f64)
                }
            }
            "newView" => {
                let id = object_id(&arg(1))?;
                let offset = index(arg(2))?;
                let length = if matches!(arg(3), JsValue::Undefined) {
                    None
                } else {
                    Some(index(arg(3))?)
                };
                let proto = self.binary_prototype(arg(4), &arg(5), self.view_prototype)?;
                let current = self.attached_length(id)?;
                if offset > current || length.is_some_and(|n| n > current - offset) {
                    return Err(range("DataView bounds changed during construction"));
                }
                self.object(
                    ObjectKind::DataView(View {
                        buffer: id,
                        offset,
                        length,
                    }),
                    Some(proto),
                )?
            }
            "brandView" => {
                self.view(&arg(1))?;
                JsValue::Undefined
            }
            "clamp" => {
                let len = numeric(arg(1))?;
                let n = numeric(arg(2))?;
                JsValue::Number(if n < 0.0 {
                    (len + n).max(0.0)
                } else {
                    n.min(len)
                })
            }
            "count" => JsValue::Number((numeric(arg(2))? - numeric(arg(1))?).max(0.0)),
            "sliceLength" => {
                let src = object_id(&arg(1))?;
                let dst = object_id(&arg(2))?;
                let first = index(arg(3))?;
                let count = index(arg(4))?;
                self.array_buffer(dst)?;
                let dest_len = self.attached_length(dst)?;
                if src == dst {
                    return Err(
                        JsException::type_error("ArrayBuffer species returned source").into(),
                    );
                }
                if dest_len < count {
                    return Err(
                        JsException::type_error("ArrayBuffer species result is too short").into(),
                    );
                }
                let current = self.attached_length(src)?;
                JsValue::Number(if first < current {
                    count.min(current - first)
                } else {
                    0
                } as f64)
            }
            "get" | "set" => {
                let view = self.view(&arg(1))?;
                let at = index(arg(2))?;
                let kind = index(arg(3))? as usize;
                let element = *ViewElement::ALL.get(kind).ok_or_else(invalid)?;
                let size = element.width();
                let little = arg(4).is_truthy();
                let len = self.view_length(view)?;
                if at > len || size as u64 > len - at {
                    return Err(range("DataView index exceeds view length"));
                }
                let position = view.offset.checked_add(at).ok_or_else(resource)?;
                usize::try_from(position).map_err(|_| resource())?;
                self.charge(size as u64)?;
                if operation == "get" {
                    let bytes = self
                        .buffer(view.buffer)?
                        .read_scalar(position, size)
                        .ok_or_else(invalid)?;
                    element.read_value(&bytes[..size], little)
                } else {
                    let value = arg(5);
                    let (bytes, _) = element.write_value(&value, little).ok_or_else(invalid)?;
                    self.buffer_mut(view.buffer)?
                        .write_scalar(position, &bytes[..size])
                        .ok_or_else(invalid)?;
                    JsValue::Undefined
                }
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }
}

#[cfg(test)]
#[path = "binary_data_tests.rs"]
mod tests;
