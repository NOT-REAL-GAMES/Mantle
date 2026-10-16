//! Number and BigInt typed-array algorithms. Observable operations run in verified helper
//! frames. Private dense scratch has one frame owner and is released on every
//! return/unwind/cancellation path; byte loops perform bounded work per call.
use super::*;
use number_builtins::to_integer_or_infinity as integer;
use typed_arrays::TypedView;
#[cfg(test)]
#[path = "bigint_binary_tests.rs"]
mod bigint_tests;
#[path = "typed_array_method_code.rs"]
mod code;
#[cfg(test)]
#[path = "typed_array_method_tests.rs"]
mod tests;

#[derive(Clone, Debug, Default)]
pub(super) struct TypedMethodScratch {
    values: Vec<JsValue>,
    merge: Vec<JsValue>,
    bytes: Vec<u8>,
    output: Vec<u16>,
    payload_bytes: usize,
}
impl TypedMethodScratch {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        for value in self.values.iter().chain(&self.merge) {
            pending.value(value);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + (self.values.capacity() + self.merge.capacity()) * std::mem::size_of::<JsValue>()
            + self.bytes.capacity()
            + self.output.capacity() * 2
            + self.payload_bytes
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid typed-array method intrinsic".into())
}
fn storage() -> JsError {
    JsError::Resource("typed-array method scratch exhausted".into())
}
fn range(message: &str) -> Fault {
    JsException::new("RangeError", message).into()
}
fn number(value: &JsValue) -> Result<f64, JsError> {
    match value {
        JsValue::Number(n) => Ok(*n),
        _ => Err(invalid()),
    }
}
fn index(value: &JsValue) -> Result<usize, JsError> {
    let n = number(value)?;
    if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n <= usize::MAX as f64 {
        Ok(n as usize)
    } else {
        Err(invalid())
    }
}
fn oid(value: &JsValue) -> Result<u64, JsError> {
    match value {
        JsValue::Object(id) => Ok(*id),
        _ => Err(invalid()),
    }
}
fn relative(n: f64, len: f64) -> f64 {
    let n = integer(n);
    if n < 0.0 {
        (len + n).max(0.0)
    } else {
        n.min(len)
    }
}
fn payload(value: &JsValue) -> usize {
    value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>())
}

impl JsRuntime {
    pub(super) fn call_typed_method(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let method = name
            .strip_prefix("TypedArray.prototype.")
            .ok_or_else(invalid)?;
        let first = args.first().cloned().unwrap_or(JsValue::Undefined);
        if matches!(method, "sort" | "toSorted")
            && !matches!(first, JsValue::Undefined)
            && !self.is_callable(&first)
        {
            return Err(JsException::type_error("typed-array comparator is not callable").into());
        }
        let length = if matches!(method, "set" | "subarray") {
            let view = self.method_view(&this)?;
            self.typed_length(view)?.unwrap_or(0)
        } else {
            self.typed_validate(&this)?.2
        };
        let helper = self.typed_method_helper(method)?;
        let intrinsic = self.typed_methods_intrinsic()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                this,
                first,
                args.get(1).cloned().unwrap_or(JsValue::Undefined),
                args.get(2).cloned().unwrap_or(JsValue::Undefined),
                JsValue::Number(args.len() as f64),
                intrinsic,
                JsValue::Number(length as f64),
            ],
            destination,
            false,
            host,
        )
    }
    fn method_view(&self, value: &JsValue) -> Result<TypedView, Fault> {
        let JsValue::Object(id) = value else {
            return Err(JsException::type_error("receiver is not a typed array").into());
        };
        self.typed_view(*id)?
            .ok_or_else(|| JsException::type_error("receiver is not a typed array").into())
    }
    fn method_scratch(&self, value: &JsValue) -> Result<&TypedMethodScratch, JsError> {
        match &self.get_object(oid(value)?)?.kind {
            ObjectKind::TypedMethodScratch(s) => Ok(s),
            _ => Err(invalid()),
        }
    }
    fn method_scratch_mut(&mut self, value: &JsValue) -> Result<&mut TypedMethodScratch, JsError> {
        match &mut self.get_object_mut(oid(value)?)?.kind {
            ObjectKind::TypedMethodScratch(s) => Ok(s),
            _ => Err(invalid()),
        }
    }
    fn method_scratch_new(&mut self) -> Result<JsValue, JsError> {
        if self
            .frames
            .last()
            .is_none_or(|f| f.typed_method_scratch.is_some())
        {
            return Err(invalid());
        }
        let value = self.object(ObjectKind::TypedMethodScratch(Box::default()), None)?;
        let id = oid(&value)?;
        self.frames
            .last_mut()
            .expect("validated method frame")
            .typed_method_scratch = Some(id);
        Ok(value)
    }
    pub(super) fn release_typed_method_scratch(&mut self, id: u64) {
        let released = match self.method_scratch_mut(&JsValue::Object(id)) {
            Ok(s) => {
                let n = s.heap_bytes() - std::mem::size_of::<TypedMethodScratch>();
                *s = TypedMethodScratch::default();
                n
            }
            Err(error) => {
                self.deferred_fault = Some(error);
                return;
            }
        };
        match self.stats.owned_heap_bytes.checked_sub(released) {
            Some(n) => self.stats.owned_heap_bytes = n,
            None => {
                self.deferred_fault = Some(JsError::Internal(
                    "typed-array scratch ownership underflow".into(),
                ))
            }
        }
    }
    fn method_admit(&mut self, bytes: usize) -> Result<(), JsError> {
        if self
            .stats
            .owned_heap_bytes
            .checked_add(bytes)
            .is_none_or(|n| n > self.limits.heap_bytes)
        {
            return Err(JsError::Resource("accounted heap exhausted".into()));
        }
        self.charge_bytes(bytes)
    }
    fn method_release_bytes(&mut self, bytes: usize) -> Result<(), JsError> {
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(|| JsError::Internal("typed-array method admission underflow".into()))?;
        Ok(())
    }
    fn method_store(
        &mut self,
        state: &JsValue,
        which: bool,
        at: usize,
        value: JsValue,
    ) -> Result<(), JsError> {
        let s = self.method_scratch(state)?;
        let values = if which { &s.merge } else { &s.values };
        if at > values.len() {
            return Err(invalid());
        }
        let (length, capacity) = (values.len(), values.capacity());
        let old_payload = values.get(at).map_or(0, payload);
        let new_payload = payload(&value);
        self.charge(1)?;
        if length == capacity && at == length {
            let next = capacity.checked_mul(2).ok_or_else(storage)?.max(4);
            let unit = std::mem::size_of::<JsValue>();
            self.charge(length as u64)?;
            self.method_admit(next.checked_mul(unit).ok_or_else(storage)?)?;
            let s = self.method_scratch_mut(state)?;
            let values = if which { &mut s.merge } else { &mut s.values };
            if values.try_reserve_exact(next - length).is_err() {
                self.method_release_bytes(next * unit)?;
                return Err(storage());
            }
            let actual = values.capacity();
            self.method_release_bytes(capacity * unit)?;
            if actual > next {
                self.charge_bytes((actual - next) * unit)?;
            }
        }
        if new_payload > old_payload {
            self.method_admit(new_payload - old_payload)?;
        } else {
            self.method_release_bytes(old_payload - new_payload)?;
        }
        let s = self.method_scratch_mut(state)?;
        s.payload_bytes = s
            .payload_bytes
            .checked_sub(old_payload)
            .and_then(|n| n.checked_add(new_payload))
            .ok_or_else(storage)?;
        let values = if which { &mut s.merge } else { &mut s.values };
        if at == length {
            values.push(value);
        } else {
            values[at] = value;
        }
        Ok(())
    }
    fn method_read(&self, state: &JsValue, which: bool, at: usize) -> Result<JsValue, JsError> {
        let s = self.method_scratch(state)?;
        (if which { &s.merge } else { &s.values })
            .get(at)
            .cloned()
            .ok_or_else(invalid)
    }
    fn method_append_text(
        &mut self,
        state: &JsValue,
        text: &JsValue,
        offset: usize,
    ) -> Result<usize, JsError> {
        let JsValue::String(text) = text else {
            return Err(invalid());
        };
        if offset > text.len() {
            return Err(invalid());
        }
        let end = offset.saturating_add(2048).min(text.len());
        let s = self.method_scratch(state)?;
        let (len, cap) = (s.output.len(), s.output.capacity());
        let needed = len.checked_add(end - offset).ok_or_else(storage)?;
        self.charge_category((end - offset) as u64, ChargeKind::String)?;
        if needed > cap {
            let next = cap.checked_mul(2).ok_or_else(storage)?.max(needed);
            self.charge_category(len as u64, ChargeKind::String)?;
            self.method_admit(next.checked_mul(2).ok_or_else(storage)?)?;
            if self
                .method_scratch_mut(state)?
                .output
                .try_reserve_exact(next - len)
                .is_err()
            {
                self.method_release_bytes(next * 2)?;
                return Err(storage());
            }
            let actual = self.method_scratch(state)?.output.capacity();
            self.method_release_bytes(cap * 2)?;
            if actual > next {
                self.charge_bytes((actual - next) * 2)?;
            }
        }
        self.method_scratch_mut(state)?
            .output
            .extend_from_slice(&text[offset..end]);
        Ok(end)
    }
    fn method_finish_text(&mut self, state: &JsValue) -> Result<JsValue, JsError> {
        let s = self.method_scratch(state)?;
        let bytes = s
            .output
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(2 * std::mem::size_of::<usize>()))
            .ok_or_else(storage)?;
        self.charge_category(
            self.method_scratch(state)?.output.len() as u64,
            ChargeKind::String,
        )?;
        self.method_admit(bytes)?;
        let output = std::mem::take(&mut self.method_scratch_mut(state)?.output);
        let old_bytes = output.capacity() * 2;
        let value = JsValue::utf16(output);
        self.method_release_bytes(old_bytes)?;
        Ok(value)
    }
    pub(super) fn call_typed_method_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(op) = arg(0) else {
            return Err(invalid().into());
        };
        let op = String::from_utf16(&op).map_err(|_| invalid())?;
        let value = match op.as_str() {
            "callable" => {
                if !self.is_callable(&arg(1)) {
                    return Err(
                        JsException::type_error("typed-array callback is not callable").into(),
                    );
                }
                JsValue::Undefined
            }
            "convert" => return self.typed_convert_call(oid(&arg(1))?, arg(2), destination, host),
            "sameContent" => {
                self.typed_same_content(self.method_view(&arg(1))?, self.method_view(&arg(2))?)?;
                JsValue::Undefined
            }
            "validate" => JsValue::Number(self.typed_validate(&arg(1))?.2 as f64),
            "integer" => JsValue::Number(integer(number(&arg(1))?)),
            "length" => JsValue::Number(array_like::to_length(number(&arg(1))?) as f64),
            "relative" => JsValue::Number(relative(number(&arg(1))?, number(&arg(2))?)),
            "min" => JsValue::Number(number(&arg(1))?.min(number(&arg(2))?)),
            "positive" => JsValue::Number(number(&arg(1))?.max(0.0)),
            "index" => {
                let n = number(&arg(1))?;
                let len = number(&arg(2))?;
                JsValue::Number(if n < 0.0 { len + n } else { n })
            }
            "checkIndex" => {
                let view = self.method_view(&arg(1))?;
                if !self.typed_valid(view, number(&arg(2))?)? {
                    return Err(range("typed-array index is out of bounds"));
                }
                JsValue::Undefined
            }
            "negativeOffset" => {
                if number(&arg(1))? < 0.0 {
                    return Err(range("typed-array offset is negative"));
                }
                JsValue::Undefined
            }
            "growth" => {
                if number(&arg(1))? > number(&arg(3))? - number(&arg(2))? {
                    return Err(range("typed-array source exceeds target length"));
                }
                JsValue::Undefined
            }
            "typed" => JsValue::Boolean(
                matches!(arg(1), JsValue::Object(id) if self.typed_view(id)?.is_some()),
            ),
            "object" => {
                if matches!(arg(1), JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error("source is null or undefined").into());
                }
                self.box_value(arg(1))?
            }
            "species" => return self.typed_species_create(arg(1), vec![arg(2)], destination, host),
            "sameType" => {
                return self.typed_same_type_create(arg(1), vec![arg(2)], destination, host);
            }
            "subarray" => {
                let view = self.method_view(&arg(1))?;
                let offset = view.offset + index(&arg(2))? as u64 * view.element.width() as u64;
                let mut inputs = vec![JsValue::Object(view.buffer), JsValue::Number(offset as f64)];
                if !matches!(arg(3), JsValue::Undefined) {
                    inputs.push(arg(3));
                }
                return self.typed_species_create(arg(1), inputs, destination, host);
            }
            "auto" => JsValue::Boolean(self.method_view(&arg(1))?.length.is_none()),
            "sameElement" => JsValue::Boolean(
                self.method_view(&arg(1))?.element == self.method_view(&arg(2))?.element,
            ),
            "byteCount" => JsValue::Number(
                (index(&arg(2))?
                    .checked_mul(self.method_view(&arg(1))?.element.width())
                    .ok_or_else(storage)?) as f64,
            ),
            "scratch" => self.method_scratch_new()?,
            "append" => {
                let s = arg(1);
                let len = self.method_scratch(&s)?.values.len();
                self.method_store(&s, false, len, arg(2))?;
                JsValue::Undefined
            }
            "count" => JsValue::Number(self.method_scratch(&arg(1))?.values.len() as f64),
            "read" => self.method_read(&arg(1), arg(2).is_truthy(), index(&arg(3))?)?,
            "store" => {
                self.method_store(&arg(1), arg(2).is_truthy(), index(&arg(3))?, arg(4))?;
                JsValue::Undefined
            }
            "swap" => {
                let s = self.method_scratch_mut(&arg(1))?;
                std::mem::swap(&mut s.values, &mut s.merge);
                JsValue::Undefined
            }
            "textChunk" => {
                JsValue::Number(self.method_append_text(&arg(1), &arg(2), index(&arg(3))?)? as f64)
            }
            "textLength" => match arg(1) {
                JsValue::String(s) => JsValue::Number(s.len() as f64),
                _ => return Err(invalid().into()),
            },
            "textFinish" => self.method_finish_text(&arg(1))?,
            "equalZero" => {
                let a = arg(1);
                let b = arg(2);
                JsValue::Boolean(
                    a == b
                        || matches!((&a,&b),(JsValue::Number(a),JsValue::Number(b)) if a.is_nan()&&b.is_nan()),
                )
            }
            "sortGreater" => {
                let left = arg(1);
                let right = arg(2);
                if let (JsValue::BigInt(a), JsValue::BigInt(b)) = (&left, &right) {
                    self.charge(a.limb_len().max(b.limb_len()) as u64 + 1)?;
                    let greater = if a.negative() != b.negative() {
                        !a.negative()
                    } else {
                        let magnitude = a.limb_len().cmp(&b.limb_len()).then_with(|| {
                            (0..a.limb_len())
                                .rev()
                                .map(|i| a.limb(i).cmp(&b.limb(i)))
                                .find(|order| !order.is_eq())
                                .unwrap_or(std::cmp::Ordering::Equal)
                        });
                        if a.negative() {
                            magnitude.is_lt()
                        } else {
                            magnitude.is_gt()
                        }
                    };
                    return Ok(InvocationResult::Value(JsValue::Boolean(greater)));
                }
                let a = number(&left)?;
                let b = number(&right)?;
                JsValue::Boolean(if a.is_nan() {
                    !b.is_nan()
                } else if b.is_nan() {
                    false
                } else if a == 0.0 && b == 0.0 {
                    !a.is_sign_negative() && b.is_sign_negative()
                } else {
                    a > b
                })
            }
            "emptyReduce" => {
                return Err(JsException::type_error(
                    "reduce of empty typed array without an initial value",
                )
                .into());
            }
            "copyWithin" => JsValue::Number(self.method_copy_within(
                &arg(1),
                index(&arg(2))?,
                index(&arg(3))?,
                index(&arg(4))?,
                index(&arg(5))?,
            )? as f64),
            "rawForward" => JsValue::Number(self.method_raw_forward(
                &arg(1),
                &arg(2),
                index(&arg(3))?,
                index(&arg(4))?,
                index(&arg(5))?,
            )? as f64),
            "sameBuffer" => JsValue::Boolean(
                self.method_view(&arg(1))?.buffer == self.method_view(&arg(2))?.buffer,
            ),
            "snapshot" => {
                JsValue::Number(self.method_snapshot(&arg(1), &arg(2), index(&arg(3))?)? as f64)
            }
            "setChunk" => JsValue::Number(self.method_set_chunk(
                &arg(1),
                &arg(2),
                &arg(3),
                index(&arg(4))?,
                index(&arg(5))?,
                index(&arg(6))?,
            )? as f64),
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }
    fn method_copy_within(
        &mut self,
        value: &JsValue,
        to: usize,
        from: usize,
        count: usize,
        cursor: usize,
    ) -> Result<usize, Fault> {
        let (_, view, len) = self.typed_validate(value)?;
        let width = view.element.width();
        let count_bytes = count.checked_mul(width).ok_or_else(storage)?;
        if cursor > count_bytes {
            return Err(invalid().into());
        }
        let to = to.checked_mul(width).ok_or_else(storage)?;
        let from = from.checked_mul(width).ok_or_else(storage)?;
        let limit = (len as usize).checked_mul(width).ok_or_else(storage)?;
        let source_end = from.checked_add(count_bytes).ok_or_else(storage)?;
        to.checked_add(count_bytes).ok_or_else(storage)?;
        let backwards = from < to && to < source_end;
        let end = cursor.saturating_add(4096).min(count_bytes);
        self.charge((end - cursor) as u64 * 2)?;
        let buffer = self.buffer_mut(view.buffer)?;
        for step in cursor..end {
            let i = if backwards {
                count_bytes - step - 1
            } else {
                step
            };
            if from + i >= limit || to + i >= limit {
                return Ok(count_bytes);
            }
            let source = view
                .offset
                .checked_add((from + i) as u64)
                .ok_or_else(invalid)?;
            let target = view
                .offset
                .checked_add((to + i) as u64)
                .ok_or_else(invalid)?;
            let b = buffer.read_byte(source).ok_or_else(invalid)?;
            buffer.write_byte(target, b).ok_or_else(invalid)?;
        }
        Ok(end)
    }
    fn method_raw_forward(
        &mut self,
        source: &JsValue,
        target: &JsValue,
        start: usize,
        count: usize,
        cursor: usize,
    ) -> Result<usize, Fault> {
        let s = self.method_view(source)?;
        let t = self.method_view(target)?;
        if s.element != t.element {
            return Err(invalid().into());
        }
        let bytes = count.checked_mul(s.element.width()).ok_or_else(storage)?;
        if cursor > bytes {
            return Err(invalid().into());
        }
        let end = cursor.saturating_add(4096).min(bytes);
        self.charge((end - cursor) as u64 * 2)?;
        let source_start = s
            .offset
            .checked_add(start.checked_mul(s.element.width()).ok_or_else(storage)? as u64)
            .ok_or_else(invalid)?;
        for i in cursor..end {
            let b = self
                .buffer(s.buffer)?
                .read_byte(source_start.checked_add(i as u64).ok_or_else(invalid)?)
                .ok_or_else(invalid)?;
            self.buffer_mut(t.buffer)?
                .write_byte(t.offset.checked_add(i as u64).ok_or_else(invalid)?, b)
                .ok_or_else(invalid)?;
        }
        Ok(end)
    }
    fn method_snapshot(
        &mut self,
        state: &JsValue,
        source: &JsValue,
        cursor: usize,
    ) -> Result<usize, Fault> {
        let (_, view, len) = self.typed_validate(source)?;
        let size = (len as usize)
            .checked_mul(view.element.width())
            .ok_or_else(storage)?;
        if cursor != self.method_scratch(state)?.bytes.len() || cursor > size {
            return Err(invalid().into());
        }
        if cursor == 0 && size != 0 {
            self.method_admit(size)?;
            if self
                .method_scratch_mut(state)?
                .bytes
                .try_reserve_exact(size)
                .is_err()
            {
                self.method_release_bytes(size)?;
                return Err(storage().into());
            }
            let actual = self.method_scratch(state)?.bytes.capacity();
            if actual > size {
                self.charge_bytes(actual - size)?;
            }
        }
        let end = cursor.saturating_add(4096).min(size);
        self.charge((end - cursor) as u64)?;
        // A small stack buffer avoids cloning the whole backing between yields.
        let mut chunk = [0u8; 4096];
        self.buffer(view.buffer)?
            .read_bytes(
                view.offset.checked_add(cursor as u64).ok_or_else(invalid)?,
                &mut chunk[..end - cursor],
            )
            .ok_or_else(invalid)?;
        self.method_scratch_mut(state)?
            .bytes
            .extend_from_slice(&chunk[..end - cursor]);
        Ok(end)
    }
    fn method_set_chunk(
        &mut self,
        target: &JsValue,
        source: &JsValue,
        scratch: &JsValue,
        offset: usize,
        count: usize,
        cursor: usize,
    ) -> Result<usize, Fault> {
        let (_, t, _) = self.typed_validate(target)?;
        let (_, s, _) = self.typed_validate(source)?;
        if cursor > count {
            return Err(invalid().into());
        }
        let end = cursor.saturating_add(512).min(count);
        let same = s.element == t.element;
        let source_width = s.element.width();
        self.charge(((end - cursor) * (source_width + t.element.width())) as u64)?;
        for i in cursor..end {
            if same {
                let source_offset = i.checked_mul(source_width).ok_or_else(storage)?;
                let target_offset = offset
                    .checked_add(i)
                    .and_then(|at| at.checked_mul(source_width))
                    .ok_or_else(storage)?;
                for b in 0..source_width {
                    let byte = if matches!(scratch, JsValue::Undefined) {
                        self.buffer(s.buffer)?
                            .read_byte(
                                s.offset
                                    .checked_add(
                                        source_offset.checked_add(b).ok_or_else(storage)? as u64
                                    )
                                    .ok_or_else(invalid)?,
                            )
                            .ok_or_else(invalid)?
                    } else {
                        *self
                            .method_scratch(scratch)?
                            .bytes
                            .get(source_offset.checked_add(b).ok_or_else(storage)?)
                            .ok_or_else(invalid)?
                    };
                    self.buffer_mut(t.buffer)?
                        .write_byte(
                            t.offset
                                .checked_add(
                                    target_offset.checked_add(b).ok_or_else(storage)? as u64
                                )
                                .ok_or_else(invalid)?,
                            byte,
                        )
                        .ok_or_else(invalid)?;
                }
            } else {
                let value = if matches!(scratch, JsValue::Undefined) {
                    self.typed_read_value(s, i as u64)?
                } else {
                    let bytes = self
                        .method_scratch(scratch)?
                        .bytes
                        .get(i * source_width..(i + 1) * source_width)
                        .ok_or_else(invalid)?;
                    s.element.read(bytes)
                };
                self.typed_write_value(oid(target)?, (offset + i) as f64, &value)?;
            }
        }
        Ok(end)
    }
}
