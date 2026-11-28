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
            "Object.defineProperty"
                | "Reflect.defineProperty"
                | "Object.defineProperties"
                | "Object.create"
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
            "Object.defineProperty" | "Reflect.defineProperty" => {
                self.require_descriptor_target(&arg(0))?;
                let helper = self.define_property_helper()?;
                let converter = self.primitive_function()?;
                let normalizer = self.normalize_descriptor_helper()?;
                let start = self.builtin("[[descriptor.start]]")?;
                let accessor = self.builtin("[[descriptor.accessor]]")?;
                let finish = self.builtin("[[descriptor.finish]]")?;
                let apply = self.builtin(if name == "Reflect.defineProperty" {
                    "[[descriptor.reflectApply]]"
                } else {
                    "[[descriptor.apply]]"
                })?;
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
                if matches!(arg(0), JsValue::HostObject(_) | JsValue::HostFunction(_)) {
                    return Err(JsException::unsupported(
                        "native property descriptors require an exact HasProperty capability",
                    )
                    .into());
                }
                // Absent descriptor fields must stay absent even if page code
                // puts fields/getters on Object.prototype during conversion.
                self.object(ObjectKind::Ordinary, None)?
            }
            "[[descriptor.accessor]]" => {
                let value = arg(0);
                if !matches!(value, JsValue::Undefined) && !self.is_callable(&value) {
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
            "[[descriptor.apply]]" | "[[descriptor.reflectApply]]" => {
                let property = self.converted_descriptor_key(arg(1))?;
                return self.apply_normalized_descriptor(
                    arg(0),
                    property,
                    arg(2),
                    name == "[[descriptor.reflectApply]]",
                    destination,
                    host,
                );
            }
            "[[descriptor.uint32]]" => {
                let JsValue::Number(number) = arg(0) else {
                    return Err(
                        JsError::Verification("descriptor length is not numeric".into()).into(),
                    );
                };
                JsValue::Number(f64::from(to_i32(number) as u32))
            }
            "[[descriptor.lengthFinish]]" => {
                let (JsValue::Number(length), JsValue::Number(number), JsValue::Object(descriptor)) =
                    (arg(3), arg(4), arg(2))
                else {
                    return Err(JsError::Verification(
                        "invalid descriptor length conversion".into(),
                    )
                    .into());
                };
                if length != number {
                    return Err(JsException::new("RangeError", "invalid array length").into());
                }
                // The normalized object is private and never given to callbacks.
                // Replace only its own value after both conversions complete.
                let value = self
                    .get_object_mut(descriptor)?
                    .properties
                    .iter_mut()
                    .find(|p| p.key == key("value"))
                    .ok_or_else(|| JsError::Verification("descriptor value is absent".into()))?;
                value.value = JsValue::Number(length);
                let property = self.converted_descriptor_key(arg(1))?;
                let allowed = self.define_descriptor_result(arg(0), property, arg(2), host)?;
                Self::descriptor_completion(arg(0), allowed, arg(5).is_truthy())?
            }
            "[[descriptor.typedConvert]]" => {
                let JsValue::Object(id) = arg(0) else {
                    return Err(
                        JsError::Verification("invalid typed descriptor target".into()).into(),
                    );
                };
                return self.typed_convert_call(id, arg(1), destination, host);
            }
            "[[descriptor.typedFinish]]" => {
                let (JsValue::Object(id), JsValue::Number(index)) = (arg(0), arg(1)) else {
                    return Err(
                        JsError::Verification("invalid typed descriptor value".into()).into(),
                    );
                };
                // IntegerIndexedElementSet silently does nothing if conversion
                // detached/resized the backing store after initial admission.
                self.typed_write_value(id, index, &arg(2))?;
                JsValue::Boolean(true)
            }
            _ => return Err(JsError::Internal("unknown descriptor builtin".into()).into()),
        };
        self.charge_bytes(value_bytes(&value))?;
        Ok(InvocationResult::Value(value))
    }

    fn require_descriptor_target(&self, value: &JsValue) -> Result<(), Fault> {
        if !is_object(value) {
            return Err(JsException::type_error("descriptor target is not object").into());
        }
        Ok(())
    }

    fn descriptor_completion(target: JsValue, allowed: bool, reflect: bool) -> ResultValue {
        if reflect {
            Ok(JsValue::Boolean(allowed))
        } else if allowed {
            Ok(target)
        } else {
            Err(JsException::type_error("property definition was rejected").into())
        }
    }

    fn converted_descriptor_key(&mut self, value: JsValue) -> Result<Key, Fault> {
        self.charge(value_bytes(&value) as u64 / 2 + 1)?;
        self.charge_bytes(value_bytes(&value))?;
        match value {
            JsValue::String(text) => Ok(Key::String(text.to_vec())),
            JsValue::Symbol(symbol) => Ok(Key::Symbol(symbol)),
            _ => Err(JsError::Verification("descriptor key was not converted".into()).into()),
        }
    }

    /// Admission for the pure SameValue predicate used by descriptor checks.
    /// Value identity/type/width fast paths inspect no source-sized payload.
    pub(super) fn charge_same_value(
        &mut self,
        left: &JsValue,
        right: &JsValue,
    ) -> Result<(), JsError> {
        let work = match (left, right) {
            (JsValue::BigInt(a), JsValue::BigInt(b))
                if a.negative() == b.negative()
                    && a.limb_len() == b.limb_len()
                    && !a.same_allocation(b) =>
            {
                a.limb_len() as u64
            }
            (JsValue::String(a), JsValue::String(b))
                if a.len() == b.len() && !Arc::ptr_eq(a, b) =>
            {
                a.len() as u64
            }
            (JsValue::HostFunction(a), JsValue::HostFunction(b)) if a.len() == b.len() => {
                a.len() as u64
            }
            _ => 0,
        };
        self.charge(work)
    }

    pub(super) fn descriptor_definition_charge(
        &mut self,
        id: u64,
        name: &Key,
    ) -> Result<(), JsError> {
        let work = self
            .get_object(id)?
            .properties
            .iter()
            .fold(1u64, |work, property| {
                let units = match (&property.key, name) {
                    (Key::String(a), Key::String(b)) if a.len() == b.len() => a.len() as u64,
                    _ => 0,
                };
                work.saturating_add(1 + units)
            });
        // Current own descriptor, replacement lookup and Array index/length
        // checks. Copies of matched keys (and a String virtual code unit) are
        // admitted before own_descriptor creates them.
        self.charge(work.saturating_mul(4))?;
        self.charge_bytes(name.owned_bytes().saturating_mul(2).saturating_add(2))
    }

    pub(super) fn apply_normalized_descriptor(
        &mut self,
        target: JsValue,
        name: Key,
        descriptor: JsValue,
        reflect: bool,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let JsValue::Object(id) = target else {
            return Err(JsException::unsupported(
                "native property definition requires an exact DefineOwnProperty capability",
            )
            .into());
        };
        if self.is_proxy(&target) {
            return self.proxy_run(
                if reflect {
                    "defineOwnProperty"
                } else {
                    "defineOrThrow"
                },
                vec![target, name.to_value(), descriptor],
                destination,
                host,
            );
        }
        if !reflect {
            if let Some(result) = self.typed_define_descriptor(
                target.clone(),
                &name,
                descriptor.clone(),
                destination,
                host,
            )? {
                return Ok(result);
            }
        } else if let Some(allowed) =
            self.typed_descriptor_compatible(&target, &name, &descriptor, host)?
        {
            if !allowed || !self.has(&descriptor, &pkey("value"), host)? {
                return Ok(InvocationResult::Value(JsValue::Boolean(allowed)));
            }
            let (_, index) = self
                .typed_numeric(&target, &name)?
                .ok_or_else(|| JsError::Verification("typed descriptor lost its index".into()))?;
            let value = self.get(&descriptor, &pkey("value"), host)?;
            let helper = self.descriptor_numeric_helper(false)?;
            let primitive = self.builtin("[[descriptor.typedConvert]]")?;
            let finish = self.builtin("[[descriptor.typedFinish]]")?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![target, JsValue::Number(index), value, primitive, finish],
                destination,
                false,
                host,
            );
        }
        if matches!(self.get_object(id)?.kind, ObjectKind::Array(_))
            && name == key("length")
            && self.has(&descriptor, &pkey("value"), host)?
        {
            let value = self.get(&descriptor, &pkey("value"), host)?;
            let helper = self.descriptor_numeric_helper(true)?;
            let primitive = self.primitive_function()?;
            let first = self.builtin("[[descriptor.uint32]]")?;
            let finish = self.builtin("[[descriptor.lengthFinish]]")?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    target,
                    name.to_value(),
                    descriptor,
                    value,
                    JsValue::Boolean(reflect),
                    primitive,
                    first,
                    finish,
                ],
                destination,
                false,
                host,
            );
        }
        let allowed = self.define_descriptor_result(target.clone(), name, descriptor, host)?;
        Ok(InvocationResult::Value(Self::descriptor_completion(
            target, allowed, reflect,
        )?))
    }

    fn descriptor_numeric_helper(&mut self, length: bool) -> Result<JsValue, JsError> {
        let name = if length {
            "[[DefineArrayLength]]"
        } else {
            "[[DefineTypedElement]]"
        };
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let params: &[&str] = if length {
            &[
                "target",
                "key",
                "descriptor",
                "value",
                "reflect",
                "primitive",
                "first",
                "finish",
            ]
        } else {
            &["target", "index", "value", "primitive", "finish"]
        };
        let mut code = Code::new();
        for (i, param) in params.iter().enumerate() {
            code.name(i as u16, param);
        }
        code.constant(8, C::Undefined);
        code.constant(9, C::String(key("number").into()));
        if length {
            code.call(10, 5, 8, &[3, 9]);
            code.emit(I::Unary {
                dst: 10,
                op: JsUnaryOp::Plus,
                value: 10,
            });
            code.call(10, 6, 8, &[10]);
            code.call(11, 5, 8, &[3, 9]);
            code.emit(I::Unary {
                dst: 11,
                op: JsUnaryOp::Plus,
                value: 11,
            });
            code.call(12, 7, 8, &[0, 1, 2, 10, 11, 4]);
        } else {
            code.call(10, 3, 8, &[0, 2]);
            code.call(12, 4, 8, &[0, 1, 10]);
        }
        code.emit(I::Return { value: 12 });
        self.save_helper(
            name.into(),
            params.iter().map(|s| (*s).into()).collect(),
            code.0,
            13,
        )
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

    pub(super) fn normalize_descriptor_helper(&mut self) -> Result<JsValue, JsError> {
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
        code.emit(I::Return { value: 9 });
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

#[cfg(test)]
#[path = "descriptor_definition_tests.rs"]
mod tests;
