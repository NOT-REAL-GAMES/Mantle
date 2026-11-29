//! Reflect.construct and constructor prototype preparation, ECMA-262 edition 16.
//! Observable Gets/conversions execute in verified helper frames. Each growing
//! argument List belongs to that frame, including fatal/cancel cleanup.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

#[path = "reflect_construct_code.rs"]
mod code;

fn invalid() -> JsError {
    JsError::Verification("invalid constructor continuation arguments".into())
}

impl JsRuntime {
    pub(super) fn reflect_construct_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.reflect_construct_intrinsic == 0 {
            let JsValue::Object(id) = self.builtin("[[reflectConstruct]]")? else {
                return Err(invalid());
            };
            self.reflect_construct_intrinsic = id;
        }
        Ok(JsValue::Object(self.reflect_construct_intrinsic))
    }

    pub(super) fn call_reflect_construct(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let target = args.first().cloned().unwrap_or(JsValue::Undefined);
        // IsConstructor is a slot predicate, never a trial invocation. Symbol
        // and the abstract TypedArray have [[Construct]] even though it throws.
        if !self.array_from_is_constructor(target.clone())? {
            return Err(
                JsException::type_error("Reflect.construct target is not a constructor").into(),
            );
        }
        let new_target = if let Some(value) = args.get(2) {
            if !self.array_from_is_constructor(value.clone())? {
                return Err(JsException::type_error(
                    "Reflect.construct newTarget is not a constructor",
                )
                .into());
            }
            value.clone()
        } else {
            target.clone()
        };
        let helper = self.reflect_construct_helper()?;
        let intrinsic = self.reflect_construct_intrinsic()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                target,
                new_target,
                args.get(1).cloned().unwrap_or(JsValue::Undefined),
                intrinsic,
            ],
            destination,
            false,
            host,
        )
    }

    pub(super) fn prepare_guest_constructor(
        &mut self,
        function: u64,
        args: Vec<JsValue>,
        new_target: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        // Ordinary constructors have an own data prototype. This Get has no
        // observable callback, so keep the common path in the original frame
        // topology. Never cache a guest descriptor across invocations.
        if let JsValue::Object(id) = new_target {
            const PROTOTYPE: [u16; 9] = [112, 114, 111, 116, 111, 116, 121, 112, 101];
            let properties = &self.get_object(id)?.properties;
            let work = properties.iter().fold(1u64, |sum, property| {
                sum.saturating_add(match &property.key {
                    Key::String(name) => 1 + name.len().min(PROTOTYPE.len()) as u64,
                    Key::Symbol(_) => 1,
                })
            });
            self.charge(work)?;
            let prototype = self.get_object(id)?.properties.iter().find_map(|property| {
                if matches!(&property.key, Key::String(name) if name.as_slice() == PROTOTYPE)
                    && !property.accessor
                {
                    Some(property.value.clone())
                } else {
                    None
                }
            });
            if let Some(prototype) = prototype {
                let prototype = match prototype {
                    JsValue::Object(id) => {
                        self.get_object(id)?;
                        id
                    }
                    JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                        return Err(JsException::unsupported(
                            "native objects as constructor prototypes are not implemented",
                        )
                        .into());
                    }
                    _ => self.fallback_prototype(&new_target, self.object_prototype)?,
                };
                let object = self.object(ObjectKind::Ordinary, Some(prototype))?;
                return self.invoke_guest_prepared(
                    function,
                    JsValue::Undefined,
                    args,
                    destination,
                    Some(new_target),
                    Some(object),
                    host,
                );
            }
        }
        let helper = self.guest_constructor_helper()?;
        let intrinsic = self.reflect_construct_intrinsic()?;
        let list = self.arguments_adopt(args)?;
        let result = self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                JsValue::Object(function),
                new_target,
                list.clone(),
                intrinsic,
                JsValue::Object(self.object_prototype),
            ],
            destination,
            false,
            host,
        );
        self.claim_constructor_list(result, list)
    }

    pub(super) fn claim_constructor_list(
        &mut self,
        result: Result<InvocationResult, Fault>,
        list: JsValue,
    ) -> Result<InvocationResult, Fault> {
        match result {
            Ok(InvocationResult::Frame) => {
                let JsValue::Object(id) = list else {
                    return Err(invalid().into());
                };
                self.frames
                    .last_mut()
                    .expect("new constructor helper frame")
                    .typed_list = Some(id);
                Ok(InvocationResult::Frame)
            }
            result => {
                self.arguments_drop(&list)?;
                result
            }
        }
    }

    pub(super) fn consume_constructor_list(
        &mut self,
        list: &JsValue,
    ) -> Result<Vec<JsValue>, JsError> {
        let JsValue::Object(id) = list else {
            return Err(invalid());
        };
        if self
            .frames
            .last()
            .is_none_or(|frame| frame.typed_list != Some(*id))
        {
            return Err(invalid());
        }
        // Receipt preparation may fail; retain ownership until it succeeds.
        let values = self.arguments_take_for_call(list)?;
        self.frames.last_mut().expect("validated owner").typed_list = None;
        Ok(values)
    }

    pub(super) fn call_reflected_builtin_constructor(
        &mut self,
        name: &str,
        active: JsValue,
        new_target: Option<JsValue>,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "Object" && new_target.as_ref().is_none_or(|target| *target == active) {
            return Ok(InvocationResult::Value(match args.first() {
                None | Some(JsValue::Null | JsValue::Undefined) => self.ordinary()?,
                Some(value) => self.box_value(value.clone())?,
            }));
        }
        let fallback = match name {
            "Object" => self.object_prototype,
            "Number" => self.number_prototype,
            "String" => self.string_prototype,
            "Boolean" => self.boolean_prototype,
            "Date" => self.date_prototype,
            "RegExp" => self.regex_prototype,
            error => *self.error_prototypes.get(error).ok_or_else(invalid)?,
        };
        let helper = self.native_constructor_helper(name, args.len().min(7))?;
        let intrinsic = self.reflect_construct_intrinsic()?;
        let primitive = self.primitive_function()?;
        let mut parameters = vec![
            active.clone(),
            new_target.clone().unwrap_or(active),
            args.first().cloned().unwrap_or(JsValue::Undefined),
            args.get(1).cloned().unwrap_or(JsValue::Undefined),
            JsValue::Number(args.len() as f64),
            intrinsic,
            primitive,
        ];
        parameters
            .extend((2..7).map(|index| args.get(index).cloned().unwrap_or(JsValue::Undefined)));
        parameters.push(JsValue::Object(fallback));
        parameters.push(JsValue::Boolean(new_target.is_some()));
        self.invoke(
            helper,
            JsValue::Undefined,
            parameters,
            destination,
            false,
            host,
        )
    }

    pub(super) fn call_reflect_construct_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(JsValue::String(operation)) = args.first() else {
            return Err(invalid().into());
        };
        let operation = String::from_utf16(operation).map_err(|_| invalid())?;
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let value = match operation.as_str() {
            "object" => JsValue::Boolean(is_object(&arg(1))),
            "errorOptions" => match arg(1) {
                JsValue::Object(_) => JsValue::Boolean(true),
                JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                    return Err(JsException::unsupported(
                        "native Error options require exact HasProperty support",
                    )
                    .into());
                }
                _ => JsValue::Boolean(false),
            },
            "arrayLike" => {
                if !is_object(&arg(1)) {
                    return Err(
                        JsException::type_error("Reflect argument list is not an object").into(),
                    );
                }
                arg(1)
            }
            "length" => {
                let JsValue::Number(n) = arg(1) else {
                    return Err(invalid().into());
                };
                JsValue::Number(array_like::to_length(n) as f64)
            }
            "newList" => self.new_typed_list()?,
            "apply" => {
                let values = self.consume_constructor_list(&arg(2))?;
                return self.invoke(arg(1), arg(3), values, destination, false, host);
            }
            "construct" => {
                let values = self.consume_constructor_list(&arg(2))?;
                return self.invoke_target(
                    arg(1),
                    JsValue::Undefined,
                    values,
                    destination,
                    Some(arg(3)),
                    host,
                );
            }
            "guest" => {
                let JsValue::Object(function) = arg(1) else {
                    return Err(invalid().into());
                };
                let values = self.consume_constructor_list(&arg(2))?;
                return self.invoke_guest_prepared(
                    function,
                    JsValue::Undefined,
                    values,
                    destination,
                    Some(arg(3)),
                    Some(arg(4)),
                    host,
                );
            }
            "prototype" => match arg(1) {
                value @ JsValue::Object(id) => {
                    self.get_object(id)?;
                    value
                }
                JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                    return Err(JsException::unsupported(
                        "native objects as constructor prototypes are not implemented",
                    )
                    .into());
                }
                _ => {
                    // The fallback comes from GetFunctionRealm(newTarget),
                    // which throws for a revoked Proxy.
                    self.proxy_function_realm(arg(3))?;
                    match arg(2) {
                        JsValue::Object(fallback) => {
                            JsValue::Object(self.fallback_prototype(&arg(3), fallback)?)
                        }
                        fallback => fallback,
                    }
                }
            },
            "ordinary" | "error" => {
                let JsValue::Object(prototype) = arg(1) else {
                    return Err(invalid().into());
                };
                let kind = if operation == "ordinary" {
                    ObjectKind::Ordinary
                } else {
                    ObjectKind::Error
                };
                self.object(kind, Some(prototype))?
            }
            "boxed" => {
                let JsValue::Object(prototype) = arg(1) else {
                    return Err(invalid().into());
                };
                if !matches!(
                    arg(2),
                    JsValue::Number(_) | JsValue::String(_) | JsValue::Boolean(_)
                ) {
                    return Err(invalid().into());
                }
                self.object(ObjectKind::Boxed(arg(2)), Some(prototype))?
            }
            "boolean" => JsValue::Boolean(arg(1).is_truthy()),
            "hidden" => {
                let JsValue::Object(object) = arg(1) else {
                    return Err(invalid().into());
                };
                let JsValue::String(name) = arg(2) else {
                    return Err(invalid().into());
                };
                let name = String::from_utf16(&name).map_err(|_| invalid())?;
                self.hidden(object, &name, arg(3))?;
                arg(1)
            }
            "dateBrand" => JsValue::Boolean(matches!(arg(1), JsValue::Object(id)
                if matches!(self.get_object(id)?.kind, ObjectKind::Date(_)))),
            "dateTime" => {
                let JsValue::Object(id) = arg(1) else {
                    return Err(invalid().into());
                };
                let ObjectKind::Date(value) = self.get_object(id)?.kind else {
                    return Err(invalid().into());
                };
                JsValue::Number(value)
            }
            "now" => JsValue::Number(now_millis()),
            "dateSingle" => {
                let value = match arg(1) {
                    JsValue::String(text) => {
                        self.charge_category(text.len() as u64, ChargeKind::String)?;
                        self.charge_bytes(text.len().saturating_mul(3))?;
                        super::super::date::parse(&String::from_utf16_lossy(&text))?
                    }
                    value if !is_object(&value) => {
                        super::super::date::clip(self.number_value(&value)?)
                    }
                    _ => return Err(invalid().into()),
                };
                JsValue::Number(value)
            }
            "dateParts" => {
                let values = args.get(1..).ok_or_else(invalid)?;
                if !(2..=7).contains(&values.len()) {
                    return Err(invalid().into());
                }
                let mut parts = [0.0; 7];
                for (target, value) in parts.iter_mut().zip(values) {
                    let JsValue::Number(n) = value else {
                        return Err(invalid().into());
                    };
                    *target = *n;
                }
                JsValue::Number(super::super::date::construct(&parts[..values.len()], true)?)
            }
            "dateCreate" => {
                let (JsValue::Object(prototype), JsValue::Number(value)) = (arg(1), arg(2)) else {
                    return Err(invalid().into());
                };
                self.object(
                    ObjectKind::Date(super::super::date::clip(value)),
                    Some(prototype),
                )?
            }
            "regexpBrand" => JsValue::Boolean(matches!(arg(1), JsValue::Object(id)
                if matches!(self.get_object(id)?.kind, ObjectKind::RegExp(_)))),
            "regexpSource" | "regexpFlags" => {
                let JsValue::Object(id) = arg(1) else {
                    return Err(invalid().into());
                };
                let ObjectKind::RegExp(regex) = &self.get_object(id)?.kind else {
                    return Err(invalid().into());
                };
                let length = if operation == "regexpSource" {
                    regex.source.len()
                } else {
                    5
                };
                self.charge_category(length as u64, ChargeKind::Regex)?;
                self.charge_bytes(length * 4 + 64)?;
                let ObjectKind::RegExp(regex) = &self.get_object(id)?.kind else {
                    return Err(invalid().into());
                };
                if operation == "regexpSource" {
                    JsValue::utf16(regex.source.clone())
                } else {
                    JsValue::string(regex.flags())
                }
            }
            "regexpAllocate" => {
                let JsValue::Object(prototype) = arg(1) else {
                    return Err(invalid().into());
                };
                let value = self.new_regex(Vec::new(), Vec::new())?;
                let JsValue::Object(id) = value else {
                    return Err(invalid().into());
                };
                self.get_object_mut(id)?.prototype = Some(prototype);
                value
            }
            "regexpInitialize" => {
                let (JsValue::Object(id), JsValue::String(source), JsValue::String(flags)) =
                    (arg(1), arg(2), arg(3))
                else {
                    return Err(invalid().into());
                };
                if !matches!(self.get_object(id)?.kind, ObjectKind::RegExp(_)) {
                    return Err(invalid().into());
                }
                if source.len() > crate::js::regexp::MAX_SOURCE_UNITS {
                    return Err(JsError::Resource(
                        "regular expression source limit exceeded".into(),
                    )
                    .into());
                }
                self.charge_category((source.len() + flags.len()) as u64, ChargeKind::Regex)?;
                self.charge_bytes((source.len() + flags.len()) * 2 + source.len() * 16 + 4096)?;
                let regex = self.build_regex(source.to_vec(), &flags)?;
                self.charge_bytes(regex.heap_bytes() - (source.len() * 16 + 4096))?;
                self.get_object_mut(id)?.kind = ObjectKind::RegExp(regex);
                // Fresh, unpublished RegExpAlloc owns nonconfigurable writable
                // lastIndex; no guest can have replaced it during conversion.
                self.set_with_throw(
                    &JsValue::Object(id),
                    key("lastIndex"),
                    JsValue::Number(0.0),
                    host,
                    true,
                )?;
                JsValue::Object(id)
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }
}

#[cfg(test)]
#[path = "reflect_construct_tests.rs"]
mod tests;
