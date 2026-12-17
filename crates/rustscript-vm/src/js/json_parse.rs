use super::*;

#[derive(Clone, Debug)]
pub(super) struct ParseOperation {
    source: JsValue,
    reviver: JsValue,
    stage: u8,
    parser: Option<Parser>,
    walk: Option<Walk>,
}
impl ParseOperation {
    pub(super) fn new(source: JsValue, reviver: JsValue) -> Self {
        Self {
            source,
            reviver,
            stage: 0,
            parser: None,
            walk: None,
        }
    }
    pub(super) fn values(&self, visit: &mut impl FnMut(&JsValue)) {
        visit(&self.source);
        visit(&self.reviver);
        if let Some(parser) = &self.parser {
            if let Some(value) = &parser.result {
                visit(value);
            }
            for frame in &parser.frames {
                visit(&frame.object);
            }
        }
        if let Some(walk) = &self.walk {
            for frame in &walk.frames {
                visit(&frame.holder);
                visit(&frame.value);
            }
        }
    }
    pub(super) fn scratch_bytes(&self) -> usize {
        let parser = self.parser.as_ref().map_or(0, |p| {
            p.text.len() * 2
                + p.frames
                    .iter()
                    .map(|f| 96 + f.name.capacity() * 2)
                    .sum::<usize>()
                + match &p.token {
                    Some(Token::String { units, .. }) => units.capacity() * 2,
                    _ => 0,
                }
        });
        parser
            + self.walk.as_ref().map_or(0, |w| {
                w.frames
                    .iter()
                    .map(|f| {
                        128 + f.name.len() * 2
                            + f.keys.iter().map(|k| k.len() * 2 + 24).sum::<usize>()
                    })
                    .sum()
            })
    }
    pub(super) fn step(
        &mut self,
        vm: &mut JsRuntime,
        input: JsValue,
        host: &mut impl JsHost,
    ) -> Result<JsonAction, Fault> {
        match self.stage {
            0 => {
                self.stage = 1;
                Ok(JsonAction::String(std::mem::replace(
                    &mut self.source,
                    JsValue::Undefined,
                )))
            }
            1 => {
                let text = vm.coerce_units(&input)?;
                vm.charge_bytes(text.len().saturating_mul(2))?;
                self.parser = Some(Parser {
                    text,
                    position: 0,
                    frames: Vec::new(),
                    token: None,
                    result: None,
                });
                self.source = JsValue::Undefined;
                self.stage = 2;
                Ok(JsonAction::Continue)
            }
            2 => {
                let Some(result) = self.parser.as_mut().expect("JSON parser").step(vm)? else {
                    return Ok(JsonAction::Continue);
                };
                self.parser = None;
                if !vm.is_callable(&self.reviver) {
                    return Ok(JsonAction::Done(result));
                }
                let root = vm.ordinary()?;
                let JsValue::Object(id) = root else {
                    unreachable!()
                };
                vm.own_set(id, vec![], result)?;
                vm.charge_bytes(128)?;
                self.walk = Some(Walk {
                    frames: vec![WalkFrame::new(root, vec![])],
                });
                self.stage = 3;
                Ok(JsonAction::Continue)
            }
            _ => self
                .walk
                .as_mut()
                .expect("JSON walk")
                .step(vm, input, &self.reviver, host),
        }
    }
}

#[derive(Clone, Debug)]
struct Parser {
    text: Arc<[u16]>,
    position: usize,
    frames: Vec<ParseFrame>,
    token: Option<Token>,
    result: Option<JsValue>,
}
#[derive(Clone, Debug)]
struct ParseFrame {
    object: JsValue,
    kind: ParseKind,
    name: Key,
}
#[derive(Clone, Copy, Debug)]
enum ParseKind {
    ArrayValue(bool),
    ArrayComma,
    ObjectKey(bool),
    ObjectColon,
    ObjectValue,
    ObjectComma,
}
#[derive(Clone, Debug)]
enum Token {
    String {
        units: Vec<u16>,
        key: bool,
        escape: Escape,
    },
    Number {
        start: usize,
    },
}
#[derive(Clone, Copy, Debug)]
enum Escape {
    None,
    Slash,
    Unicode(u16, u8),
}

impl Parser {
    fn error(&self) -> Fault {
        JsException::new(
            "SyntaxError",
            format!("invalid JSON at UTF-16 offset {}", self.position),
        )
        .into()
    }
    fn accept(&mut self, vm: &mut JsRuntime, value: JsValue) -> Result<(), Fault> {
        let Some(frame) = self.frames.last_mut() else {
            self.result = Some(value);
            return Ok(());
        };
        let JsValue::Object(id) = frame.object else {
            unreachable!()
        };
        vm.charge(vm.get_object(id)?.properties.len() as u64 + 1)?;
        match frame.kind {
            ParseKind::ArrayValue(_) => {
                let ObjectKind::Array(length) = vm.get_object(id)?.kind else {
                    unreachable!()
                };
                vm.own_set(id, key(&length.to_string()), value)?;
                frame.kind = ParseKind::ArrayComma;
            }
            ParseKind::ObjectValue => {
                vm.own_set(id, std::mem::take(&mut frame.name), value)?;
                frame.kind = ParseKind::ObjectComma;
            }
            _ => return Err(self.error()),
        }
        Ok(())
    }
    fn close(&mut self, vm: &mut JsRuntime) -> Result<(), Fault> {
        let frame = self.frames.pop().expect("JSON container");
        self.position += 1;
        self.accept(vm, frame.object)
    }
    fn step(&mut self, vm: &mut JsRuntime) -> Result<Option<JsValue>, Fault> {
        let mut remaining: usize = 128;
        while remaining > 0 {
            vm.charge(1)?;
            if let Some(token) = self.token.take() {
                match token {
                    Token::String {
                        mut units,
                        key: is_key,
                        mut escape,
                    } => {
                        let Some(&unit) = self.text.get(self.position) else {
                            return Err(self.error());
                        };
                        self.position += 1;
                        remaining -= 1;
                        let mut decoded = None;
                        match escape {
                            Escape::None if unit == 34 => {
                                if is_key {
                                    let frame = self.frames.last_mut().expect("JSON object");
                                    frame.name = units;
                                    frame.kind = ParseKind::ObjectColon;
                                } else {
                                    self.accept(vm, JsValue::utf16(units))?;
                                }
                                continue;
                            }
                            Escape::None if unit == 92 => escape = Escape::Slash,
                            Escape::None if unit < 32 => return Err(self.error()),
                            Escape::None => decoded = Some(unit),
                            Escape::Slash => {
                                escape = Escape::None;
                                decoded = Some(match unit {
                                    34 | 47 | 92 => unit,
                                    98 => 8,
                                    102 => 12,
                                    110 => 10,
                                    114 => 13,
                                    116 => 9,
                                    117 => {
                                        escape = Escape::Unicode(0, 0);
                                        0
                                    }
                                    _ => return Err(self.error()),
                                });
                                if unit == 117 {
                                    decoded = None;
                                }
                            }
                            Escape::Unicode(value, digits) => {
                                let digit = match unit {
                                    48..=57 => unit - 48,
                                    65..=70 => unit - 55,
                                    97..=102 => unit - 87,
                                    _ => return Err(self.error()),
                                };
                                let value = value * 16 + digit;
                                if digits == 3 {
                                    decoded = Some(value);
                                    escape = Escape::None;
                                } else {
                                    escape = Escape::Unicode(value, digits + 1);
                                }
                            }
                        }
                        if let Some(unit) = decoded {
                            reserve_units(vm, &mut units, 1)?;
                            units.push(unit);
                        }
                        self.token = Some(Token::String {
                            units,
                            key: is_key,
                            escape,
                        });
                    }
                    Token::Number { start } => {
                        if self
                            .text
                            .get(self.position)
                            .is_some_and(|u| matches!(u, 48..=57 | 43 | 45 | 46 | 69 | 101))
                        {
                            self.position += 1;
                            remaining -= 1;
                            if self.position - start > 4096 {
                                return Err(JsError::Resource(
                                    "JSON number token exceeds bounded parsing capacity".into(),
                                )
                                .into());
                            }
                            self.token = Some(Token::Number { start });
                        } else {
                            let units = &self.text[start..self.position];
                            if !valid_number(units) {
                                return Err(self.error());
                            }
                            vm.charge(units.len() as u64)?;
                            vm.charge_bytes(units.len())?;
                            let text = units.iter().map(|u| *u as u8 as char).collect::<String>();
                            let number = text.parse::<f64>().map_err(|_| self.error())?;
                            self.accept(vm, JsValue::Number(number))?;
                        }
                    }
                }
                continue;
            }
            let Some(&unit) = self.text.get(self.position) else {
                return if self.frames.is_empty() {
                    self.result.clone().map(Some).ok_or_else(|| self.error())
                } else {
                    Err(self.error())
                };
            };
            if matches!(unit, 9 | 10 | 13 | 32) {
                self.position += 1;
                remaining -= 1;
                continue;
            }
            if self.result.is_some() && self.frames.is_empty() {
                return Err(self.error());
            }
            if let Some(frame) = self.frames.last_mut() {
                match frame.kind {
                    ParseKind::ObjectKey(allow_end) => {
                        if unit == 125 && allow_end {
                            self.close(vm)?;
                            remaining -= 1;
                            continue;
                        }
                        if unit != 34 {
                            return Err(self.error());
                        }
                        self.position += 1;
                        remaining -= 1;
                        self.token = Some(Token::String {
                            units: vec![],
                            key: true,
                            escape: Escape::None,
                        });
                        continue;
                    }
                    ParseKind::ObjectColon => {
                        if unit != 58 {
                            return Err(self.error());
                        }
                        frame.kind = ParseKind::ObjectValue;
                        self.position += 1;
                        remaining -= 1;
                        continue;
                    }
                    ParseKind::ObjectComma => {
                        if unit == 125 {
                            self.close(vm)?;
                            remaining -= 1;
                            continue;
                        }
                        if unit != 44 {
                            return Err(self.error());
                        }
                        frame.kind = ParseKind::ObjectKey(false);
                        self.position += 1;
                        remaining -= 1;
                        continue;
                    }
                    ParseKind::ArrayComma => {
                        if unit == 93 {
                            self.close(vm)?;
                            remaining -= 1;
                            continue;
                        }
                        if unit != 44 {
                            return Err(self.error());
                        }
                        frame.kind = ParseKind::ArrayValue(false);
                        self.position += 1;
                        remaining -= 1;
                        continue;
                    }
                    ParseKind::ArrayValue(true) if unit == 93 => {
                        self.close(vm)?;
                        remaining -= 1;
                        continue;
                    }
                    _ => {}
                }
            }
            match unit {
                123 | 91 => {
                    if self.frames.len() >= vm.limits.frames.min(256) {
                        return Err(
                            JsError::Resource("JSON nesting exceeds depth limit".into()).into()
                        );
                    }
                    vm.charge_bytes(96)?;
                    let (object, kind) = if unit == 123 {
                        (vm.ordinary()?, ParseKind::ObjectKey(true))
                    } else {
                        (
                            vm.object(ObjectKind::Array(0), Some(vm.array_prototype))?,
                            ParseKind::ArrayValue(true),
                        )
                    };
                    self.frames.push(ParseFrame {
                        object,
                        kind,
                        name: vec![],
                    });
                    self.position += 1;
                    remaining -= 1;
                }
                34 => {
                    self.position += 1;
                    remaining -= 1;
                    self.token = Some(Token::String {
                        units: vec![],
                        key: false,
                        escape: Escape::None,
                    });
                }
                45 | 48..=57 => {
                    self.token = Some(Token::Number {
                        start: self.position,
                    })
                }
                116 | 102 | 110 => {
                    let (literal, value) = match unit {
                        116 => ("true", JsValue::Boolean(true)),
                        102 => ("false", JsValue::Boolean(false)),
                        _ => ("null", JsValue::Null),
                    };
                    if self.text.get(self.position..self.position + literal.len())
                        != Some(key(literal).as_slice())
                    {
                        return Err(self.error());
                    }
                    vm.charge(literal.len() as u64)?;
                    self.position += literal.len();
                    remaining = remaining.saturating_sub(literal.len());
                    self.accept(vm, value)?;
                }
                _ => return Err(self.error()),
            }
        }
        Ok(None)
    }
}

fn valid_number(units: &[u16]) -> bool {
    let mut i = 0;
    if units.first() == Some(&45) {
        i += 1;
    }
    match units.get(i) {
        Some(48) => i += 1,
        Some(49..=57) => {
            i += 1;
            while units.get(i).is_some_and(|u| matches!(u, 48..=57)) {
                i += 1;
            }
        }
        _ => return false,
    }
    if units.get(i) == Some(&46) {
        i += 1;
        let start = i;
        while units.get(i).is_some_and(|u| matches!(u, 48..=57)) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if units.get(i).is_some_and(|u| matches!(u, 69 | 101)) {
        i += 1;
        if units.get(i).is_some_and(|u| matches!(u, 43 | 45)) {
            i += 1;
        }
        let start = i;
        while units.get(i).is_some_and(|u| matches!(u, 48..=57)) {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == units.len()
}

#[derive(Clone, Debug)]
struct Walk {
    frames: Vec<WalkFrame>,
}
#[derive(Clone, Debug)]
struct WalkFrame {
    holder: JsValue,
    name: Key,
    value: JsValue,
    stage: u8,
    keys: Vec<Key>,
    length: Option<u32>,
    index: usize,
}
impl WalkFrame {
    fn new(holder: JsValue, name: Key) -> Self {
        Self {
            holder,
            name,
            value: JsValue::Undefined,
            stage: 0,
            keys: vec![],
            length: None,
            index: 0,
        }
    }
}
impl Walk {
    fn step(
        &mut self,
        vm: &mut JsRuntime,
        input: JsValue,
        reviver: &JsValue,
        host: &mut impl JsHost,
    ) -> Result<JsonAction, Fault> {
        let frame = self.frames.last_mut().expect("reviver frame");
        match frame.stage {
            0 => {
                frame.stage = 1;
                return Ok(JsonAction::Get(
                    frame.holder.clone(),
                    JsValue::utf16(frame.name.clone()),
                ));
            }
            1 => {
                frame.value = input;
                if vm.is_proxy(&frame.value) {
                    frame.stage = 5;
                    return vm.proxy_json_request("jsonShape", frame.value.clone(), true);
                }
                if is_object(&frame.value) {
                    if let JsValue::Object(id) = frame.value
                        && let ObjectKind::Array(length) = vm.get_object(id)?.kind
                    {
                        frame.length = Some(length);
                    } else {
                        frame.keys = vm.json_keys(&frame.value, host)?;
                    }
                }
                frame.stage = 2;
            }
            3 => {
                let name = if frame.length.is_some() {
                    key(&(frame.index - 1).to_string())
                } else {
                    frame.keys[frame.index - 1].clone()
                };
                if vm.is_proxy(&frame.value) {
                    // [[Delete]] and CreateDataProperty run the Proxy's traps;
                    // their Boolean results are ignored, abrupt ones are not.
                    frame.stage = 6;
                    return vm.proxy_json_update(frame.value.clone(), name, input);
                }
                if matches!(input, JsValue::Undefined) {
                    vm.delete(&frame.value, &name.into(), host)?;
                } else {
                    vm.json_define_data(&frame.value, name, input, host)?;
                }
                frame.stage = 2;
            }
            4 => {
                self.frames.pop();
                if self.frames.is_empty() {
                    return Ok(JsonAction::Done(input));
                }
                return self.step(vm, input, reviver, host);
            }
            5 => {
                let (length, keys) = vm.proxy_json_shape(&input)?;
                frame.length = length;
                frame.keys = keys;
                frame.stage = 2;
            }
            6 => frame.stage = 2,
            _ => unreachable!(),
        }
        let frame = self.frames.last_mut().expect("reviver frame");
        let count = frame.length.map_or(frame.keys.len(), |n| n as usize);
        if frame.index < count {
            let name = if frame.length.is_some() {
                key(&frame.index.to_string())
            } else {
                frame.keys[frame.index].clone()
            };
            frame.index += 1;
            frame.stage = 3;
            let object = frame.value.clone();
            if self.frames.len() >= vm.limits.frames.min(256) {
                return Err(
                    JsError::Resource("JSON reviver nesting exceeds depth limit".into()).into(),
                );
            }
            vm.charge_bytes(128 + name.len() * 2)?;
            self.frames.push(WalkFrame::new(object, name));
            Ok(JsonAction::Continue)
        } else {
            frame.stage = 4;
            Ok(JsonAction::Call(
                reviver.clone(),
                frame.holder.clone(),
                vec![JsValue::utf16(frame.name.clone()), frame.value.clone()],
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_growth_requires_room_for_spare_capacity_before_allocation() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let mut parser = Parser {
            text: key(&format!("\"{}\"", "a".repeat(129))).into(),
            position: 0,
            frames: vec![],
            token: None,
            result: None,
        };
        assert!(parser.step(&mut vm).unwrap().is_none());
        let Some(Token::String { units, .. }) = &parser.token else {
            panic!("expected a partially decoded token");
        };
        assert_eq!(units.len(), 127);
        assert_eq!(units.capacity(), 128);
        // Two appended characters would cost only four bytes under the old
        // accounting. Doubling this token actually needs another 256 bytes.
        vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 255;
        assert!(matches!(
            parser.step(&mut vm),
            Err(Fault::Fatal(JsError::Resource(message))) if message == "accounted heap exhausted"
        ));
        assert!(parser.result.is_none());
    }
}
