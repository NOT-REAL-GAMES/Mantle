//! Yielding primitive/property conversion and observable Symbol protocols.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

impl JsRuntime {
    pub(super) fn property_key_function(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ToPropertyKey]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        self.save_helper(
            name.into(),
            vec!["value".into(), "converter".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "value".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "converter".into(),
                },
                I::Constant {
                    dst: 2,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 3,
                    value: C::String(key("string").into()),
                },
                I::Call {
                    dst: 0,
                    callee: 1,
                    this: 2,
                    args: vec![0, 3],
                },
                I::PrimitiveToPropertyKey { dst: 0, value: 0 },
                I::Return { value: 0 },
            ],
            4,
        )
    }
    pub(super) fn primitive_function(&mut self) -> Result<JsValue, JsError> {
        self.primitive_conversion_helper(true)
    }
    fn primitive_conversion_helper(&mut self, exotic: bool) -> Result<JsValue, JsError> {
        let name = if exotic {
            "[[ToPrimitive]]"
        } else {
            "[[OrdinaryToPrimitive]]"
        };
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        use JsBinaryOp as B;
        use JsConstant as C;
        use JsInstruction as I;
        let mut code = vec![
            I::GetName {
                dst: 0,
                name: "value".into(),
            },
            I::GetName {
                dst: 1,
                name: "hint".into(),
            },
            I::Constant {
                dst: 2,
                value: C::String(key("object").into()),
            },
            I::Constant {
                dst: 3,
                value: C::String(key("function").into()),
            },
            I::Constant {
                dst: 4,
                value: C::Null,
            },
            I::Constant {
                dst: 5,
                value: C::Undefined,
            },
        ];
        fn return_if_primitive(code: &mut Vec<I>, value: u16) {
            code.push(I::Unary {
                dst: 8,
                op: JsUnaryOp::TypeOf,
                value,
            });
            code.push(I::Binary {
                dst: 9,
                op: B::StrictNotEqual,
                left: 8,
                right: 2,
            });
            code.push(I::Binary {
                dst: 10,
                op: B::StrictNotEqual,
                left: 8,
                right: 3,
            });
            code.push(I::Binary {
                dst: 9,
                op: B::BitAnd,
                left: 9,
                right: 10,
            });
            let jump = code.len();
            code.push(I::JumpIfFalse {
                condition: 9,
                target: jump + 2,
            });
            code.push(I::Return { value });
            code.push(I::Binary {
                dst: 9,
                op: B::StrictEqual,
                left: value,
                right: 4,
            });
            let jump = code.len();
            code.push(I::JumpIfFalse {
                condition: 9,
                target: jump + 2,
            });
            code.push(I::Return { value });
        }
        return_if_primitive(&mut code, 0);
        if exotic {
            code.push(I::WellKnownSymbol {
                dst: 6,
                symbol: JsWellKnownSymbol::ToPrimitive,
            });
            code.push(I::GetProperty {
                dst: 7,
                object: 0,
                key: 6,
            });
            code.push(I::Binary {
                dst: 9,
                op: B::StrictEqual,
                left: 7,
                right: 5,
            });
            code.push(I::Binary {
                dst: 10,
                op: B::StrictEqual,
                left: 7,
                right: 4,
            });
            code.push(I::Binary {
                dst: 9,
                op: B::BitOr,
                left: 9,
                right: 10,
            });
            let call = code.len();
            code.push(I::JumpIfFalse {
                condition: 9,
                target: call + 2,
            });
            let fallback = code.len();
            code.push(I::Jump { target: 0 });
            code.push(I::Call {
                dst: 11,
                callee: 7,
                this: 0,
                args: vec![1],
            });
            return_if_primitive(&mut code, 11);
            code.push(I::ThrowTypeError {
                message: "Symbol.toPrimitive returned an object".into(),
            });
            let target = code.len();
            code[fallback] = I::Jump { target };
        }
        code.push(I::Constant {
            dst: 6,
            value: C::String(key("valueOf").into()),
        });
        code.push(I::Constant {
            dst: 7,
            value: C::String(key("toString").into()),
        });
        code.push(I::Constant {
            dst: 8,
            value: C::String(key("string").into()),
        });
        code.push(I::Binary {
            dst: 9,
            op: B::StrictEqual,
            left: 1,
            right: 8,
        });
        let skip = code.len();
        code.push(I::JumpIfFalse {
            condition: 9,
            target: skip + 4,
        });
        code.push(I::Move { dst: 8, src: 6 });
        code.push(I::Move { dst: 6, src: 7 });
        code.push(I::Move { dst: 7, src: 8 });
        for method in [6, 7] {
            code.push(I::GetProperty {
                dst: 11,
                object: 0,
                key: method,
            });
            code.push(I::Unary {
                dst: 8,
                op: JsUnaryOp::TypeOf,
                value: 11,
            });
            code.push(I::Binary {
                dst: 9,
                op: B::StrictEqual,
                left: 8,
                right: 3,
            });
            let skip = code.len();
            code.push(I::JumpIfFalse {
                condition: 9,
                target: 0,
            });
            code.push(I::Call {
                dst: 11,
                callee: 11,
                this: 0,
                args: Vec::new(),
            });
            return_if_primitive(&mut code, 11);
            let target = code.len();
            if let I::JumpIfFalse { target: slot, .. } = &mut code[skip] {
                *slot = target
            }
        }
        code.push(I::ThrowTypeError {
            message: "cannot convert object to primitive value".into(),
        });
        self.save_helper(name.into(), vec!["value".into(), "hint".into()], code, 12)
    }
    pub(super) fn initialize_symbol_protocols(&mut self) -> Result<(), JsError> {
        let date = self.builtin("Date.prototype.[Symbol.toPrimitive]")?;
        let symbol = Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol());
        self.own_set(self.date_prototype, symbol.clone(), date)?;
        let property = self
            .get_object_mut(self.date_prototype)?
            .properties
            .iter_mut()
            .find(|property| property.key == symbol)
            .expect("installed Date conversion");
        property.writable = false;
        property.enumerable = false;
        for name in ["Math", "JSON"] {
            if let JsValue::Object(id) = self.get_global(name) {
                let symbol = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
                self.own_set(id, symbol.clone(), JsValue::string(name))?;
                let property = self
                    .get_object_mut(id)?
                    .properties
                    .iter_mut()
                    .find(|property| property.key == symbol)
                    .expect("installed tag");
                property.writable = false;
                property.enumerable = false;
            }
        }
        let JsValue::Object(object) = self.get_global("Object") else {
            unreachable!()
        };
        self.method(
            object,
            "getOwnPropertySymbols",
            "Object.getOwnPropertySymbols",
        )?;
        let reflect = self.object(ObjectKind::Ordinary, Some(self.object_prototype))?;
        let JsValue::Object(id) = reflect else {
            unreachable!()
        };
        self.method(id, "ownKeys", "Reflect.ownKeys")?;
        self.method(id, "get", "Reflect.get")?;
        self.method(id, "set", "Reflect.set")?;
        self.method(id, "construct", "Reflect.construct")?;
        self.own_set(
            id,
            Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            JsValue::string("Reflect"),
        )?;
        let property = self
            .get_object_mut(id)?
            .properties
            .last_mut()
            .expect("Reflect tag");
        property.writable = false;
        property.enumerable = false;
        self.hidden(self.global_object, "Reflect", reflect)?;
        Ok(())
    }
    pub(super) fn call_date_primitive(
        &mut self,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if !is_object(&this) {
            return Err(JsException::type_error("Date primitive receiver is not object").into());
        }
        let hint = match args.first().and_then(JsValue::as_string).as_deref() {
            Some("string" | "default") => "string",
            Some("number") => "number",
            _ => return Err(JsException::type_error("invalid primitive hint").into()),
        };
        let converter = self.primitive_conversion_helper(false)?;
        self.invoke(
            converter,
            JsValue::Undefined,
            vec![this, JsValue::string(hint)],
            destination,
            false,
            host,
        )
    }
    pub(super) fn object_to_string(
        &mut self,
        this: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if matches!(this, JsValue::Null | JsValue::Undefined) {
            return Ok(InvocationResult::Value(JsValue::string(
                if this == JsValue::Null {
                    "[object Null]"
                } else {
                    "[object Undefined]"
                },
            )));
        }
        let this = self.box_value(this)?;
        let fallback = match &this {
            JsValue::Object(id) => match &self.get_object(*id)?.kind {
                ObjectKind::Array(_) => "Array",
                ObjectKind::Function { .. } | ObjectKind::Builtin(_) | ObjectKind::Bound { .. } => {
                    "Function"
                }
                ObjectKind::Date(_) => "Date",
                ObjectKind::Boxed(JsValue::String(_)) => "String",
                ObjectKind::Boxed(JsValue::Number(_)) => "Number",
                ObjectKind::Boxed(JsValue::Boolean(_)) => "Boolean",
                ObjectKind::Arguments { .. } => "Arguments",
                ObjectKind::RegExp(_) => "RegExp",
                ObjectKind::Error => "Error",
                _ => "Object",
            },
            JsValue::HostFunction(_) => "Function",
            _ => "Object",
        };
        let name = "[[ObjectToStringTag]]";
        let helper = if let Some(value) = self.cached_helper(name) {
            value
        } else {
            self.save_helper(
                name.into(),
                vec!["object".into(), "fallback".into()],
                vec![
                    I::GetName {
                        dst: 0,
                        name: "object".into(),
                    },
                    I::GetName {
                        dst: 1,
                        name: "fallback".into(),
                    },
                    I::WellKnownSymbol {
                        dst: 2,
                        symbol: JsWellKnownSymbol::ToStringTag,
                    },
                    I::GetProperty {
                        dst: 2,
                        object: 0,
                        key: 2,
                    },
                    I::Unary {
                        dst: 3,
                        op: JsUnaryOp::TypeOf,
                        value: 2,
                    },
                    I::Constant {
                        dst: 4,
                        value: C::String(key("string").into()),
                    },
                    I::Binary {
                        dst: 3,
                        op: B::StrictEqual,
                        left: 3,
                        right: 4,
                    },
                    I::JumpIfFalse {
                        condition: 3,
                        target: 9,
                    },
                    I::Move { dst: 1, src: 2 },
                    I::Constant {
                        dst: 2,
                        value: C::String(key("[object ").into()),
                    },
                    I::Binary {
                        dst: 1,
                        op: B::Add,
                        left: 2,
                        right: 1,
                    },
                    I::Constant {
                        dst: 2,
                        value: C::String(key("]").into()),
                    },
                    I::Binary {
                        dst: 1,
                        op: B::Add,
                        left: 1,
                        right: 2,
                    },
                    I::Return { value: 1 },
                ],
                5,
            )?
        };
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![this, JsValue::string(fallback)],
            destination,
            false,
            host,
        )
    }
    pub(super) fn symbol_own_keys(
        &mut self,
        name: &str,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> ResultValue {
        if name == "Reflect.ownKeys" && !is_object(&value) {
            return Err(JsException::type_error("Reflect.ownKeys requires object").into());
        }
        if matches!(value, JsValue::Null | JsValue::Undefined) {
            return Err(
                JsException::type_error("cannot convert null or undefined to object").into(),
            );
        }
        let value = self.box_value(value)?;
        let keys = self.content_own_keys(&value, host)?;
        self.content_array(
            keys.into_iter()
                .filter(|key| name == "Reflect.ownKeys" || matches!(key, Key::Symbol(_)))
                .map(|key| Some(key.to_value()))
                .collect(),
        )
        .map_err(Into::into)
    }
    pub(super) fn property_builtin_conversion(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let descriptor = name == "Object.getOwnPropertyDescriptor";
        let target = if descriptor {
            args.first().cloned().unwrap_or(JsValue::Undefined)
        } else {
            this
        };
        // getOwnPropertyDescriptor boxes before ToPropertyKey; prototype
        // predicates coerce their key first, even when the receiver is nullish.
        let target = if descriptor {
            if matches!(target, JsValue::Undefined | JsValue::Null) {
                return Err(
                    JsException::type_error("cannot convert null or undefined to object").into(),
                );
            }
            self.box_value(target)?
        } else {
            target
        };
        let property = args
            .get(usize::from(descriptor))
            .cloned()
            .unwrap_or(JsValue::Undefined);
        let finish = self.builtin(name)?;
        let helper_name = if descriptor {
            "[[DescriptorKeyConversion]]"
        } else {
            "[[PredicateKeyConversion]]"
        };
        let helper = if let Some(value) = self.cached_helper(helper_name) {
            value
        } else {
            let code = vec![
                I::GetName {
                    dst: 0,
                    name: "target".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "property".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "finish".into(),
                },
                I::Constant {
                    dst: 3,
                    value: C::Undefined,
                },
                I::ToPropertyKey { dst: 1, value: 1 },
                I::Call {
                    dst: 0,
                    callee: 2,
                    this: if descriptor { 3 } else { 0 },
                    args: if descriptor { vec![0, 1] } else { vec![1] },
                },
                I::Return { value: 0 },
            ];
            self.save_helper(
                helper_name.into(),
                vec!["target".into(), "property".into(), "finish".into()],
                code,
                4,
            )?
        };
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![target, property, finish],
            destination,
            false,
            host,
        )
    }
    pub(super) fn in_property_conversion(
        &mut self,
        left: JsValue,
        right: JsValue,
        destination: u16,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if !is_object(&right) {
            return Err(JsException::type_error("right operand of in is not an object").into());
        }
        let name = "[[InPropertyKey]]";
        let helper = if let Some(value) = self.cached_helper(name) {
            value
        } else {
            self.save_helper(
                name.into(),
                vec!["left".into(), "right".into()],
                vec![
                    I::GetName {
                        dst: 0,
                        name: "left".into(),
                    },
                    I::GetName {
                        dst: 1,
                        name: "right".into(),
                    },
                    I::ToPropertyKey { dst: 0, value: 0 },
                    I::Binary {
                        dst: 0,
                        op: B::In,
                        left: 0,
                        right: 1,
                    },
                    I::Return { value: 0 },
                ],
                2,
            )?
        };
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![left, right],
            Some(destination),
            false,
            host,
        )
    }

    pub(super) fn guard_synchronous_primitive(&mut self, value: &JsValue) -> Result<(), Fault> {
        let JsValue::Object(id) = value else {
            return Ok(());
        };
        let key = Key::Symbol(JsWellKnownSymbol::ToPrimitive.symbol());
        let exotic = self.synchronous_conversion_descriptor(*id, &key)?;
        if let Some(property) = exotic
            && ((property.accessor && property.getter.is_some())
                || (!property.accessor
                    && !matches!(property.value, JsValue::Null | JsValue::Undefined)))
        {
            if !property.accessor
                && let JsValue::Object(method) = property.value
                && let ObjectKind::Builtin(name) = &self.get_object(method)?.kind
            {
                if name == "Symbol.prototype.@@toPrimitive"
                    && matches!(
                        self.get_object(*id)?.kind,
                        ObjectKind::Boxed(JsValue::Symbol(_))
                    )
                {
                    return Ok(());
                }
                if name == "Date.prototype.[Symbol.toPrimitive]"
                    && matches!(self.get_object(*id)?.kind, ObjectKind::Date(_))
                {
                    return self.guard_synchronous_ordinary(*id);
                }
            }
            return Err(JsException::unsupported("custom Symbol.toPrimitive in this synchronous builtin requires yielding conversion").into());
        }
        self.guard_synchronous_ordinary(*id)
    }
    pub(super) fn synchronous_conversion_descriptor(
        &mut self,
        mut id: u64,
        key: &Key,
    ) -> Result<Option<Property>, Fault> {
        for _ in 0..128 {
            self.charge(self.get_object(id)?.properties.len() as u64 + 1)?;
            let object = self.get_object(id)?;
            if let Some(p) = object.properties.iter().find(|p| p.key == *key) {
                return Ok(Some(p.clone()));
            }
            let Some(parent) = object.prototype else {
                return Ok(None);
            };
            id = parent;
        }
        Err(JsError::Resource("primitive prototype depth exceeded".into()).into())
    }
    fn guard_synchronous_ordinary(&mut self, id: u64) -> Result<(), Fault> {
        let names = match &self.get_object(id)?.kind {
            ObjectKind::Boxed(JsValue::Number(_)) => {
                ["Number.prototype.toString", "Number.prototype.valueOf"]
            }
            ObjectKind::Boxed(JsValue::String(_)) => {
                ["String.prototype.toString", "String.prototype.valueOf"]
            }
            ObjectKind::Boxed(JsValue::Boolean(_)) => {
                ["Boolean.prototype.toString", "Boolean.prototype.valueOf"]
            }
            ObjectKind::Date(_) => ["Date.prototype.toString", "Date.prototype.valueOf"],
            ObjectKind::Array(_) => ["Array.prototype.toString", "Object.prototype.valueOf"],
            ObjectKind::Builtin(_) | ObjectKind::Bound { .. } => {
                ["Function.prototype.toString", "Object.prototype.valueOf"]
            }
            ObjectKind::Boxed(JsValue::Symbol(_)) => {
                return Err(JsException::unsupported(
                    "Symbol wrapper ordinary fallback requires yielding conversion",
                )
                .into());
            }
            _ => ["Object.prototype.toString", "Object.prototype.valueOf"],
        };
        for (key, expected) in ["toString", "valueOf"].into_iter().zip(names) {
            let p = self.synchronous_conversion_descriptor(id, &pkey(key))?;
            let ordinary=p.is_some_and(|p|!p.accessor && matches!(p.value,JsValue::Object(method) if
                self.get_object(method).is_ok_and(|m|matches!(&m.kind,ObjectKind::Builtin(name) if name==expected))));
            if !ordinary {
                return Err(JsException::unsupported("user-defined primitive conversion in this synchronous builtin requires yielding conversion").into());
            }
        }
        if names[0] == "Object.prototype.toString"
            && self
                .synchronous_conversion_descriptor(
                    id,
                    &Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
                )?
                .is_some_and(|property| property.accessor && property.getter.is_some())
        {
            return Err(JsException::unsupported(
                "Symbol.toStringTag in this synchronous builtin requires yielding conversion",
            )
            .into());
        }
        Ok(())
    }

    pub(super) fn set_literal_function_name(
        &mut self,
        function: JsValue,
        key: Key,
        kind: JsClassMethodKind,
    ) -> Result<(), Fault> {
        let JsValue::Object(id) = function else {
            return Err(JsException::type_error("function name target is not a function").into());
        };
        let mut name = match kind {
            JsClassMethodKind::Method => vec![],
            JsClassMethodKind::Getter => super::key("get "),
            JsClassMethodKind::Setter => super::key("set "),
        };
        self.charge_bytes(key.owned_bytes().saturating_add(32))?;
        match key {
            Key::String(text) => name.extend(text),
            Key::Symbol(symbol) => {
                if let Some(description) = symbol.description() {
                    name.push(91);
                    name.extend(description);
                    name.push(93);
                }
            }
        }
        self.own_set(id, pkey("name"), JsValue::utf16(name))?;
        let property = self
            .get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|p| p.key == super::key("name"))
            .expect("installed function name");
        property.writable = false;
        property.enumerable = false;
        property.configurable = true;
        Ok(())
    }

    pub(super) fn branded_primitive(&self, value: &JsValue, brand: &str) -> ResultValue {
        let primitive = if let JsValue::Object(id) = value {
            match &self.get_object(*id)?.kind {
                ObjectKind::Boxed(value) => value,
                _ => return Err(JsException::type_error("incompatible primitive receiver").into()),
            }
        } else {
            value
        };
        if primitive.type_of() == brand {
            Ok(primitive.clone())
        } else {
            Err(JsException::type_error("incompatible primitive receiver").into())
        }
    }
    pub(super) fn literal_data(
        &mut self,
        id: u64,
        name: Key,
        value: JsValue,
        enumerable: bool,
    ) -> Result<(), JsError> {
        // Array length is greater than every own array index. Appending at or
        // beyond it therefore cannot replace a descriptor; array literals and
        // spread can define their fresh elements without quadratic Vec scans.
        // Callers operating on arbitrary guest destinations still validate
        // extensibility and the length descriptor before reaching this helper.
        if let ObjectKind::Array(length) = self.get_object(id)?.kind
            && let Some(index) = property_index(&name)
            && index >= length
        {
            self.charge_bytes(name.owned_bytes() + value_bytes(&value) + 96)?;
            let object = self.get_object_mut(id)?;
            // Array allocation creates this nonconfigurable property first;
            // all subsequent descriptor operations preserve its position.
            let length_property = object
                .properties
                .first_mut()
                .filter(|property| property.key == key("length"))
                .ok_or_else(|| JsError::Internal("array length descriptor is misplaced".into()))?;
            length_property.value = JsValue::Number(f64::from(index + 1));
            object.kind = ObjectKind::Array(index + 1);
            object.properties.push(Property {
                key: name,
                value,
                getter: None,
                setter: None,
                accessor: false,
                writable: true,
                enumerable,
                configurable: true,
            });
            return Ok(());
        }
        // Redefinition keeps its original OwnPropertyKeys position, including
        // when a later literal data property replaces an earlier accessor.
        self.own_set(id, name.clone(), value)?;
        let property = self
            .get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|p| p.key == name)
            .expect("literal property");
        property.getter = None;
        property.setter = None;
        property.accessor = false;
        property.writable = true;
        property.enumerable = enumerable;
        property.configurable = true;
        Ok(())
    }
    pub(super) fn host_symbol_inherited(
        &mut self,
        object: u64,
        key: &Key,
        host: &mut impl JsHost,
    ) -> Result<Option<Property>, Fault> {
        if !matches!(key, Key::Symbol(_)) {
            return Ok(None);
        }
        let result = host.own_keys(object);
        let keys = self.finish_host(host, result)?;
        self.charge(keys.len() as u64)?;
        if keys.iter().any(|own| own == key) {
            return Ok(None);
        }
        self.synchronous_conversion_descriptor(self.object_prototype, key)
    }
    pub(super) fn property_accessor(
        &mut self,
        value: &JsValue,
        key: &Key,
        getter: bool,
        host: &mut impl JsHost,
    ) -> Result<Option<JsValue>, Fault> {
        if let JsValue::HostObject(id) = value {
            return Ok(self
                .host_symbol_inherited(*id, key, host)?
                .and_then(|p| if getter { p.getter } else { p.setter }));
        }
        self.accessor(value, key, getter).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_array_append_preserves_u32_boundary_and_replacement_order() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let JsValue::Object(id) = vm.array(Vec::new()).unwrap() else {
            unreachable!()
        };
        vm.literal_data(id, pkey("4294967294"), JsValue::Number(1.0), true)
            .unwrap();
        assert!(matches!(
            vm.get_object(id).unwrap().kind,
            ObjectKind::Array(u32::MAX)
        ));
        assert_eq!(
            vm.own_descriptor(id, &pkey("length"))
                .unwrap()
                .unwrap()
                .value,
            JsValue::Number(f64::from(u32::MAX)),
        );
        // 2^32-1 is an ordinary property key, not an array index. It must not
        // wrap the array length or attempt to reserve a length-sized buffer.
        vm.literal_data(id, pkey("4294967295"), JsValue::Number(2.0), true)
            .unwrap();
        let before: Vec<_> = vm
            .get_object(id)
            .unwrap()
            .properties
            .iter()
            .map(|property| property.key.clone())
            .collect();
        assert_eq!(
            before,
            vec![pkey("length"), pkey("4294967294"), pkey("4294967295")]
        );
        vm.literal_data(id, pkey("4294967294"), JsValue::Number(42.0), true)
            .unwrap();
        let object = vm.get_object(id).unwrap();
        assert!(matches!(object.kind, ObjectKind::Array(u32::MAX)));
        assert_eq!(
            object
                .properties
                .iter()
                .map(|property| property.key.clone())
                .collect::<Vec<_>>(),
            before
        );
        assert_eq!(
            object.properties[0].value,
            JsValue::Number(f64::from(u32::MAX))
        );
        assert_eq!(object.properties[1].value, JsValue::Number(42.0));
        assert_eq!(object.properties[2].value, JsValue::Number(2.0));
    }

    #[test]
    fn literal_sparse_array_append_bypasses_inherited_numeric_accessors() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let poison = vm.builtin("ThrowTypeError").unwrap();
        vm.define_accessor(
            vm.array_prototype,
            pkey("100"),
            Some(poison.clone()),
            Some(poison),
        )
        .unwrap();
        let JsValue::Object(id) = vm
            .object(ObjectKind::Array(5), Some(vm.array_prototype))
            .unwrap()
        else {
            unreachable!()
        };
        vm.literal_data(id, pkey("100"), JsValue::Number(42.0), true)
            .unwrap();
        let object = vm.get_object(id).unwrap();
        assert!(matches!(object.kind, ObjectKind::Array(101)));
        assert_eq!(object.properties.len(), 2);
        assert_eq!(object.properties[0].value, JsValue::Number(101.0));
        let element = &object.properties[1];
        assert_eq!(element.key, pkey("100"));
        assert_eq!(element.value, JsValue::Number(42.0));
        assert!(element.writable && element.enumerable && element.configurable);
        assert!(!element.accessor && element.getter.is_none() && element.setter.is_none());
    }
}
