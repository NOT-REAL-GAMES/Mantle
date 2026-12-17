//! JSON work is invocation-local and driven by verified bytecode. Native steps
//! never call guest code: reads, coercions and callbacks return to VM frames.
use super::*;
// JSON property lists and source/output buffers contain strings only.
type Key = Vec<u16>;

#[path = "json_parse.rs"]
mod parse;
#[path = "json_stringify.rs"]
mod stringify;

/// Admit the entire next allocation before growing a token/output buffer.
/// Charging only appended units misses Vec's geometric spare capacity until GC.
fn reserve_units(vm: &mut JsRuntime, units: &mut Vec<u16>, additional: usize) -> Result<(), Fault> {
    let capacity_error = || JsError::Resource("JSON buffer capacity exhausted".into());
    let required = units
        .len()
        .checked_add(additional)
        .ok_or_else(capacity_error)?;
    let old_capacity = units.capacity();
    if required <= old_capacity {
        return Ok(());
    }
    let capacity = old_capacity
        .checked_mul(2)
        .ok_or_else(capacity_error)?
        .max(64)
        .max(required);
    let bytes = (capacity - old_capacity)
        .checked_mul(std::mem::size_of::<u16>())
        .ok_or_else(capacity_error)?;
    vm.charge_bytes(bytes)?;
    units
        .try_reserve_exact(capacity - units.len())
        .map_err(|_| capacity_error())?;
    // Allocators may provide more capacity than requested. Keep accounting
    // accurate even on such a target; the planned allocation was admitted first.
    if units.capacity() > capacity {
        vm.charge_bytes((units.capacity() - capacity) * std::mem::size_of::<u16>())?;
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) enum JsonAction {
    Done(JsValue),
    Continue,
    Get(JsValue, JsValue),
    Call(JsValue, JsValue, Vec<JsValue>),
    Primitive(JsValue, &'static str),
    String(JsValue),
}

impl JsonAction {
    fn tag(&self) -> u8 {
        match self {
            Self::Done(_) => 0,
            Self::Continue => 1,
            Self::Get(..) => 2,
            Self::Call(_, _, args) if args.len() <= 2 => 3 + args.len() as u8,
            // Proxy internal-method requests carry three or four arguments.
            Self::Call(_, _, args) => 5 + args.len() as u8,
            Self::Primitive(..) => 6,
            Self::String(..) => 7,
        }
    }
    fn field(&self, index: usize) -> JsValue {
        match self {
            Self::Done(value) | Self::String(value) if index == 0 => value.clone(),
            Self::Get(object, _) | Self::Primitive(object, _) if index == 0 => object.clone(),
            Self::Get(_, name) if index == 1 => name.clone(),
            Self::Primitive(_, hint) if index == 1 => JsValue::string(hint),
            Self::Call(function, _, _) if index == 0 => function.clone(),
            Self::Call(_, receiver, _) if index == 1 => receiver.clone(),
            Self::Call(_, _, args) if index >= 2 => {
                args.get(index - 2).cloned().unwrap_or(JsValue::Undefined)
            }
            _ => JsValue::Undefined,
        }
    }
    fn values(&self, visit: &mut impl FnMut(&JsValue)) {
        match self {
            Self::Done(value) | Self::Primitive(value, _) | Self::String(value) => visit(value),
            Self::Get(object, name) => {
                visit(object);
                visit(name);
            }
            Self::Call(function, receiver, args) => {
                visit(function);
                visit(receiver);
                for value in args {
                    visit(value);
                }
            }
            Self::Continue => {}
        }
    }
}

#[derive(Clone, Debug)]
enum JsonOperation {
    Parse(parse::ParseOperation),
    Stringify(stringify::StringifyOperation),
    Date { object: JsValue, stage: u8 },
}

#[derive(Clone, Debug)]
pub(super) struct JsonState {
    operation: JsonOperation,
    action: JsonAction,
}

impl JsonState {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        self.values(&mut |value| pending.value(value));
    }
    fn values(&self, visit: &mut impl FnMut(&JsValue)) {
        self.action.values(visit);
        match &self.operation {
            JsonOperation::Parse(operation) => operation.values(visit),
            JsonOperation::Stringify(operation) => operation.values(visit),
            JsonOperation::Date { object, .. } => visit(object),
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        let mut bytes: usize = 256;
        self.values(&mut |value| bytes = bytes.saturating_add(value_bytes(value)));
        bytes.saturating_add(match &self.operation {
            JsonOperation::Parse(operation) => operation.scratch_bytes(),
            JsonOperation::Stringify(operation) => operation.scratch_bytes(),
            JsonOperation::Date { .. } => 0,
        })
    }
}

impl JsRuntime {
    pub(super) fn install_json(&mut self) -> Result<(), JsError> {
        let object = self.object(ObjectKind::Ordinary, Some(self.object_prototype))?;
        let JsValue::Object(id) = object else {
            unreachable!()
        };
        self.method(id, "parse", "JSON.parse")?;
        self.method(id, "stringify", "JSON.stringify")?;
        self.define_global("JSON", object);
        self.method(self.date_prototype, "toJSON", "Date.prototype.toJSON")?;
        Ok(())
    }
    pub(super) fn is_json_builtin(name: &str) -> bool {
        matches!(
            name,
            "JSON.parse" | "JSON.stringify" | "Date.prototype.toJSON"
        ) || name.starts_with("[[json.")
    }
    /// JSON.parse of host-supplied text without a reviver, run to completion.
    /// No guest code runs; the parser charges its own work.
    pub(super) fn json_parse_text(
        &mut self,
        text: Vec<u16>,
        host: &mut impl JsHost,
    ) -> ResultValue {
        let mut operation = parse::ParseOperation::new(JsValue::utf16(text), JsValue::Undefined);
        let mut input = JsValue::Undefined;
        loop {
            let value = std::mem::replace(&mut input, JsValue::Undefined);
            match operation.step(self, value, host)? {
                JsonAction::Done(value) => return Ok(value),
                JsonAction::String(value) => input = value,
                JsonAction::Continue => {}
                _ => return Err(JsError::Internal("JSON text requested guest work".into()).into()),
            }
        }
    }
    pub(super) fn call_json_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        match name {
            "[[json.field]]" => {
                let JsValue::Object(id) = arg(0) else {
                    return Err(JsError::Internal("JSON state missing".into()).into());
                };
                let ObjectKind::Json(state) = &self.get_object(id)?.kind else {
                    return Err(JsError::Internal("invalid JSON state".into()).into());
                };
                let JsValue::Number(index) = arg(1) else {
                    return Err(JsError::Internal("invalid JSON field index".into()).into());
                };
                return Ok(InvocationResult::Value(state.action.field(index as usize)));
            }
            "[[json.step]]" => {
                let JsValue::Object(id) = arg(0) else {
                    return Err(JsError::Internal("JSON state missing".into()).into());
                };
                // Native work cannot yield or collect. Restore the state before
                // propagating every success/error; guest work is a later frame.
                let kind =
                    std::mem::replace(&mut self.get_object_mut(id)?.kind, ObjectKind::Ordinary);
                let ObjectKind::Json(mut state) = kind else {
                    return Err(JsError::Internal("invalid JSON state".into()).into());
                };
                let result = match &mut state.operation {
                    JsonOperation::Parse(operation) => operation.step(self, arg(1), host),
                    JsonOperation::Stringify(operation) => operation.step(self, arg(1), host),
                    JsonOperation::Date { object, stage } => {
                        let result = match *stage {
                            0 => Ok(JsonAction::Primitive(object.clone(), "number")),
                            1 if matches!(arg(1), JsValue::Number(n) if !n.is_finite()) => {
                                Ok(JsonAction::Done(JsValue::Null))
                            }
                            1 => Ok(JsonAction::Get(
                                object.clone(),
                                JsValue::string("toISOString"),
                            )),
                            2 => {
                                if !self.is_callable(&arg(1)) {
                                    Err(JsException::type_error("toISOString is not callable")
                                        .into())
                                } else {
                                    Ok(JsonAction::Call(arg(1), object.clone(), vec![]))
                                }
                            }
                            _ => Ok(JsonAction::Done(arg(1))),
                        };
                        *stage += 1;
                        result
                    }
                };
                let result = result.map(|action| {
                    let tag = action.tag();
                    state.action = action;
                    InvocationResult::Value(JsValue::Number(f64::from(tag)))
                });
                self.get_object_mut(id)?.kind = ObjectKind::Json(state);
                return result;
            }
            _ => {}
        }
        let operation = match name {
            "JSON.parse" => JsonOperation::Parse(parse::ParseOperation::new(arg(0), arg(1))),
            "JSON.stringify" => {
                JsonOperation::Stringify(stringify::StringifyOperation::new(arg(0), arg(1), arg(2)))
            }
            "Date.prototype.toJSON" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot convert null or undefined to object",
                    )
                    .into());
                }
                JsonOperation::Date {
                    object: self.box_value(this)?,
                    stage: 0,
                }
            }
            _ => return Err(JsError::Internal("unknown JSON builtin".into()).into()),
        };
        let state = self.object(
            ObjectKind::Json(Box::new(JsonState {
                operation,
                action: JsonAction::Continue,
            })),
            None,
        )?;
        let helper = self.json_driver()?;
        let step = self.builtin("[[json.step]]")?;
        let field = self.builtin("[[json.field]]")?;
        let converter = self.primitive_function()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![state, step, field, converter],
            destination,
            false,
            host,
        )
    }

    fn json_driver(&mut self) -> Result<JsValue, JsError> {
        let name = "[[JSONDriver]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        use JsInstruction as I;
        let mut code = Vec::new();
        for (i, name) in ["state", "step", "field", "converter"].iter().enumerate() {
            code.push(I::GetName {
                dst: i as u16,
                name: (*name).into(),
            });
        }
        code.push(I::Constant {
            dst: 4,
            value: JsConstant::Undefined,
        });
        code.push(I::Move { dst: 5, src: 4 });
        let start = code.len();
        code.push(I::Call {
            dst: 6,
            callee: 1,
            this: 4,
            args: vec![0, 5],
        });
        for tag in 0..=9 {
            code.push(I::Constant {
                dst: 7,
                value: JsConstant::Number(f64::from(tag)),
            });
            code.push(I::Binary {
                dst: 7,
                op: JsBinaryOp::StrictEqual,
                left: 6,
                right: 7,
            });
            let skip = code.len();
            code.push(I::JumpIfFalse {
                condition: 7,
                target: 0,
            });
            let fields = match tag {
                0 | 7 => 1,
                1 => 0,
                2 | 3 | 6 => 2,
                4 => 3,
                8 => 5,
                9 => 6,
                _ => 4,
            };
            for index in 0..fields {
                code.push(I::Constant {
                    dst: 7,
                    value: JsConstant::Number(f64::from(index)),
                });
                code.push(I::Call {
                    dst: 8 + index as u16,
                    callee: 2,
                    this: 4,
                    args: vec![0, 7],
                });
            }
            match tag {
                0 => code.push(I::Return { value: 8 }),
                1 => code.push(I::Move { dst: 5, src: 4 }),
                2 => code.push(I::GetProperty {
                    dst: 5,
                    object: 8,
                    key: 9,
                }),
                3..=5 => code.push(I::Call {
                    dst: 5,
                    callee: 8,
                    this: 9,
                    args: (0..tag - 3).map(|i| 10 + i as u16).collect(),
                }),
                6 => code.push(I::Call {
                    dst: 5,
                    callee: 3,
                    this: 4,
                    args: vec![8, 9],
                }),
                7 => code.push(I::ToString { dst: 5, value: 8 }),
                8 | 9 => code.push(I::Call {
                    dst: 5,
                    callee: 8,
                    this: 9,
                    args: (0..tag - 5).map(|i| 10 + i as u16).collect(),
                }),
                _ => unreachable!(),
            }
            code.push(I::Jump { target: start });
            let target = code.len();
            let I::JumpIfFalse { target: old, .. } = &mut code[skip] else {
                unreachable!()
            };
            *old = target;
        }
        code.push(I::ThrowTypeError {
            message: "invalid JSON continuation".into(),
        });
        self.save_helper(
            name.into(),
            ["state", "step", "field", "converter"]
                .map(str::to_owned)
                .into(),
            code,
            14,
        )
    }

    fn json_keys(&mut self, value: &JsValue, host: &mut impl JsHost) -> Result<Vec<Key>, Fault> {
        self.keys(value, false, host)
    }

    fn json_define_data(
        &mut self,
        value: &JsValue,
        name: Key,
        item: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        // Walk's CreateDataProperty is nonthrowing, does not invoke setters, and
        // must preserve nonconfigurable properties modified by earlier revivers.
        let descriptor = self.object(ObjectKind::Ordinary, None)?;
        let JsValue::Object(id) = descriptor else {
            unreachable!()
        };
        self.own_set(id, key("value"), item)?;
        for name in ["writable", "enumerable", "configurable"] {
            self.own_set(id, key(name), JsValue::Boolean(true))?;
        }
        match self.define_descriptor(value.clone(), name.into(), descriptor, host) {
            Ok(()) => Ok(()),
            Err(Fault::Native(error)) if error.name == "TypeError" => Ok(()),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
#[path = "json_bigint_tests.rs"]
mod bigint_tests;
