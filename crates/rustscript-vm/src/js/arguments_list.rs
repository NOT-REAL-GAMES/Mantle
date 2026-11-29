//! Private argument List storage. It is neither an Array nor a guest iterable.
//! Transfers finish before the VM's next instruction/GC safepoint.
use super::*;

#[derive(Clone, Debug)]
pub(super) struct ArgumentList {
    values: Vec<JsValue>,
    payload_bytes: usize,
    consumed: bool,
}

/// Admission owned by a synchronous native instruction, not by the GC heap.
/// A pointer identifies promotion of this exact Vec into a forwarding frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct ScratchAdmission {
    buffer: usize,
    bytes: usize,
    // Transferred heap/job storage may predate the last collection. Its existing
    // ownership is movable, but no current-epoch allocation debt is invented.
    debt: usize,
    payload_bytes: Option<usize>,
    payload_debt: usize,
}

impl ArgumentList {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        for value in &self.values {
            pending.value(value);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.values.capacity() * std::mem::size_of::<JsValue>()
            + self.payload_bytes
    }
}

fn overflow() -> JsError {
    JsError::Resource("argument storage size exhausted".into())
}
fn next_capacity(capacity: usize) -> Result<usize, JsError> {
    capacity
        .checked_mul(2)
        .map(|next| next.max(4))
        .ok_or_else(overflow)
}
type FlattenedArguments = (JsValue, JsValue, Vec<JsValue>, Option<JsValue>);

fn invalid() -> JsError {
    JsError::Verification("invalid or consumed private argument List".into())
}
fn payload(value: &JsValue) -> usize {
    value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>())
}

impl JsRuntime {
    fn reserve_argument_receipt(&mut self) -> Result<usize, JsError> {
        let length = self.argument_scratch.len();
        let capacity = self.argument_scratch.capacity();
        if length == capacity {
            let next = next_capacity(capacity)?;
            let unit = std::mem::size_of::<ScratchAdmission>();
            let metadata = next.checked_mul(unit).ok_or_else(overflow)?;
            if let Err(error) = self.charge_bytes(metadata) {
                self.release_argument_scratch_bytes(metadata)?;
                return Err(error);
            }
            if self
                .argument_scratch
                .try_reserve_exact(next - length)
                .is_err()
            {
                self.release_argument_scratch_bytes(metadata)?;
                return Err(overflow());
            }
            let extra = if self.argument_scratch.capacity() > next {
                self.charge_bytes(
                    (self.argument_scratch.capacity() - next)
                        .checked_mul(unit)
                        .ok_or_else(overflow)?,
                )
            } else {
                Ok(())
            };
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(capacity * unit)
                .ok_or_else(|| {
                    JsError::Internal("argument scratch metadata accounting underflow".into())
                })?;
            extra?;
        }
        Ok(length)
    }
    fn begin_argument_scratch(&mut self, bytes: usize) -> Result<Option<usize>, JsError> {
        if bytes == 0 {
            return Ok(None);
        }
        self.stats
            .owned_heap_bytes
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        self.bytes_since_collection
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        let length = self.reserve_argument_receipt()?;
        // Install before admission so even failed charges are released once.
        self.argument_scratch.push(ScratchAdmission {
            buffer: 0,
            bytes,
            debt: bytes,
            payload_bytes: None,
            payload_debt: 0,
        });
        self.charge_bytes(bytes)?;
        Ok(Some(length))
    }
    pub(super) fn register_owned_arguments(
        &mut self,
        values: &Vec<JsValue>,
        payload_bytes: usize,
    ) -> Result<(), JsError> {
        let bytes = values
            .capacity()
            .checked_mul(std::mem::size_of::<JsValue>())
            .and_then(|n| n.checked_add(payload_bytes))
            .ok_or_else(overflow)?;
        if bytes == 0 {
            return Ok(());
        }
        self.reserve_argument_receipt()?;
        self.argument_scratch.push(ScratchAdmission {
            buffer: values.as_ptr() as usize,
            bytes,
            debt: 0,
            payload_bytes: Some(payload_bytes),
            payload_debt: 0,
        });
        Ok(())
    }
    /// Transfer the implicit derived constructor's retained List into the
    /// current instruction ledger. Admission/reservation precedes owner removal.
    pub(super) fn take_forward_arguments(&mut self) -> Result<Vec<JsValue>, JsError> {
        let values = self
            .frames
            .last()
            .and_then(|frame| frame.incoming_arguments.as_ref())
            .ok_or_else(|| {
                JsError::Verification("default constructor argument List missing".into())
            })?;
        let count = values.len();
        self.charge(count as u64)?;
        let values = self
            .frames
            .last()
            .and_then(|frame| frame.incoming_arguments.as_ref())
            .expect("validated forwarded arguments");
        let payload_bytes = values.iter().try_fold(0usize, |bytes, value| {
            bytes.checked_add(payload(value)).ok_or_else(overflow)
        })?;
        let bytes = values
            .capacity()
            .checked_mul(std::mem::size_of::<JsValue>())
            .and_then(|bytes| bytes.checked_add(payload_bytes))
            .ok_or_else(overflow)?;
        if bytes != 0 {
            self.reserve_argument_receipt()?;
        }
        let values = self
            .frames
            .last_mut()
            .expect("validated forwarding frame")
            .incoming_arguments
            .take()
            .expect("validated forwarded arguments");
        if bytes != 0 {
            self.argument_scratch.push(ScratchAdmission {
                buffer: values.as_ptr() as usize,
                bytes,
                debt: 0,
                payload_bytes: Some(payload_bytes),
                payload_debt: 0,
            });
        }
        Ok(values)
    }
    fn argument_receipt(&self, values: &[JsValue]) -> Option<usize> {
        let pointer = values.as_ptr() as usize;
        self.argument_scratch.iter().rposition(|entry| {
            entry.bytes != 0 && entry.buffer == pointer && entry.payload_bytes.is_some()
        })
    }
    fn extend_argument_scratch(
        &mut self,
        token: Option<usize>,
        bytes: usize,
    ) -> Result<(), JsError> {
        if bytes == 0 {
            return Ok(());
        }
        self.stats
            .owned_heap_bytes
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        self.bytes_since_collection
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        let entry = token
            .and_then(|token| self.argument_scratch.get_mut(token))
            .ok_or_else(|| JsError::Internal("missing argument scratch admission".into()))?;
        entry.bytes = entry.bytes.checked_add(bytes).ok_or_else(overflow)?;
        entry.debt = entry.debt.checked_add(bytes).ok_or_else(overflow)?;
        self.charge_bytes(bytes)
    }
    fn attach_argument_scratch(&mut self, token: Option<usize>, values: &Vec<JsValue>) {
        if let Some(token) = token {
            let entry = &mut self.argument_scratch[token];
            entry.buffer = values.as_ptr() as usize;
            // Fixed/copy producers have admitted both capacity and all payload.
            let payload = entry.bytes - values.capacity() * std::mem::size_of::<JsValue>();
            entry.payload_bytes = Some(payload);
            entry.payload_debt = payload;
        }
    }
    pub(super) fn promote_argument_scratch(
        &mut self,
        values: &Vec<JsValue>,
    ) -> Result<(), JsError> {
        let pointer = values.as_ptr() as usize;
        let Some(token) = self
            .argument_scratch
            .iter()
            .rposition(|entry| entry.bytes != 0 && entry.buffer == pointer)
        else {
            // An incoming List moved from a private heap state or an earlier
            // forwarding frame already owns its admission. Never release it.
            return Ok(());
        };
        let retained = values.iter().try_fold(
            values
                .capacity()
                .checked_mul(std::mem::size_of::<JsValue>())
                .ok_or_else(overflow)?,
            |bytes, value| bytes.checked_add(payload(value)).ok_or_else(overflow),
        )?;
        self.charge_category(values.len() as u64, ChargeKind::Arguments)?;
        let previous = self.argument_scratch[token].bytes;
        if retained >= previous {
            // A merged bound Vec also contains moved supplied values whose
            // original scratch admission is released separately below.
            self.extend_argument_scratch(Some(token), retained - previous)?;
        } else {
            self.release_argument_scratch_bytes(previous - retained)?;
        }
        self.argument_scratch[token].bytes = 0;
        self.argument_scratch[token].debt = 0;
        self.argument_scratch[token].buffer = 0;
        self.argument_scratch[token].payload_bytes = None;
        self.argument_scratch[token].payload_debt = 0;
        Ok(())
    }
    fn release_argument_scratch_bytes(&mut self, bytes: usize) -> Result<(), JsError> {
        let owned = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(|| {
                JsError::Internal("argument scratch ownership accounting underflow".into())
            })?;
        let debt = self
            .bytes_since_collection
            .checked_sub(bytes)
            .ok_or_else(|| {
                JsError::Internal("argument scratch collection accounting underflow".into())
            })?;
        self.stats.owned_heap_bytes = owned;
        self.bytes_since_collection = debt;
        Ok(())
    }
    pub(super) fn release_argument_scratch(&mut self) -> Result<(), JsError> {
        if self.argument_scratch.is_empty() {
            return Ok(());
        }
        let (bytes, debt) =
            self.argument_scratch
                .iter()
                .try_fold((0usize, 0usize), |(bytes, debt), entry| {
                    Ok::<_, JsError>((
                        bytes.checked_add(entry.bytes).ok_or_else(overflow)?,
                        debt.checked_add(entry.debt).ok_or_else(overflow)?,
                    ))
                })?;
        let owned = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(|| JsError::Internal("argument receipt ownership underflow".into()))?;
        let remaining_debt = self
            .bytes_since_collection
            .checked_sub(debt)
            .ok_or_else(|| JsError::Internal("argument receipt debt underflow".into()))?;
        self.stats.owned_heap_bytes = owned;
        self.bytes_since_collection = remaining_debt;
        self.argument_scratch.clear();
        Ok(())
    }
    fn argument_list(&self, value: &JsValue) -> Result<&ArgumentList, JsError> {
        let JsValue::Object(id) = value else {
            return Err(invalid());
        };
        let object = self.get_object(*id).map_err(|_| invalid())?;
        let ObjectKind::ArgumentList(state) = &object.kind else {
            return Err(invalid());
        };
        if state.consumed {
            return Err(invalid());
        }
        Ok(state)
    }
    fn argument_list_mut(&mut self, value: &JsValue) -> Result<&mut ArgumentList, JsError> {
        let JsValue::Object(id) = value else {
            return Err(invalid());
        };
        let object = self.get_object_mut(*id).map_err(|_| invalid())?;
        let ObjectKind::ArgumentList(state) = &mut object.kind else {
            return Err(invalid());
        };
        if state.consumed {
            return Err(invalid());
        }
        Ok(state)
    }
    pub(super) fn arguments_new(&mut self) -> Result<JsValue, JsError> {
        self.object(
            ObjectKind::ArgumentList(Box::new(ArgumentList {
                values: Vec::new(),
                payload_bytes: 0,
                consumed: false,
            })),
            None,
        )
    }
    pub(super) fn arguments_append(
        &mut self,
        list: &JsValue,
        value: JsValue,
    ) -> Result<(), JsError> {
        let state = self.argument_list(list)?;
        let length = state.values.len();
        let capacity = state.values.capacity();
        let new_payload = state
            .payload_bytes
            .checked_add(payload(&value))
            .ok_or_else(overflow)?;
        length.checked_add(1).ok_or_else(overflow)?;
        self.charge_category(1, ChargeKind::Arguments)?;
        self.charge_bytes(payload(&value))?;
        if length == capacity {
            let next = next_capacity(capacity)?;
            let bytes = next
                .checked_mul(std::mem::size_of::<JsValue>())
                .ok_or_else(overflow)?;
            // During reallocation both old and replacement buffers can exist.
            self.charge_bytes(bytes)?;
            self.charge_category(length as u64, ChargeKind::Arguments)?;
            let state = self.argument_list_mut(list)?;
            state
                .values
                .try_reserve_exact(next - length)
                .map_err(|_| overflow())?;
            let actual = state.values.capacity();
            if actual > next {
                self.charge_bytes(
                    (actual - next)
                        .checked_mul(std::mem::size_of::<JsValue>())
                        .ok_or_else(overflow)?,
                )?;
            }
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .saturating_sub(capacity * std::mem::size_of::<JsValue>());
        }
        let state = self.argument_list_mut(list)?;
        state.values.push(value);
        state.payload_bytes = new_payload;
        Ok(())
    }
    pub(super) fn arguments_length(&self, list: &JsValue) -> Result<usize, JsError> {
        Ok(self.argument_list(list)?.values.len())
    }
    pub(super) fn arguments_value(&self, list: &JsValue, index: usize) -> Result<JsValue, JsError> {
        self.arguments_value_ref(list, index).cloned()
    }
    pub(super) fn arguments_value_ref(
        &self,
        list: &JsValue,
        index: usize,
    ) -> Result<&JsValue, JsError> {
        self.argument_list(list)?
            .values
            .get(index)
            .ok_or_else(invalid)
    }
    pub(super) fn arguments_take(&mut self, list: &JsValue) -> Result<Vec<JsValue>, JsError> {
        let state = self.argument_list_mut(list)?;
        state.consumed = true;
        state.payload_bytes = 0;
        // Do not subtract the transferred allocation here: it remains live in
        // invocation startup until installed into a callee's accounted roots.
        Ok(std::mem::take(&mut state.values))
    }
    pub(super) fn arguments_take_for_call(
        &mut self,
        list: &JsValue,
    ) -> Result<Vec<JsValue>, JsError> {
        let state = self.argument_list(list)?;
        let payload_bytes = state.payload_bytes;
        let bytes = state
            .values
            .capacity()
            .checked_mul(std::mem::size_of::<JsValue>())
            .and_then(|n| n.checked_add(payload_bytes))
            .ok_or_else(overflow)?;
        // Reserve all ledger metadata before consuming the old owner.
        if bytes != 0 {
            self.reserve_argument_receipt()?;
        }
        let values = self.arguments_take(list)?;
        if bytes != 0 {
            self.argument_scratch.push(ScratchAdmission {
                buffer: values.as_ptr() as usize,
                bytes,
                debt: 0,
                payload_bytes: Some(payload_bytes),
                payload_debt: 0,
            });
        }
        Ok(values)
    }
    pub(super) fn arguments_adopt(&mut self, values: Vec<JsValue>) -> Result<JsValue, JsError> {
        let token = self.argument_receipt(&values);
        let capacity_bytes = values
            .capacity()
            .checked_mul(std::mem::size_of::<JsValue>())
            .ok_or_else(overflow)?;
        let payload_bytes = match token {
            Some(token) => {
                let receipt = &self.argument_scratch[token];
                let payload = receipt.payload_bytes.expect("exact receipt");
                if receipt.bytes != capacity_bytes.checked_add(payload).ok_or_else(overflow)? {
                    return Err(JsError::Internal(
                        "argument adoption receipt mismatch".into(),
                    ));
                }
                payload
            }
            None if values.capacity() == 0 && values.is_empty() => 0,
            None => {
                return Err(JsError::Verification(
                    "argument adoption requires an exact ownership receipt".into(),
                ));
            }
        };
        let list = self.arguments_new()?;
        // Empty-object allocation is the last fallible step. No callbacks or GC
        // occur between moving the Vec and disarming its instruction receipt.
        let JsValue::Object(id) = list else {
            unreachable!()
        };
        let Some(HeapEntry::Object(Object {
            kind: ObjectKind::ArgumentList(state),
            ..
        })) = self.heap.get_mut(&id)
        else {
            unreachable!()
        };
        state.values = values;
        state.payload_bytes = payload_bytes;
        if let Some(token) = token {
            let receipt = &mut self.argument_scratch[token];
            receipt.buffer = 0;
            receipt.bytes = 0;
            receipt.debt = 0;
            receipt.payload_bytes = None;
            receipt.payload_debt = 0;
        }
        Ok(list)
    }
    /// Native accessor calls may supply a small, previously unreceipted Vec.
    /// Admit its retained storage before a parameter prologue adopts it. An
    /// existing receipt must still satisfy arguments_adopt's exact checks.
    pub(super) fn parameter_arguments_adopt(
        &mut self,
        values: Vec<JsValue>,
    ) -> Result<JsValue, JsError> {
        let pointer = values.as_ptr() as usize;
        if values.capacity() != 0
            && !self
                .argument_scratch
                .iter()
                .any(|entry| entry.bytes != 0 && entry.buffer == pointer)
        {
            self.charge_category(values.len() as u64, ChargeKind::Arguments)?;
            let bytes = values.iter().try_fold(
                values
                    .capacity()
                    .checked_mul(std::mem::size_of::<JsValue>())
                    .ok_or_else(overflow)?,
                |bytes, value| bytes.checked_add(payload(value)).ok_or_else(overflow),
            )?;
            let receipt = self.begin_argument_scratch(bytes)?;
            self.attach_argument_scratch(receipt, &values);
        }
        self.arguments_adopt(values)
    }
    /// Remove one leading actual argument with a single bounded buffer move.
    /// The fixed-size value slots are already admitted; no value is cloned.
    pub(super) fn arguments_shift(&mut self, list: &JsValue) -> Result<JsValue, JsError> {
        let state = self.argument_list(list)?;
        if state.values.is_empty() {
            return Ok(JsValue::Undefined);
        }
        let length = state.values.len();
        let bytes = payload(&state.values[0]);
        self.charge_category(length as u64, ChargeKind::Arguments)?;
        let state = self.argument_list_mut(list)?;
        state.payload_bytes = state.payload_bytes.checked_sub(bytes).ok_or_else(invalid)?;
        let value = state.values.remove(0);
        // The removed value is still live in the caller until invocation. Its
        // existing charge remains conservative through that instruction.
        Ok(value)
    }
    pub(super) fn arguments_drop(&mut self, list: &JsValue) -> Result<(), JsError> {
        let state = self.argument_list(list)?;
        let released = state.heap_bytes() - std::mem::size_of::<ArgumentList>();
        let values = self.arguments_take(list)?;
        drop(values);
        self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(released);
        Ok(())
    }
    pub(super) fn fixed_arguments(&mut self, registers: &[u16]) -> Result<Vec<JsValue>, JsError> {
        let values = &self.frames.last().expect("frame").registers;
        let bytes = registers.iter().try_fold(
            registers
                .len()
                .checked_mul(std::mem::size_of::<JsValue>())
                .ok_or_else(overflow)?,
            |bytes, register| {
                bytes
                    .checked_add(payload(&values[usize::from(*register)]))
                    .ok_or_else(overflow)
            },
        )?;
        let scratch = self.begin_argument_scratch(bytes)?;
        self.charge_category(registers.len() as u64, ChargeKind::Arguments)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(registers.len())
            .map_err(|_| overflow())?;
        if result.capacity() > registers.len() {
            self.extend_argument_scratch(
                scratch,
                (result.capacity() - registers.len()) * std::mem::size_of::<JsValue>(),
            )?;
        }
        for register in registers {
            result.push(self.reg(*register));
        }
        self.attach_argument_scratch(scratch, &result);
        Ok(result)
    }
    pub(super) fn copy_arguments(&mut self, values: &[JsValue]) -> Result<Vec<JsValue>, JsError> {
        let bytes = values.iter().try_fold(0usize, |bytes, value| {
            bytes.checked_add(value_bytes(value)).ok_or_else(overflow)
        })?;
        let scratch = self.begin_argument_scratch(bytes)?;
        self.charge_category(values.len() as u64, ChargeKind::Arguments)?;
        let mut result = Vec::new();
        result
            .try_reserve_exact(values.len())
            .map_err(|_| overflow())?;
        if result.capacity() > values.len() {
            self.extend_argument_scratch(
                scratch,
                (result.capacity() - values.len()) * std::mem::size_of::<JsValue>(),
            )?;
        }
        result.extend_from_slice(values);
        self.attach_argument_scratch(scratch, &result);
        Ok(result)
    }
    pub(super) fn fresh_arguments_properties(
        &mut self,
        id: u64,
        values: &[JsValue],
    ) -> Result<(), JsError> {
        let capacity = values.len().checked_add(3).ok_or_else(overflow)?;
        let inline = std::mem::size_of::<Property>().max(96 + std::mem::size_of::<JsValue>());
        let mut bytes = capacity.checked_mul(inline).ok_or_else(overflow)?;
        for value in values {
            bytes = bytes.checked_add(payload(value)).ok_or_else(overflow)?;
        }
        self.charge_bytes(bytes)?;
        // Index creation is linear; the few following named descriptor writes
        // each scan this fresh vector once, and are admitted here as well.
        self.charge_category(values.len() as u64 * 8 + 1, ChargeKind::Arguments)?;
        let mut properties = Vec::new();
        properties
            .try_reserve_exact(capacity)
            .map_err(|_| overflow())?;
        if properties.capacity() > capacity {
            self.charge_bytes((properties.capacity() - capacity) * inline)?;
        }
        for (index, value) in values.iter().enumerate() {
            properties.push(Property {
                key: self.fresh_index_key(index)?,
                value: value.clone(),
                getter: None,
                setter: None,
                accessor: false,
                writable: true,
                enumerable: true,
                configurable: true,
            });
        }
        let object = self.get_object_mut(id)?;
        if !object.properties.is_empty() || !matches!(object.kind, ObjectKind::Arguments { .. }) {
            return Err(JsError::Verification(
                "Arguments startup requires a fresh object".into(),
            ));
        }
        object.properties = properties;
        Ok(())
    }
    pub(super) fn fresh_index_key(&mut self, mut index: usize) -> Result<Key, JsError> {
        let mut units = [0u16; 20];
        let mut start = units.len();
        loop {
            start -= 1;
            units[start] = 48 + (index % 10) as u16;
            index /= 10;
            if index == 0 {
                break;
            }
        }
        let count = units.len() - start;
        self.charge_category(count as u64, ChargeKind::Arguments)?;
        self.charge_bytes(count * 2)?;
        let mut text = Vec::new();
        text.try_reserve_exact(count).map_err(|_| overflow())?;
        if text.capacity() > count {
            self.charge_bytes((text.capacity() - count) * 2)?;
        }
        text.extend_from_slice(&units[start..]);
        Ok(Key::String(text))
    }
    pub(super) fn fresh_array_values(
        &mut self,
        items: impl ExactSizeIterator<Item = Option<JsValue>>,
    ) -> Result<JsValue, JsError> {
        let present = items.len();
        self.fresh_array_properties(items, present)
    }
    pub(super) fn fresh_array_properties(
        &mut self,
        items: impl ExactSizeIterator<Item = Option<JsValue>>,
        present: usize,
    ) -> Result<JsValue, JsError> {
        let length = items.len();
        let array_length = u32::try_from(length).map_err(|_| overflow())?;
        let capacity = present.checked_add(1).ok_or_else(overflow)?;
        let inline = std::mem::size_of::<Property>().max(96 + std::mem::size_of::<JsValue>());
        let bytes = capacity.checked_mul(inline).ok_or_else(overflow)?;
        self.charge_category(length as u64 + 1, ChargeKind::Arguments)?;
        self.charge_bytes(bytes)?;
        let mut properties = Vec::new();
        properties
            .try_reserve_exact(capacity)
            .map_err(|_| overflow())?;
        if properties.capacity() > capacity {
            self.charge_bytes((properties.capacity() - capacity) * inline)?;
        }
        let array = self.object(ObjectKind::Array(array_length), Some(self.array_prototype))?;
        let JsValue::Object(id) = array else {
            unreachable!()
        };
        properties.push(
            self.get_object_mut(id)?
                .properties
                .pop()
                .expect("fresh array length"),
        );
        for (index, item) in items.enumerate() {
            if let Some(value) = item {
                if properties.len() == capacity {
                    return Err(JsError::Verification(
                        "fresh Array present count mismatch".into(),
                    ));
                }
                self.charge_bytes(payload(&value))?;
                properties.push(Property {
                    key: self.fresh_index_key(index)?,
                    value,
                    getter: None,
                    setter: None,
                    accessor: false,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            }
        }
        self.get_object_mut(id)?.properties = properties;
        Ok(array)
    }
    pub(super) fn direct_eval_arguments(
        &mut self,
        callee: JsValue,
        args: Vec<JsValue>,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let direct = if let JsValue::Object(id) = &callee {
            *id & realms::NAMESPACE_MASK == self.realm
                && matches!(&self.get_object(*id)?.kind, ObjectKind::Builtin(name) if name == "eval")
        } else {
            false
        };
        if direct {
            if let Some(JsValue::String(source)) = args.first() {
                let mut eval_context = self.eval_context()?;
                eval_context.in_with = self.inside_with();
                let caller_context = self.frames.last().expect("frame").context;
                self.charge(source.len() as u64)?;
                let result = host.compile_eval_context(source, "<eval>", &eval_context);
                let program = self.finish_host(host, result)?;
                let id = self.add_program(program)?;
                let function = self.programs[id as usize].entry;
                let frame = self.frames.last().expect("frame");
                let env = frame.environment;
                let variable = frame.variable_environment;
                let this = frame.this.clone();
                self.push_frame(
                    id,
                    function,
                    env,
                    this,
                    Vec::new(),
                    Some(dst),
                    None,
                    FrameKind::Eval { variable },
                )?;
                self.frames.last_mut().expect("eval frame").context = caller_context;
            } else {
                self.put(dst, args.first().cloned().unwrap_or(JsValue::Undefined))?;
            }
        } else {
            match self.invoke(callee, JsValue::Undefined, args, Some(dst), false, host)? {
                InvocationResult::Value(value) => self.put(dst, value)?,
                InvocationResult::Frame => {}
            }
        }
        Ok(())
    }
    pub(super) fn flatten_bound_arguments(
        &mut self,
        mut callee: JsValue,
        mut this: JsValue,
        args: Vec<JsValue>,
        mut new_target: Option<JsValue>,
    ) -> Result<FlattenedArguments, Fault> {
        let mut chain = [0u64; 128];
        let mut count = 0usize;
        let mut length = args.len();
        let mut copied_payload = 0usize;
        while let JsValue::Object(id) = &callee {
            let id = *id;
            let prefix_length = match &self.get_object(id)?.kind {
                ObjectKind::Bound { args, .. } => args.len(),
                _ => break,
            };
            if count == chain.len() {
                return Err(JsError::Resource("bound function chain limit exceeded".into()).into());
            }
            self.charge_category(prefix_length as u64 + 1, ChargeKind::Arguments)?;
            length = length.checked_add(prefix_length).ok_or_else(overflow)?;
            let ObjectKind::Bound {
                target,
                this: bound_this,
                args: prefix,
            } = &self.get_object(id)?.kind
            else {
                unreachable!()
            };
            for value in prefix {
                copied_payload = copied_payload
                    .checked_add(payload(value))
                    .ok_or_else(overflow)?;
            }
            let target_bytes = payload(target)
                .checked_mul(if new_target.as_ref() == Some(&JsValue::Object(id)) {
                    2
                } else {
                    1
                })
                .ok_or_else(overflow)?;
            let this_bytes = if new_target.is_none() {
                payload(bound_this)
            } else {
                0
            };
            self.charge_bytes(target_bytes.checked_add(this_bytes).ok_or_else(overflow)?)?;
            let ObjectKind::Bound {
                target,
                this: bound_this,
                ..
            } = &self.get_object(id)?.kind
            else {
                unreachable!()
            };
            let target = target.clone();
            if new_target.is_none() {
                this = bound_this.clone();
            }
            if new_target.as_ref() == Some(&JsValue::Object(id)) {
                new_target = Some(target.clone());
            }
            chain[count] = id;
            count += 1;
            callee = target;
        }
        if count == 0 {
            return Ok((callee, this, args, new_target));
        }
        let source_receipt = self.argument_receipt(&args);
        let source_payload = if args.capacity() == 0 && args.is_empty() {
            Some((0, 0))
        } else {
            source_receipt.map(|token| {
                (
                    self.argument_scratch[token]
                        .payload_bytes
                        .expect("exact source receipt"),
                    self.argument_scratch[token].payload_debt,
                )
            })
        };
        let bytes = length
            .checked_mul(std::mem::size_of::<JsValue>())
            .and_then(|bytes| bytes.checked_add(copied_payload))
            .ok_or_else(overflow)?;
        let scratch = self.begin_argument_scratch(bytes)?;
        self.charge_category(length as u64 + count as u64, ChargeKind::Arguments)?;
        let mut combined = Vec::new();
        combined.try_reserve_exact(length).map_err(|_| overflow())?;
        if combined.capacity() > length {
            self.extend_argument_scratch(
                scratch,
                (combined.capacity() - length) * std::mem::size_of::<JsValue>(),
            )?;
        }
        for id in chain[..count].iter().rev() {
            let ObjectKind::Bound { args, .. } = &self.get_object(*id)?.kind else {
                unreachable!()
            };
            combined.extend_from_slice(args);
        }
        combined.extend(args);
        if let Some(token) = scratch {
            let entry = &mut self.argument_scratch[token];
            entry.buffer = combined.as_ptr() as usize;
            // Incoming values moved rather than cloned. Transfer their existing
            // payload charge, leaving only the dead old buffer for release.
            if let Some((payload, payload_debt)) = source_payload {
                entry.bytes = entry.bytes.checked_add(payload).ok_or_else(overflow)?;
                entry.debt = entry.debt.checked_add(payload_debt).ok_or_else(overflow)?;
                entry.payload_bytes =
                    Some(copied_payload.checked_add(payload).ok_or_else(overflow)?);
                entry.payload_debt = copied_payload
                    .checked_add(payload_debt)
                    .ok_or_else(overflow)?;
                if let Some(source) = source_receipt {
                    let previous = &mut self.argument_scratch[source];
                    previous.bytes = previous.bytes.checked_sub(payload).ok_or_else(invalid)?;
                    previous.debt = previous
                        .debt
                        .checked_sub(payload_debt)
                        .ok_or_else(invalid)?;
                    previous.buffer = 0;
                    previous.payload_bytes = None;
                    previous.payload_debt = 0;
                }
            } else {
                // ForwardSuper and internal calls retain their pre-existing
                // owner. Existing frame promotion can account that rare path;
                // it cannot reach the nonconstructible TypedArray.of builtin.
                entry.payload_bytes = None;
            }
        }
        Ok((callee, this, combined, new_target))
    }
}

#[cfg(test)]
#[path = "arguments_list_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "arguments_adoption_tests.rs"]
mod adoption_tests;
