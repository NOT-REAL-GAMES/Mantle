//! Remaining Reflect internal operations, ECMA-262 edition 16 §28.1.
//! Key conversion and argument-list Gets use verified continuation frames.
//! These methods return actual internal Boolean outcomes, not caught errors.
use super::object_spread::DataKey;
use super::*;
use JsConstant as C;
use JsInstruction as I;

fn invalid() -> JsError {
    JsError::Verification("invalid Reflect continuation".into())
}

fn require_target(value: &JsValue) -> Result<(), Fault> {
    if is_object(value) {
        Ok(())
    } else {
        Err(JsException::type_error("Reflect target is not an object").into())
    }
}

fn local_target(value: &JsValue) -> Result<u64, Fault> {
    match value {
        JsValue::Object(id) => Ok(*id),
        JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsException::unsupported(
            "native Reflect operation requires an exact internal-method capability",
        )
        .into()),
        _ => Err(JsException::type_error("Reflect target is not an object").into()),
    }
}

impl JsRuntime {
    fn reflect_operations_function(&mut self) -> Result<JsValue, JsError> {
        if self.reflect_operations_intrinsic == 0 {
            let JsValue::Object(id) = self.builtin("[[reflectOperations]]")? else {
                return Err(invalid());
            };
            self.reflect_operations_intrinsic = id;
        }
        Ok(JsValue::Object(self.reflect_operations_intrinsic))
    }

    pub(super) fn call_reflect_operation(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        // Object's counterpart performs ToObject before the same key helper;
        // Reflect deliberately requires the original target to be an object.
        let target = if name == "Object.getOwnPropertyDescriptor" {
            self.box_value(arg(0))?
        } else {
            arg(0)
        };
        if name == "Reflect.apply" {
            // IsCallable includes class functions whose eventual [[Call]] throws.
            // Validate it before even testing whether argumentsList is an object.
            if !self.is_callable(&target) {
                return Err(JsException::type_error("Reflect.apply target is not callable").into());
            }
            let helper = self.reflect_arguments_helper(false)?;
            let intrinsic = self.reflect_construct_intrinsic()?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![target, arg(1), arg(2), intrinsic],
                destination,
                false,
                host,
            );
        }
        if name == "[[reflectOperations]]" {
            require_target(&arg(1))?;
            let JsValue::Number(operation) = arg(0) else {
                return Err(invalid().into());
            };
            if self.is_proxy(&arg(1)) {
                let key = self.reflect_converted_key(arg(2))?;
                let id = local_target(&arg(1))?;
                return if operation == 0.0 {
                    self.internal_delete(id, key, destination, host)
                } else if operation == 1.0 {
                    self.proxy_run("describe", vec![arg(1), key.to_value()], destination, host)
                } else {
                    self.internal_has(id, key, destination, host)
                };
            }
            if operation == 2.0 && self.chain_has_proxy(&arg(1)) {
                let key = self.reflect_converted_key(arg(2))?;
                return self.internal_has(local_target(&arg(1))?, key, destination, host);
            }
            let result = if operation == 1.0 {
                let id = local_target(&arg(1))?;
                // This builds fresh data descriptors and reads mapped Arguments
                // cells; no getter of the described property is executed.
                self.own_descriptor_object(id, DataKey::Primitive(arg(2)))?
            } else {
                let key = self.reflect_converted_key(arg(2))?;
                if operation == 0.0 {
                    match arg(1) {
                        JsValue::Object(id) => self.receiver_property_charge(id, &key, 2)?,
                        JsValue::HostObject(_) => {}
                        _ => {
                            local_target(&arg(1))?;
                        }
                    }
                    JsValue::Boolean(self.delete(&arg(1), &key, host)?)
                } else if operation == 2.0 {
                    JsValue::Boolean(self.reflect_has(local_target(&arg(1))?, &key)?)
                } else {
                    return Err(invalid().into());
                }
            };
            return Ok(InvocationResult::Value(result));
        }
        require_target(&target)?;
        if let Some(operation) = match name {
            "Reflect.deleteProperty" => Some(0.0),
            "Reflect.getOwnPropertyDescriptor" | "Object.getOwnPropertyDescriptor" => Some(1.0),
            "Reflect.has" => Some(2.0),
            _ => None,
        } {
            let helper = self.reflect_operation_key_helper()?;
            let intrinsic = self.reflect_operations_function()?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![target, arg(1), JsValue::Number(operation), intrinsic],
                destination,
                false,
                host,
            );
        }
        if self.is_proxy(&target) {
            let id = local_target(&target)?;
            return match name {
                "Reflect.getPrototypeOf" => self.internal_get_prototype_of(id, destination, host),
                "Reflect.isExtensible" => self.internal_is_extensible(id, destination, host),
                "Reflect.preventExtensions" => {
                    self.internal_prevent_extensions(id, destination, host)
                }
                "Reflect.setPrototypeOf" => {
                    let prototype = arg(1);
                    if !matches!(prototype, JsValue::Null) && !is_object(&prototype) {
                        return Err(
                            JsException::type_error("prototype must be object or null").into()
                        );
                    }
                    self.internal_set_prototype_of(id, prototype, destination, host)
                }
                _ => Err(invalid().into()),
            };
        }
        let result = match name {
            "Reflect.getPrototypeOf" => {
                let id = local_target(&target)?;
                self.get_object(id)?
                    .prototype
                    .map_or(JsValue::Null, JsValue::Object)
            }
            "Reflect.isExtensible" => {
                let id = local_target(&target)?;
                JsValue::Boolean(self.get_object(id)?.extensible)
            }
            "Reflect.preventExtensions" => {
                let id = local_target(&target)?;
                // IsTypedArrayFixedLength is false for both fixed and auto views
                // on resizable backing stores, including currently OOB views.
                if let Some(view) = self.typed_view(id)?
                    && self.buffer(view.buffer)?.max.is_some()
                {
                    JsValue::Boolean(false)
                } else {
                    self.get_object_mut(id)?.extensible = false;
                    JsValue::Boolean(true)
                }
            }
            "Reflect.setPrototypeOf" => {
                let prototype = arg(1);
                if !matches!(prototype, JsValue::Null) && !is_object(&prototype) {
                    return Err(JsException::type_error("prototype must be object or null").into());
                }
                JsValue::Boolean(self.set_prototype_internal(local_target(&target)?, prototype)?)
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }

    pub(super) fn reflect_has(&mut self, mut id: u64, name: &Key) -> Result<bool, Fault> {
        for _ in 0..128 {
            self.receiver_property_charge(id, name, 1)?;
            if let Some(view) = self.typed_view(id)?
                && let Some(index) = typed_arrays::canonical_index(name)
            {
                // Invalid canonical keys stop the prototype walk too.
                return self.typed_valid(view, index).map_err(Into::into);
            }
            if self.own_descriptor(id, name)?.is_some() {
                return Ok(true);
            }
            let Some(parent) = self.get_object(id)?.prototype else {
                return Ok(false);
            };
            id = parent;
        }
        Err(JsError::Resource("prototype depth exceeded".into()).into())
    }

    pub(super) fn set_prototype_internal(
        &mut self,
        id: u64,
        prototype: JsValue,
    ) -> Result<bool, Fault> {
        let object = self.get_object(id)?;
        let current = object.prototype.map_or(JsValue::Null, JsValue::Object);
        if current == prototype {
            return Ok(true);
        }
        if !object.extensible || id == self.object_prototype {
            return Ok(false);
        }
        let prototype = match prototype {
            JsValue::Null => None,
            JsValue::Object(parent) => {
                self.get_object(parent)?;
                Some(parent)
            }
            JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                return Err(JsException::unsupported(
                    "native objects as prototypes are not implemented",
                )
                .into());
            }
            _ => return Err(invalid().into()),
        };
        let mut cursor = prototype;
        for _ in 0..128 {
            let Some(parent) = cursor else {
                break;
            };
            self.charge(1)?;
            if parent == id {
                return Ok(false);
            }
            cursor = self.get_object(parent)?.prototype;
        }
        if cursor.is_some() {
            return Err(JsError::Resource("prototype depth exceeded".into()).into());
        }
        self.get_object_mut(id)?.prototype = prototype;
        Ok(true)
    }

    fn reflect_operation_key_helper(&mut self) -> Result<JsValue, JsError> {
        const NAME: &str = "[[ReflectOperationKey]]";
        if let Some(helper) = self.cached_helper(NAME) {
            return Ok(helper);
        }
        let params = ["target", "key", "operation", "intrinsic"];
        let mut code: Vec<I> = params
            .iter()
            .enumerate()
            .map(|(index, name)| I::GetName {
                dst: index as u16,
                name: (*name).into(),
            })
            .collect();
        code.extend([
            I::ToPropertyKey { dst: 1, value: 1 },
            I::Constant {
                dst: 4,
                value: C::Undefined,
            },
            I::Call {
                dst: 0,
                callee: 3,
                this: 4,
                args: vec![2, 0, 1],
            },
            I::Return { value: 0 },
        ]);
        self.save_helper(NAME.into(), params.map(str::to_owned).into(), code, 5)
    }
}

#[cfg(test)]
#[path = "reflect_operations_tests.rs"]
mod tests;
