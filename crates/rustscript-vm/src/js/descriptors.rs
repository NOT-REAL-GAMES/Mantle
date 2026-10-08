//! Descriptor conversion is guest-observable work. These verified helpers use
//! ordinary VM calls so getters, key coercion, exceptions, and resource yields
//! retain the same behavior as authored JavaScript.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

struct Code(Vec<I>);
impl Code {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn emit(&mut self, instruction: I) -> usize {
        let at = self.0.len();
        self.0.push(instruction);
        at
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: value } | I::JumpIfFalse { target: value, .. } => *value = target,
            _ => unreachable!("descriptor helper branch"),
        }
    }
    fn name(&mut self, dst: u16, name: &str) {
        self.emit(I::GetName {
            dst,
            name: name.into(),
        });
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
        });
    }
    fn get(&mut self, dst: u16, object: u16, key: u16) {
        self.emit(I::GetProperty { dst, object, key });
    }
    fn add(&mut self, dst: u16, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op: B::Add,
            left,
            right,
        });
    }
}

impl JsRuntime {
    pub(super) fn is_descriptor_builtin(name: &str) -> bool {
        matches!(
            name,
            "Object.defineProperty" | "Object.defineProperties" | "Object.create"
        ) || name.starts_with("[[descriptor.")
    }

    pub(super) fn call_descriptor_builtin(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "Object.defineProperty" => {
                self.require_descriptor_target(&arg(0))?;
                let helper = self.define_property_helper()?;
                let converter = self.primitive_function()?;
                let normalizer = self.normalize_descriptor_helper()?;
                let start = self.builtin("[[descriptor.start]]")?;
                let accessor = self.builtin("[[descriptor.accessor]]")?;
                let finish = self.builtin("[[descriptor.finish]]")?;
                let apply = self.builtin("[[descriptor.apply]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![
                        arg(0),
                        arg(1),
                        arg(2),
                        converter,
                        normalizer,
                        start,
                        accessor,
                        finish,
                        apply,
                    ],
                    destination,
                    false,
                    host,
                );
            }
            "Object.defineProperties" => {
                self.require_descriptor_target(&arg(0))?;
                return self.invoke_define_properties(arg(0), arg(1), destination, host);
            }
            "Object.create" => {
                let prototype = match arg(0) {
                    JsValue::Null => None,
                    JsValue::Object(id) => Some(id),
                    _ => {
                        return Err(
                            JsException::type_error("prototype must be object or null").into()
                        );
                    }
                };
                let object = self.object(ObjectKind::Ordinary, prototype)?;
                if !matches!(arg(1), JsValue::Undefined) {
                    return self.invoke_define_properties(object, arg(1), destination, host);
                }
                object
            }
            "[[descriptor.start]]" => {
                if !is_object(&arg(0)) {
                    return Err(JsException::type_error("property descriptor is not object").into());
                }
                // Absent descriptor fields must stay absent even if page code
                // puts fields/getters on Object.prototype during conversion.
                self.object(ObjectKind::Ordinary, None)?
            }
            "[[descriptor.accessor]]" => {
                let value = arg(0);
                if !matches!(value, JsValue::Undefined) && self.type_of(&value) != "function" {
                    return Err(JsException::type_error("accessor must be a function").into());
                }
                value
            }
            "[[descriptor.finish]]" => {
                let JsValue::Object(id) = arg(0) else {
                    return Err(JsError::Internal("normalized descriptor missing".into()).into());
                };
                let properties = &self.get_object(id)?.properties;
                let contains = |name: &str| properties.iter().any(|p| p.key == key(name));
                if (contains("get") || contains("set"))
                    && (contains("value") || contains("writable"))
                {
                    return Err(
                        JsException::type_error("mixed accessor and data descriptor").into(),
                    );
                }
                JsValue::Object(id)
            }
            "[[descriptor.apply]]" => {
                let property = self.coerce_property_key(&arg(1))?;
                if let Some(result) =
                    self.typed_define_descriptor(arg(0), &property, arg(2), destination, host)?
                {
                    return Ok(result);
                }
                self.define_descriptor(arg(0), property, arg(2), host)?;
                arg(0)
            }
            _ => return Err(JsError::Internal("unknown descriptor builtin".into()).into()),
        };
        self.charge_bytes(value_bytes(&value))?;
        Ok(InvocationResult::Value(value))
    }

    fn require_descriptor_target(&self, value: &JsValue) -> Result<(), Fault> {
        if !matches!(value, JsValue::Object(_)) {
            return Err(JsException::type_error("descriptor target is not object").into());
        }
        Ok(())
    }

    fn invoke_define_properties(
        &mut self,
        target: JsValue,
        source: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if matches!(source, JsValue::Null | JsValue::Undefined) {
            return Err(
                JsException::type_error("cannot convert null or undefined to object").into(),
            );
        }
        let source = self.box_value(source)?;
        let helper = self.define_properties_helper()?;
        let keys = self.builtin("[[content.keys]]")?;
        let enumerable = self.builtin("[[content.enumerable]]")?;
        let normalizer = self.normalize_descriptor_helper()?;
        let start = self.builtin("[[descriptor.start]]")?;
        let accessor = self.builtin("[[descriptor.accessor]]")?;
        let finish = self.builtin("[[descriptor.finish]]")?;
        let apply = self.builtin("[[descriptor.apply]]")?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                target, source, keys, enumerable, normalizer, start, accessor, finish, apply,
            ],
            destination,
            false,
            host,
        )
    }

    fn normalize_descriptor_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ToPropertyDescriptor]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut code = Code::new();
        for (i, name) in ["descriptor", "start", "accessor", "finish"]
            .iter()
            .enumerate()
        {
            code.name(i as u16, name);
        }
        code.constant(4, C::Undefined);
        code.call(5, 1, 4, &[0]);
        // ECMA-262 ToPropertyDescriptor order. HasProperty is repeated after
        // each getter, because an earlier getter may delete or add later fields.
        for field in [
            "enumerable",
            "configurable",
            "value",
            "writable",
            "get",
            "set",
        ] {
            code.constant(6, C::String(key(field).into()));
            code.emit(I::Binary {
                dst: 7,
                op: B::In,
                left: 6,
                right: 0,
            });
            let absent = code.emit(I::JumpIfFalse {
                condition: 7,
                target: 0,
            });
            code.get(8, 0, 6);
            if matches!(field, "enumerable" | "configurable" | "writable") {
                code.emit(I::Unary {
                    dst: 8,
                    op: JsUnaryOp::Not,
                    value: 8,
                });
                code.emit(I::Unary {
                    dst: 8,
                    op: JsUnaryOp::Not,
                    value: 8,
                });
            } else if matches!(field, "get" | "set") {
                code.call(8, 2, 4, &[8]);
            }
            code.emit(I::DefineDataProperty {
                object: 5,
                key: 6,
                value: 8,
            });
            code.patch(absent, code.at());
        }
        code.call(5, 3, 4, &[5]);
        code.emit(I::Return { value: 5 });
        self.save_helper(
            name.into(),
            ["descriptor", "start", "accessor", "finish"]
                .map(str::to_owned)
                .into(),
            code.0,
            9,
        )
    }

    fn define_property_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[DefinePropertyWithConversion]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let parameters = [
            "target",
            "property",
            "descriptor",
            "converter",
            "normalizer",
            "start",
            "accessor",
            "finish",
            "apply",
        ];
        let mut code = Code::new();
        for (i, name) in parameters.iter().enumerate() {
            code.name(i as u16, name);
        }
        code.constant(9, C::Undefined);
        code.constant(10, C::String(key("string").into()));
        code.call(1, 3, 9, &[1, 10]);
        code.emit(I::PrimitiveToPropertyKey { dst: 1, value: 1 });
        code.call(2, 4, 9, &[2, 5, 6, 7]);
        code.call(9, 8, 9, &[0, 1, 2]);
        code.emit(I::Return { value: 0 });
        self.save_helper(
            name.into(),
            parameters.map(str::to_owned).into(),
            code.0,
            11,
        )
    }

    fn define_properties_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[DefinePropertiesWithConversion]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let parameters = [
            "target",
            "source",
            "keys",
            "enumerable",
            "normalizer",
            "start",
            "accessor",
            "finish",
            "apply",
        ];
        let mut code = Code::new();
        for (i, name) in parameters.iter().enumerate() {
            code.name(i as u16, name);
        }
        code.constant(9, C::Undefined);
        code.constant(10, C::Number(0.0));
        code.constant(11, C::Number(1.0));
        code.constant(12, C::String(key("length").into()));
        code.call(13, 2, 9, &[1]);
        code.get(14, 13, 12);
        code.emit(I::Array {
            dst: 15,
            items: vec![],
        });
        code.emit(I::Array {
            dst: 16,
            items: vec![],
        });
        code.constant(17, C::Number(0.0));
        code.constant(18, C::Number(0.0));
        let convert = code.at();
        code.emit(I::Binary {
            dst: 19,
            op: B::Less,
            left: 17,
            right: 14,
        });
        let converted = code.emit(I::JumpIfFalse {
            condition: 19,
            target: 0,
        });
        code.get(20, 13, 17);
        code.call(19, 3, 9, &[1, 20]);
        let skip = code.emit(I::JumpIfFalse {
            condition: 19,
            target: 0,
        });
        code.get(21, 1, 20);
        code.call(21, 4, 9, &[21, 5, 6, 7]);
        code.emit(I::DefineDataProperty {
            object: 15,
            key: 18,
            value: 20,
        });
        code.emit(I::DefineDataProperty {
            object: 16,
            key: 18,
            value: 21,
        });
        code.add(18, 18, 11);
        code.patch(skip, code.at());
        code.add(17, 17, 11);
        code.emit(I::Jump { target: convert });
        code.patch(converted, code.at());
        code.constant(17, C::Number(0.0));
        let apply = code.at();
        code.emit(I::Binary {
            dst: 19,
            op: B::Less,
            left: 17,
            right: 18,
        });
        let done = code.emit(I::JumpIfFalse {
            condition: 19,
            target: 0,
        });
        code.get(20, 15, 17);
        code.get(21, 16, 17);
        code.call(19, 8, 9, &[0, 20, 21]);
        code.add(17, 17, 11);
        code.emit(I::Jump { target: apply });
        code.patch(done, code.at());
        code.emit(I::Return { value: 0 });
        self.save_helper(
            name.into(),
            parameters.map(str::to_owned).into(),
            code.0,
            22,
        )
    }
}
