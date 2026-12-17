//! Receiver-aware internal property operations for Reflect and super. Guest
//! key/value conversions and accessor calls run in normal verified VM frames.
use super::*;
use JsConstant as C;
use JsInstruction as I;

impl JsRuntime {
    fn reflect_property_function(&mut self) -> Result<JsValue, JsError> {
        if self.reflect_property_intrinsic != 0 {
            return Ok(JsValue::Object(self.reflect_property_intrinsic));
        }
        let value = self.builtin("[[Reflect.property]]")?;
        let JsValue::Object(id) = value else {
            unreachable!()
        };
        self.reflect_property_intrinsic = id;
        Ok(value)
    }

    pub(super) fn call_reflect_property(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        if matches!(name, "Reflect.get" | "Reflect.set") {
            let target = arg(0);
            if !is_object(&target) {
                return Err(
                    JsException::type_error("Reflect property target is not an object").into(),
                );
            }
            let set = name == "Reflect.set";
            let receiver_index = if set { 3 } else { 2 };
            let receiver = if args.len() > receiver_index {
                arg(receiver_index)
            } else {
                target.clone()
            };
            let helper = self.reflect_key_helper(set)?;
            let primitive = self.primitive_function()?;
            let intrinsic = self.reflect_property_function()?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    target,
                    arg(1),
                    receiver,
                    if set { arg(2) } else { JsValue::Undefined },
                    primitive,
                    intrinsic,
                ],
                destination,
                false,
                host,
            );
        }
        let JsValue::String(operation) = arg(0) else {
            return Err(JsError::Verification("invalid Reflect property operation".into()).into());
        };
        let result = match operation.as_ref() {
            [103, 101, 116] => {
                let key = self.reflect_converted_key(arg(3))?;
                return self.receiver_get_property(arg(1), arg(2), key, destination, host);
            }
            [115, 101, 116] => {
                let key = self.reflect_converted_key(arg(3))?;
                return self.receiver_set_property(arg(1), arg(2), key, arg(4), destination, host);
            }
            [115, 116, 114, 105, 99, 116] => {
                if arg(1) != JsValue::Boolean(true) {
                    return Err(
                        JsException::type_error("super property assignment was rejected").into(),
                    );
                }
                JsValue::Undefined
            }
            // "typedConvert": preserve the receiver's Number/BigInt content type.
            [116, 121, 112, 101, 100, 67, 111, 110, 118, 101, 114, 116] => {
                let JsValue::Object(id) = arg(1) else {
                    return Err(
                        JsError::Verification("invalid typed receiver conversion".into()).into(),
                    );
                };
                return self.typed_convert_call(id, arg(2), destination, host);
            }
            [116, 121, 112, 101, 100] => {
                let (JsValue::Object(id), JsValue::Number(index)) = (arg(1), arg(2)) else {
                    return Err(
                        JsError::Verification("invalid typed receiver assignment".into()).into(),
                    );
                };
                self.typed_write_value(id, index, &arg(3))?;
                JsValue::Boolean(true)
            }
            [108, 101, 110, 103, 116, 104, 70, 105, 114, 115, 116] => {
                let JsValue::Number(number) = arg(1) else {
                    return Err(JsError::Verification(
                        "array length conversion is not numeric".into(),
                    )
                    .into());
                };
                JsValue::Number(f64::from(to_i32(number) as u32))
            }
            [108, 101, 110, 103, 116, 104, 70, 105, 110, 105, 115, 104] => {
                let (JsValue::Object(id), JsValue::Number(length), JsValue::Number(number)) =
                    (arg(1), arg(2), arg(3))
                else {
                    return Err(
                        JsError::Verification("invalid normalized array length".into()).into(),
                    );
                };
                if length != number {
                    return Err(JsException::new("RangeError", "invalid array length").into());
                }
                JsValue::Boolean(self.array_set_normalized_length(id, length as u32)?)
            }
            _ => {
                return Err(
                    JsError::Verification("unknown Reflect property operation".into()).into(),
                );
            }
        };
        Ok(InvocationResult::Value(result))
    }

    pub(super) fn reflect_converted_key(&mut self, value: JsValue) -> Result<Key, Fault> {
        // All callers already ran ToPropertyKey. Admit its owned native key
        // before copying any UTF-16 units; Symbols keep their opaque identity.
        self.charge(value_bytes(&value) as u64 / 2 + 1)?;
        self.charge_bytes(value_bytes(&value))?;
        match value {
            JsValue::String(text) => Ok(Key::String(text.to_vec())),
            JsValue::Symbol(symbol) => Ok(Key::Symbol(symbol)),
            _ => Err(JsError::Verification("Reflect key was not converted".into()).into()),
        }
    }

    pub(super) fn receiver_property_charge(
        &mut self,
        id: u64,
        name: &Key,
        scans: u64,
    ) -> Result<(), JsError> {
        let work = self
            .get_object(id)?
            .properties
            .iter()
            .fold(1u64, |work, property| {
                let compared = match (&property.key, name) {
                    (Key::String(a), Key::String(b)) if a.len() == b.len() => a.len() as u64,
                    _ => 0,
                };
                work.saturating_add(1 + compared)
            });
        self.charge(
            work.saturating_mul(scans)
                .saturating_add(name.owned_bytes() as u64 / 2),
        )?;
        // own_descriptor clones the matched key (and one UTF-16 string-index
        // value in the String exotic case), while payload Arcs remain shared.
        self.charge_bytes(name.owned_bytes().saturating_add(2))
    }

    pub(super) fn receiver_get_property(
        &mut self,
        target: JsValue,
        receiver: JsValue,
        name: Key,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let mut id = Self::receiver_target(target)?;
        for _ in 0..128 {
            if self.is_proxy(&JsValue::Object(id)) {
                return self.proxy_run(
                    "get",
                    vec![JsValue::Object(id), name.to_value(), receiver],
                    destination,
                    host,
                );
            }
            self.receiver_property_charge(id, &name, 1)?;
            let typed_barrier = self.typed_numeric(&JsValue::Object(id), &name)?.is_some();
            if let Some(property) = self.own_descriptor(id, &name)? {
                if property.accessor {
                    return match property.getter {
                        Some(getter) => {
                            self.invoke(getter, receiver, Vec::new(), destination, false, host)
                        }
                        None => Ok(InvocationResult::Value(JsValue::Undefined)),
                    };
                }
                let value = if let ObjectKind::Arguments {
                    environment,
                    mapped,
                } = &self.get_object(id)?.kind
                {
                    if let Some(binding) =
                        property_index(&name).and_then(|index| mapped.get(&index))
                    {
                        self.name(*environment, binding)
                            .unwrap_or(JsValue::Undefined)
                    } else {
                        property.value
                    }
                } else {
                    property.value
                };
                return Ok(InvocationResult::Value(value));
            }
            if typed_barrier {
                return Ok(InvocationResult::Value(JsValue::Undefined));
            }
            let Some(parent) = self.get_object(id)?.prototype else {
                return Ok(InvocationResult::Value(JsValue::Undefined));
            };
            id = parent;
        }
        Err(JsError::Resource("prototype depth exceeded".into()).into())
    }

    fn receiver_target(target: JsValue) -> Result<u64, Fault> {
        match target {
            JsValue::Object(id) => Ok(id),
            JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsException::unsupported(
                "native receiver-aware property descriptors are unavailable",
            )
            .into()),
            _ => Err(JsException::type_error("property target is not an object").into()),
        }
    }

    pub(super) fn receiver_set_property(
        &mut self,
        target: JsValue,
        receiver: JsValue,
        name: Key,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let mut id = Self::receiver_target(target)?;
        for depth in 0..128 {
            if self.is_proxy(&JsValue::Object(id)) {
                return self.proxy_run(
                    "set",
                    vec![JsValue::Object(id), name.to_value(), value, receiver],
                    destination,
                    host,
                );
            }
            self.receiver_property_charge(id, &name, 1)?;
            if let Some((_, index)) = self.typed_numeric(&JsValue::Object(id), &name)? {
                // IntegerIndexed [[Set]] with the same Receiver always converts
                // before testing validity; a different invalid Receiver stops
                // here with true and never converts or creates an own property.
                if receiver == JsValue::Object(id) {
                    return self.receiver_typed_set(id, index, value, destination, host);
                }
                let view = self
                    .typed_view(id)?
                    .ok_or_else(|| JsError::Internal("typed receiver disappeared".into()))?;
                if !self.typed_valid(view, index)? {
                    return Ok(InvocationResult::Value(JsValue::Boolean(true)));
                }
                break;
            }
            if let Some(property) = self.own_descriptor(id, &name)? {
                if property.accessor {
                    let Some(setter) = property.setter else {
                        return Ok(InvocationResult::Value(JsValue::Boolean(false)));
                    };
                    let helper = self.receiver_setter_helper()?;
                    return self.invoke(
                        helper,
                        JsValue::Undefined,
                        vec![setter, receiver, value],
                        destination,
                        false,
                        host,
                    );
                }
                if !property.writable {
                    return Ok(InvocationResult::Value(JsValue::Boolean(false)));
                }
                break;
            }
            let Some(parent) = self.get_object(id)?.prototype else {
                break;
            };
            if depth == 127 {
                return Err(JsError::Resource("prototype depth exceeded".into()).into());
            }
            id = parent;
        }
        let id = match receiver {
            JsValue::Object(id) => id,
            JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                return Err(JsException::unsupported(
                    "native receiver own-property definition is unavailable",
                )
                .into());
            }
            _ => return Ok(InvocationResult::Value(JsValue::Boolean(false))),
        };
        if self.is_proxy(&JsValue::Object(id)) {
            return self.proxy_run(
                "setReceiver",
                vec![JsValue::Object(id), name.to_value(), value],
                destination,
                host,
            );
        }
        self.receiver_property_charge(id, &name, 4)?;
        let own = self.own_descriptor(id, &name)?;
        if own
            .as_ref()
            .is_some_and(|property| property.accessor || !property.writable)
        {
            return Ok(InvocationResult::Value(JsValue::Boolean(false)));
        }
        if let Some((_, index)) = self.typed_numeric(&JsValue::Object(id), &name)? {
            let view = self
                .typed_view(id)?
                .ok_or_else(|| JsError::Internal("typed receiver disappeared".into()))?;
            if !self.typed_valid(view, index)? {
                return Ok(InvocationResult::Value(JsValue::Boolean(false)));
            }
            return self.receiver_typed_set(id, index, value, destination, host);
        }
        if own.is_none() && !self.get_object(id)?.extensible {
            return Ok(InvocationResult::Value(JsValue::Boolean(false)));
        }
        if matches!(self.get_object(id)?.kind, ObjectKind::Array(_)) && name == key("length") {
            let helper = self.receiver_length_helper()?;
            let intrinsic = self.reflect_property_function()?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![JsValue::Object(id), value, intrinsic],
                destination,
                false,
                host,
            );
        }
        if !self.array_index_writable(id, &name, false)? {
            return Ok(InvocationResult::Value(JsValue::Boolean(false)));
        }
        // All descriptor checks preceded this write. Update live mapped
        // Arguments without consulting the Receiver's unrelated prototype.
        let mapping = match &self.get_object(id)?.kind {
            ObjectKind::Arguments {
                environment,
                mapped,
            } => property_index(&name)
                .and_then(|index| mapped.get(&index))
                .map(|binding| (*environment, binding.clone())),
            _ => None,
        };
        if let Some((environment, binding)) = mapping {
            self.set_name(environment, binding, value.clone())?;
        }
        self.own_set(id, name, value)?;
        Ok(InvocationResult::Value(JsValue::Boolean(true)))
    }

    fn receiver_typed_set(
        &mut self,
        id: u64,
        index: f64,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.receiver_typed_helper()?;
        let intrinsic = self.reflect_property_function()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                JsValue::Object(id),
                JsValue::Number(index),
                value,
                intrinsic,
            ],
            destination,
            false,
            host,
        )
    }

    fn reflect_key_helper(&mut self, set: bool) -> Result<JsValue, JsError> {
        let name = if set {
            "[[Reflect.set:key]]"
        } else {
            "[[Reflect.get:key]]"
        };
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let params = [
            "target",
            "key",
            "receiver",
            "value",
            "primitive",
            "intrinsic",
        ];
        let mut code = names(&params);
        code.extend([
            I::Constant {
                dst: 6,
                value: C::Undefined,
            },
            I::Constant {
                dst: 7,
                value: C::String(key("string").into()),
            },
            I::Call {
                dst: 1,
                callee: 4,
                this: 6,
                args: vec![1, 7],
            },
            I::PrimitiveToPropertyKey { dst: 1, value: 1 },
            I::Constant {
                dst: 7,
                value: C::String(key(if set { "set" } else { "get" }).into()),
            },
            I::Call {
                dst: 0,
                callee: 5,
                this: 6,
                args: vec![7, 0, 2, 1, 3],
            },
            I::Return { value: 0 },
        ]);
        self.save_helper(name.into(), params.map(str::to_owned).into(), code, 8)
    }
    fn receiver_setter_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ReceiverSet:accessor]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let params = ["setter", "receiver", "value"];
        let mut code = names(&params);
        code.extend([
            I::Call {
                dst: 2,
                callee: 0,
                this: 1,
                args: vec![2],
            },
            I::Constant {
                dst: 2,
                value: C::Boolean(true),
            },
            I::Return { value: 2 },
        ]);
        self.save_helper(name.into(), params.map(str::to_owned).into(), code, 3)
    }
    fn receiver_typed_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ReceiverSet:typed]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let params = ["target", "index", "value", "intrinsic"];
        let mut code = names(&params);
        code.extend([
            I::Constant {
                dst: 4,
                value: C::Undefined,
            },
            I::Constant {
                dst: 5,
                value: C::String(key("typedConvert").into()),
            },
            I::Call {
                dst: 2,
                callee: 3,
                this: 4,
                args: vec![5, 0, 2],
            },
            I::Constant {
                dst: 5,
                value: C::String(key("typed").into()),
            },
            I::Call {
                dst: 0,
                callee: 3,
                this: 4,
                args: vec![5, 0, 1, 2],
            },
            I::Return { value: 0 },
        ]);
        self.save_helper(name.into(), params.map(str::to_owned).into(), code, 6)
    }
    fn receiver_length_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ReceiverSet:arrayLength]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let params = ["target", "value", "intrinsic"];
        let mut code = names(&params);
        code.extend([
            I::Unary {
                dst: 3,
                op: JsUnaryOp::Plus,
                value: 1,
            },
            I::Constant {
                dst: 4,
                value: C::Undefined,
            },
            I::Constant {
                dst: 5,
                value: C::String(key("lengthFirst").into()),
            },
            I::Call {
                dst: 3,
                callee: 2,
                this: 4,
                args: vec![5, 3],
            },
            I::Unary {
                dst: 1,
                op: JsUnaryOp::Plus,
                value: 1,
            },
            I::Constant {
                dst: 5,
                value: C::String(key("lengthFinish").into()),
            },
            I::Call {
                dst: 0,
                callee: 2,
                this: 4,
                args: vec![5, 0, 3, 1],
            },
            I::Return { value: 0 },
        ]);
        self.save_helper(name.into(), params.map(str::to_owned).into(), code, 6)
    }
    pub(super) fn strict_receiver_set(
        &mut self,
        target: JsValue,
        receiver: JsValue,
        name: Key,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        self.receiver_set(target, receiver, name, value, true, host)
    }
    /// Set through an explicit receiver. Strict code throws a TypeError when
    /// the assignment is rejected and sloppy code ignores the rejection.
    pub(super) fn receiver_set(
        &mut self,
        target: JsValue,
        receiver: JsValue,
        name: Key,
        value: JsValue,
        strict: bool,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let helper_name = if strict {
            "[[ReceiverSet:strict]]"
        } else {
            "[[ReceiverSet:sloppy]]"
        };
        let helper = if let Some(helper) = self.cached_helper(helper_name) {
            helper
        } else {
            let params = ["target", "receiver", "key", "value", "intrinsic"];
            let mut code = names(&params);
            code.extend([
                I::Constant {
                    dst: 5,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 6,
                    value: C::String(key("set").into()),
                },
                I::Call {
                    dst: 0,
                    callee: 4,
                    this: 5,
                    args: vec![6, 0, 1, 2, 3],
                },
            ]);
            if strict {
                code.extend([
                    I::Constant {
                        dst: 6,
                        value: C::String(key("strict").into()),
                    },
                    I::Call {
                        dst: 0,
                        callee: 4,
                        this: 5,
                        args: vec![6, 0],
                    },
                ]);
            }
            code.push(I::Return { value: 0 });
            self.save_helper(
                helper_name.into(),
                params.map(str::to_owned).into(),
                code,
                7,
            )?
        };
        let intrinsic = self.reflect_property_function()?;
        self.charge_bytes(
            name.owned_bytes()
                .saturating_add(2 * std::mem::size_of::<usize>()),
        )?;
        let name = match name {
            Key::String(text) => JsValue::utf16(text),
            Key::Symbol(symbol) => JsValue::Symbol(symbol),
        };
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![target, receiver, name, value, intrinsic],
            None,
            false,
            host,
        )?;
        Ok(())
    }
}

fn names(params: &[&str]) -> Vec<I> {
    params
        .iter()
        .enumerate()
        .map(|(dst, name)| I::GetName {
            dst: dst as u16,
            name: (*name).into(),
        })
        .collect()
}

#[cfg(test)]
#[path = "reflect_properties_tests.rs"]
mod tests;
