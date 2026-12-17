use super::*;

// A JSON frame may retain the primitive while an action owns another copy.
// BigInt shares immutable storage, but each retained payload is admitted.
fn clone_bigint_payload(vm: &mut JsRuntime, value: &JsValue) -> Result<JsValue, Fault> {
    if let JsValue::BigInt(value) = value {
        vm.charge_bytes(value.owned_bytes())?;
    }
    Ok(value.clone())
}

#[derive(Clone, Debug)]
pub(super) struct StringifyOperation {
    value: JsValue,
    replacer: JsValue,
    space: JsValue,
    stage: u8,
    index: u32,
    length: u32,
    list: Option<Vec<Key>>,
    seen: BTreeSet<Key>,
    gap: Key,
    writer: Option<Writer>,
}
impl StringifyOperation {
    pub(super) fn new(value: JsValue, replacer: JsValue, space: JsValue) -> Self {
        Self {
            value,
            replacer,
            space,
            stage: 0,
            index: 0,
            length: 0,
            list: None,
            seen: BTreeSet::new(),
            gap: vec![],
            writer: None,
        }
    }
    pub(super) fn values(&self, visit: &mut impl FnMut(&JsValue)) {
        visit(&self.value);
        visit(&self.replacer);
        visit(&self.space);
        if let Some(writer) = &self.writer {
            visit(&writer.replacer);
            for frame in &writer.frames {
                match frame {
                    Frame::Value(f) => {
                        visit(&f.holder);
                        visit(&f.value);
                    }
                    Frame::Container(f) => visit(&f.value),
                }
            }
            for value in &writer.ancestors {
                visit(value);
            }
        }
    }
    pub(super) fn scratch_bytes(&self) -> usize {
        let list = self.list.as_ref().map_or(0, |items| {
            items.iter().map(|k| k.len() * 2 + 24).sum::<usize>()
        });
        let seen = self.seen.iter().map(|k| k.len() * 2 + 64).sum::<usize>();
        list + seen + self.gap.len() * 2 + self.writer.as_ref().map_or(0, Writer::scratch_bytes)
    }
    fn append_key(&mut self, vm: &mut JsRuntime, value: JsValue) -> Result<(), Fault> {
        let name = vm.coerce_string_key(&value)?;
        vm.charge(
            (name.len() as u64 + 1) * (1 + u64::from(self.seen.len().checked_ilog2().unwrap_or(0))),
        )?;
        if !self.seen.contains(&name) {
            vm.charge_bytes(name.len().saturating_mul(4) + 96)?;
            self.seen.insert(name.clone());
            self.list.as_mut().expect("property list").push(name);
        }
        Ok(())
    }
    pub(super) fn step(
        &mut self,
        vm: &mut JsRuntime,
        input: JsValue,
        host: &mut impl JsHost,
    ) -> Result<JsonAction, Fault> {
        match self.stage {
            0 => {
                if !vm.is_callable(&self.replacer)
                    && let JsValue::Object(id) = self.replacer
                    && let ObjectKind::Array(length) = vm.get_object(id)?.kind
                {
                    if u64::from(length) > vm.limits.heap_bytes as u64 / 8 {
                        return Err(JsError::Resource(
                            "JSON replacer length exceeds bounded iteration capacity".into(),
                        )
                        .into());
                    }
                    self.list = Some(vec![]);
                    self.length = length;
                    self.stage = 1;
                } else if !vm.is_callable(&self.replacer) && vm.is_proxy(&self.replacer) {
                    self.stage = 20;
                    return vm.proxy_json_request("jsonShape", self.replacer.clone(), false);
                } else {
                    self.stage = 4;
                }
            }
            20 => {
                // IsArray and LengthOfArrayLike of a Proxy replacer.
                if let (Some(length), _) = vm.proxy_json_shape(&input)? {
                    self.list = Some(vec![]);
                    self.length = length;
                    self.stage = 1;
                } else {
                    self.stage = 4;
                }
            }
            1 => {
                if self.index < self.length {
                    self.stage = 2;
                    let name = JsValue::string(self.index.to_string());
                    self.index += 1;
                    return Ok(JsonAction::Get(self.replacer.clone(), name));
                }
                self.stage = 4;
            }
            2 => {
                match input {
                    JsValue::String(_) | JsValue::Number(_) => self.append_key(vm, input)?,
                    JsValue::Object(id)
                        if matches!(
                            vm.get_object(id)?.kind,
                            ObjectKind::Boxed(JsValue::String(_) | JsValue::Number(_))
                        ) =>
                    {
                        self.stage = 3;
                        return Ok(JsonAction::String(JsValue::Object(id)));
                    }
                    _ => {}
                }
                self.stage = 1;
            }
            3 => {
                self.append_key(vm, input)?;
                self.stage = 1;
            }
            4 => {
                if let JsValue::Object(id) = self.space {
                    match vm.get_object(id)?.kind {
                        ObjectKind::Boxed(JsValue::Number(_)) => {
                            self.stage = 5;
                            return Ok(JsonAction::Primitive(self.space.clone(), "number"));
                        }
                        ObjectKind::Boxed(JsValue::String(_)) => {
                            self.stage = 6;
                            return Ok(JsonAction::String(self.space.clone()));
                        }
                        _ => {}
                    }
                }
                self.stage = 7;
            }
            5 => {
                self.space = JsValue::Number(vm.number_value(&input)?);
                self.stage = 7;
            }
            6 => {
                self.space = JsValue::String(vm.coerce_units(&input)?);
                self.stage = 7;
            }
            7 => {
                self.gap = match &self.space {
                    JsValue::Number(number) => vec![
                        32;
                        if number.is_nan() {
                            0
                        } else {
                            number.clamp(0.0, 10.0) as usize
                        }
                    ],
                    JsValue::String(text) => text.iter().take(10).copied().collect(),
                    _ => vec![],
                };
                let holder = vm.ordinary()?;
                let JsValue::Object(id) = holder else {
                    unreachable!()
                };
                vm.own_set(
                    id,
                    vec![],
                    std::mem::replace(&mut self.value, JsValue::Undefined),
                )?;
                vm.charge_bytes(256 + self.gap.len() * 2)?;
                self.writer = Some(Writer {
                    replacer: if vm.is_callable(&self.replacer) {
                        self.replacer.clone()
                    } else {
                        JsValue::Undefined
                    },
                    property_list: self.list.take().map(Arc::from),
                    gap: std::mem::take(&mut self.gap),
                    frames: vec![Frame::Value(ValueFrame::new(holder, vec![]))],
                    ancestors: vec![],
                    output: vec![],
                    pending: VecDeque::new(),
                    omitted: false,
                });
                self.seen.clear();
                self.replacer = JsValue::Undefined;
                self.space = JsValue::Undefined;
                self.stage = 8;
            }
            _ => {
                return self
                    .writer
                    .as_mut()
                    .expect("JSON writer")
                    .step(vm, input, host);
            }
        }
        Ok(JsonAction::Continue)
    }
}

#[derive(Clone, Debug)]
struct Writer {
    replacer: JsValue,
    property_list: Option<Arc<[Key]>>,
    gap: Key,
    frames: Vec<Frame>,
    ancestors: Vec<JsValue>,
    output: Key,
    pending: VecDeque<Emission>,
    omitted: bool,
}
#[derive(Clone, Debug)]
enum Frame {
    Value(ValueFrame),
    Container(Container),
}
#[derive(Clone, Debug)]
struct ValueFrame {
    holder: JsValue,
    name: Key,
    value: JsValue,
    stage: ValueStage,
}
#[derive(Clone, Copy, Debug)]
enum ValueStage {
    Read,
    ReadDone,
    ToJsonDone,
    CallToJsonDone,
    Replacer,
    ReplacerDone,
    Unbox,
    NumberDone,
    StringDone,
    Emit,
    ProxyShapeDone,
}
impl ValueFrame {
    fn new(holder: JsValue, name: Key) -> Self {
        Self {
            holder,
            name,
            value: JsValue::Undefined,
            stage: ValueStage::Read,
        }
    }
}
#[derive(Clone, Debug)]
struct Container {
    value: JsValue,
    keys: Arc<[Key]>,
    length: Option<u32>,
    index: usize,
    emitted: usize,
}
#[derive(Clone, Debug)]
struct Emission {
    text: Arc<[u16]>,
    index: usize,
    quoted: bool,
    started: bool,
}

impl Writer {
    fn scratch_bytes(&self) -> usize {
        self.output.capacity() * 2
            + self.gap.capacity() * 2
            + self.ancestors.capacity() * 24
            + self
                .property_list
                .as_ref()
                .map_or(0, |k| k.iter().map(|k| 24 + k.len() * 2).sum())
            + self
                .frames
                .iter()
                .map(|f| {
                    128 + match f {
                        Frame::Value(v) => v.name.len() * 2,
                        Frame::Container(c) => c.keys.iter().map(|k| 24 + k.len() * 2).sum(),
                    }
                })
                .sum::<usize>()
            + self
                .pending
                .iter()
                .map(|e| 48 + e.text.len() * 2)
                .sum::<usize>()
    }
    fn queue(&mut self, vm: &mut JsRuntime, text: Arc<[u16]>, quoted: bool) -> Result<(), Fault> {
        vm.charge_bytes(text.len().saturating_mul(2) + 48)?;
        self.pending.push_back(Emission {
            text,
            index: 0,
            quoted,
            started: false,
        });
        Ok(())
    }
    fn raw(&mut self, vm: &mut JsRuntime, text: &str) -> Result<(), Fault> {
        self.queue(vm, key(text).into(), false)
    }
    fn indent(&mut self, vm: &mut JsRuntime, depth: usize) -> Result<(), Fault> {
        self.raw(vm, "\n")?;
        vm.charge_bytes(self.gap.len().saturating_mul(depth).saturating_mul(2))?;
        self.queue(vm, self.gap.repeat(depth).into(), false)
    }
    fn prefix(&mut self, vm: &mut JsRuntime, name: &[u16]) -> Result<(), Fault> {
        let depth = self.frames.len();
        if let Some(Frame::Container(parent)) = self.frames.last_mut() {
            let comma = parent.emitted > 0;
            let array = parent.length.is_some();
            parent.emitted += 1;
            if comma {
                self.raw(vm, ",")?;
            }
            if !self.gap.is_empty() {
                self.indent(vm, depth)?;
            }
            if !array {
                vm.charge_bytes(name.len().saturating_mul(2))?;
                self.queue(vm, name.to_vec().into(), true)?;
                self.raw(vm, if self.gap.is_empty() { ":" } else { ": " })?;
            }
        }
        Ok(())
    }
    fn drain(&mut self, vm: &mut JsRuntime) -> Result<(), Fault> {
        let mut work = 128;
        while work > 0 {
            let Some(front) = self.pending.front_mut() else {
                break;
            };
            let mut units = [0u16; 6];
            let count = if front.quoted && !front.started {
                front.started = true;
                units[0] = 34;
                1
            } else if front.index == front.text.len() {
                let quoted = front.quoted;
                self.pending.pop_front();
                if quoted {
                    units[0] = 34;
                    1
                } else {
                    continue;
                }
            } else {
                let at = front.index;
                let unit = front.text[at];
                front.index += 1;
                if !front.quoted {
                    units[0] = unit;
                    1
                } else if matches!(unit, 34 | 92) {
                    units[0] = 92;
                    units[1] = unit;
                    2
                } else if matches!(unit, 8 | 9 | 10 | 12 | 13) {
                    units[0] = 92;
                    units[1] = match unit {
                        8 => 98,
                        9 => 116,
                        10 => 110,
                        12 => 102,
                        _ => 114,
                    };
                    2
                } else if unit < 32
                    || (0xd800..=0xdbff).contains(&unit)
                        && !front
                            .text
                            .get(at + 1)
                            .is_some_and(|u| (0xdc00..=0xdfff).contains(u))
                    || (0xdc00..=0xdfff).contains(&unit)
                        && !(at > 0 && (0xd800..=0xdbff).contains(&front.text[at - 1]))
                {
                    units[0] = 92;
                    units[1] = 117;
                    for i in 0..4 {
                        let n = (unit >> (12 - i * 4)) & 15;
                        units[i + 2] = if n < 10 { 48 + n } else { 87 + n };
                    }
                    6
                } else {
                    units[0] = unit;
                    1
                }
            };
            vm.charge_category(count as u64, ChargeKind::String)?;
            reserve_units(vm, &mut self.output, count)?;
            self.output.extend_from_slice(&units[..count]);
            work -= 1;
        }
        Ok(())
    }
    fn step(
        &mut self,
        vm: &mut JsRuntime,
        input: JsValue,
        host: &mut impl JsHost,
    ) -> Result<JsonAction, Fault> {
        if !self.pending.is_empty() {
            self.drain(vm)?;
            return Ok(JsonAction::Continue);
        }
        let Some(frame) = self.frames.pop() else {
            return Ok(JsonAction::Done(if self.omitted {
                JsValue::Undefined
            } else {
                JsValue::utf16(std::mem::take(&mut self.output))
            }));
        };
        match frame {
            Frame::Container(mut container) => {
                let count = container
                    .length
                    .map_or(container.keys.len(), |n| n as usize);
                if container.index < count {
                    let name = if container.length.is_some() {
                        key(&container.index.to_string())
                    } else {
                        container.keys[container.index].clone()
                    };
                    container.index += 1;
                    let value = container.value.clone();
                    vm.charge_bytes(128 + name.len() * 2)?;
                    self.frames.push(Frame::Container(container));
                    self.frames.push(Frame::Value(ValueFrame::new(value, name)));
                } else {
                    if container.emitted > 0 && !self.gap.is_empty() {
                        self.indent(vm, self.frames.len())?;
                    }
                    self.raw(vm, if container.length.is_some() { "]" } else { "}" })?;
                    self.ancestors.pop();
                }
                Ok(JsonAction::Continue)
            }
            Frame::Value(mut frame) => {
                let mut input = Some(input);
                loop {
                    let action = match frame.stage {
                        ValueStage::Read => {
                            frame.stage = ValueStage::ReadDone;
                            Some(JsonAction::Get(
                                frame.holder.clone(),
                                JsValue::utf16(frame.name.clone()),
                            ))
                        }
                        ValueStage::ReadDone => {
                            frame.value = input.take().expect("JSON read result");
                            if is_object(&frame.value) || matches!(frame.value, JsValue::BigInt(_))
                            {
                                frame.stage = ValueStage::ToJsonDone;
                                Some(JsonAction::Get(
                                    clone_bigint_payload(vm, &frame.value)?,
                                    JsValue::string("toJSON"),
                                ))
                            } else {
                                frame.stage = ValueStage::Replacer;
                                None
                            }
                        }
                        ValueStage::ToJsonDone => {
                            let function = input.take().expect("toJSON property");
                            if vm.is_callable(&function) {
                                frame.stage = ValueStage::CallToJsonDone;
                                Some(JsonAction::Call(
                                    function,
                                    clone_bigint_payload(vm, &frame.value)?,
                                    vec![JsValue::utf16(frame.name.clone())],
                                ))
                            } else {
                                frame.stage = ValueStage::Replacer;
                                None
                            }
                        }
                        ValueStage::CallToJsonDone => {
                            frame.value = input.take().expect("toJSON result");
                            frame.stage = ValueStage::Replacer;
                            None
                        }
                        ValueStage::Replacer => {
                            if vm.is_callable(&self.replacer) {
                                frame.stage = ValueStage::ReplacerDone;
                                Some(JsonAction::Call(
                                    self.replacer.clone(),
                                    frame.holder.clone(),
                                    vec![
                                        JsValue::utf16(frame.name.clone()),
                                        clone_bigint_payload(vm, &frame.value)?,
                                    ],
                                ))
                            } else {
                                frame.stage = ValueStage::Unbox;
                                None
                            }
                        }
                        ValueStage::ReplacerDone => {
                            frame.value = input.take().expect("replacer result");
                            frame.stage = ValueStage::Unbox;
                            None
                        }
                        ValueStage::Unbox => {
                            frame.stage = ValueStage::Emit;
                            if let JsValue::Object(id) = frame.value {
                                match &vm.get_object(id)?.kind {
                                    ObjectKind::Boxed(JsValue::Number(_)) => {
                                        frame.stage = ValueStage::NumberDone;
                                        Some(JsonAction::Primitive(frame.value.clone(), "number"))
                                    }
                                    ObjectKind::Boxed(JsValue::String(_)) => {
                                        frame.stage = ValueStage::StringDone;
                                        Some(JsonAction::String(frame.value.clone()))
                                    }
                                    ObjectKind::Boxed(JsValue::BigInt(value)) => {
                                        let bytes = value.owned_bytes();
                                        vm.charge_bytes(bytes)?;
                                        let ObjectKind::Boxed(JsValue::BigInt(value)) =
                                            &vm.get_object(id)?.kind
                                        else {
                                            unreachable!()
                                        };
                                        frame.value = JsValue::BigInt(value.clone());
                                        None
                                    }
                                    ObjectKind::Boxed(JsValue::Boolean(value)) => {
                                        frame.value = JsValue::Boolean(*value);
                                        None
                                    }
                                    _ => None,
                                }
                            } else {
                                None
                            }
                        }
                        ValueStage::NumberDone => {
                            frame.value = JsValue::Number(
                                vm.number_value(&input.take().expect("number conversion"))?,
                            );
                            frame.stage = ValueStage::Emit;
                            None
                        }
                        ValueStage::StringDone => {
                            frame.value = JsValue::String(
                                vm.coerce_units(&input.take().expect("string conversion"))?,
                            );
                            frame.stage = ValueStage::Emit;
                            None
                        }
                        ValueStage::Emit => {
                            if vm.is_proxy(&frame.value) && !vm.is_callable(&frame.value) {
                                frame.stage = ValueStage::ProxyShapeDone;
                                let keys = self.property_list.is_none();
                                Some(vm.proxy_json_request(
                                    "jsonShape",
                                    frame.value.clone(),
                                    keys,
                                )?)
                            } else {
                                return self.emit_value(vm, frame, host, None);
                            }
                        }
                        ValueStage::ProxyShapeDone => {
                            let shape =
                                vm.proxy_json_shape(&input.take().expect("Proxy JSON shape"))?;
                            return self.emit_value(vm, frame, host, Some(shape));
                        }
                    };
                    if let Some(action) = action {
                        self.frames.push(Frame::Value(frame));
                        return Ok(action);
                    }
                }
            }
        }
    }
    fn emit_value(
        &mut self,
        vm: &mut JsRuntime,
        frame: ValueFrame,
        host: &mut impl JsHost,
        shape: Option<(Option<u32>, Vec<Key>)>,
    ) -> Result<JsonAction, Fault> {
        if matches!(frame.value, JsValue::BigInt(_)) {
            return Err(
                JsException::type_error("BigInt value cannot be serialized as JSON").into(),
            );
        }
        if matches!(frame.value, JsValue::Undefined | JsValue::Symbol(_))
            || vm.is_callable(&frame.value)
        {
            if let Some(Frame::Container(parent)) = self.frames.last() {
                if parent.length.is_some() {
                    self.prefix(vm, &frame.name)?;
                    self.raw(vm, "null")?;
                }
            } else {
                self.omitted = true;
            }
            return Ok(JsonAction::Continue);
        }
        if is_object(&frame.value) {
            vm.charge(self.ancestors.len() as u64 + 1)?;
            if self.ancestors.contains(&frame.value) {
                return Err(JsException::type_error("cyclic value in JSON.stringify").into());
            }
            if self.ancestors.len() >= vm.limits.frames.min(256) {
                return Err(
                    JsError::Resource("JSON.stringify nesting exceeds depth limit".into()).into(),
                );
            }
            let (shape_length, shape_keys) = match shape {
                Some((length, keys)) => (length, Some(keys)),
                None => (None, None),
            };
            let length = if shape_length.is_some() {
                shape_length
            } else if let JsValue::Object(id) = frame.value
                && let ObjectKind::Array(length) = vm.get_object(id)?.kind
            {
                Some(length)
            } else {
                None
            };
            if length.is_some_and(|n| u64::from(n) > vm.limits.heap_bytes as u64 / 8) {
                return Err(JsError::Resource(
                    "JSON array length exceeds bounded iteration capacity".into(),
                )
                .into());
            }
            let keys = if length.is_some() {
                Arc::from([])
            } else if let Some(keys) = &self.property_list {
                keys.clone()
            } else if let Some(keys) = shape_keys {
                keys.into()
            } else {
                vm.json_keys(&frame.value, host)?.into()
            };
            self.prefix(vm, &frame.name)?;
            self.raw(vm, if length.is_some() { "[" } else { "{" })?;
            vm.charge_bytes(152)?;
            self.ancestors.push(frame.value.clone());
            self.frames.push(Frame::Container(Container {
                value: frame.value,
                keys,
                length,
                index: 0,
                emitted: 0,
            }));
        } else {
            self.prefix(vm, &frame.name)?;
            match frame.value {
                JsValue::Null => self.raw(vm, "null")?,
                JsValue::Boolean(value) => self.raw(vm, if value { "true" } else { "false" })?,
                JsValue::Number(value) => self.raw(
                    vm,
                    &if value.is_finite() {
                        number_string(value)
                    } else {
                        "null".into()
                    },
                )?,
                JsValue::String(value) => self.queue(vm, value, true)?,
                _ => return Err(JsError::Internal("unsupported JSON primitive".into()).into()),
            }
        }
        Ok(JsonAction::Continue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_growth_cannot_allocate_capacity_after_heap_admission_fails() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let mut output = Vec::new();
        reserve_units(&mut vm, &mut output, 128).unwrap();
        output.resize(128, 32);
        let mut writer = Writer {
            replacer: JsValue::Undefined,
            property_list: None,
            gap: vec![],
            frames: vec![],
            ancestors: vec![],
            output,
            pending: VecDeque::new(),
            omitted: false,
        };
        writer.raw(&mut vm, "x").unwrap();
        vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 255;
        assert!(matches!(
            writer.drain(&mut vm),
            Err(Fault::Fatal(JsError::Resource(message))) if message == "accounted heap exhausted"
        ));
        assert_eq!(writer.output.len(), 128);
        assert_eq!(writer.output.capacity(), 128);
    }
}
