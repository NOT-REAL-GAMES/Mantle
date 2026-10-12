//! Edition-16 Object utilities. Guest conversions and iterator operations use
//! trusted continuation frames; own descriptors never invoke value getters.
use super::object_spread::{DataKey, KeyRef};
use super::*;
use JsConstant as C;
use JsInstruction as I;

fn utility_object_id(value: &JsValue) -> Result<u64, JsError> {
    match value {
        JsValue::Object(id) => Ok(*id),
        _ => Err(JsError::Verification(
            "Object utility requires an internal object handle".into(),
        )),
    }
}

struct DescriptorValues {
    value: JsValue,
    getter: JsValue,
    setter: JsValue,
    accessor: bool,
    writable: bool,
    enumerable: bool,
    configurable: bool,
}

impl JsRuntime {
    fn object_utility_intrinsic(&mut self, index: usize) -> Result<JsValue, JsError> {
        const NAMES: [&str; 4] = [
            "[[objectUtility.hasOwn]]",
            "[[objectUtility.entry]]",
            "[[objectUtility.define]]",
            "[[objectUtility.descriptor]]",
        ];
        let name = NAMES
            .get(index)
            .ok_or_else(|| JsError::Internal("unknown Object utility intrinsic".into()))?;
        if self.object_utility_intrinsics[index] != 0 {
            return Ok(JsValue::Object(self.object_utility_intrinsics[index]));
        }
        let function = self.builtin(name)?;
        self.object_utility_intrinsics[index] = utility_object_id(&function)?;
        Ok(function)
    }
    pub(super) fn call_object_utility(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let result = match name {
            "Object.is" => {
                let left = arg(0);
                let right = arg(1);
                if let (JsValue::BigInt(a), JsValue::BigInt(b)) = (&left, &right) {
                    return self.bigint_operation(
                        BigIntRequest::Binary {
                            op: JsBinaryOp::StrictEqual,
                            left: a.clone(),
                            right: b.clone(),
                        },
                        destination,
                        host,
                    );
                }
                // SameValue has no coercions. BigInt equality uses the yielding
                // kernel; strings retain the existing admitted direct compare.
                if let (JsValue::String(left), JsValue::String(right)) = (&left, &right) {
                    if Arc::ptr_eq(left, right) {
                        return Ok(InvocationResult::Value(JsValue::Boolean(true)));
                    }
                    if left.len() == right.len() {
                        self.charge(left.len() as u64)?;
                    }
                }
                JsValue::Boolean(same_value(&left, &right))
            }
            "Object.hasOwn" => {
                let target = self.object_utility_box(arg(0))?;
                let property = arg(1);
                let helper = self.has_own_helper()?;
                let finish = self.object_utility_intrinsic(0)?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![target, property, finish],
                    destination,
                    false,
                    host,
                );
            }
            "[[objectUtility.hasOwn]]" => {
                let target = self.object_utility_native_descriptor_target(arg(0))?;
                let property = DataKey::Primitive(arg(1));
                let name = self.data_key(&property)?;
                self.charge(name.scan_work(self.get_object(target)?))?;
                let name = self.data_key(&property)?;
                let object = self.get_object(target)?;
                let typed_present = if let (ObjectKind::TypedArray(view), KeyRef::String(text)) =
                    (&object.kind, name)
                {
                    typed_arrays::canonical_units(text)
                        .map(|index| self.typed_valid(*view, index))
                        .transpose()?
                        .unwrap_or(false)
                } else {
                    false
                };
                let present = typed_present
                    || object
                        .properties
                        .iter()
                        .any(|property| name.matches(&property.key))
                    || matches!(&object.kind, ObjectKind::Boxed(JsValue::String(text))
                        if name.index().is_some_and(|index| (index as usize) < text.len()));
                JsValue::Boolean(present)
            }
            "Object.fromEntries" => {
                let iterable = arg(0);
                if matches!(iterable, JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "Object.fromEntries input is null or undefined",
                    )
                    .into());
                }
                let target = self.ordinary()?;
                let helper = self.get_from_entries_helper()?;
                let entry = self.object_utility_intrinsic(1)?;
                let define = self.object_utility_intrinsic(2)?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![iterable, target, entry, define],
                    destination,
                    false,
                    host,
                );
            }
            "[[objectUtility.entry]]" => {
                let entry = arg(0);
                if !is_object(&entry) {
                    return Err(JsException::type_error(
                        "Object.fromEntries iterator value is not an object",
                    )
                    .into());
                }
                entry
            }
            "[[objectUtility.define]]" => {
                let JsValue::Object(target) = arg(0) else {
                    return Err(JsError::Verification(
                        "Object utility result must be ordinary".into(),
                    )
                    .into());
                };
                self.define_ordinary_data(target, DataKey::Primitive(arg(1)), arg(2))?;
                JsValue::Undefined
            }
            "Object.getOwnPropertyDescriptors" => {
                let boxed = self.object_utility_box(arg(0))?;
                let source = self.object_utility_native_descriptor_target(boxed)?;
                let target = self.ordinary()?;
                let helper = self.descriptors_helper()?;
                let next = self.spread_intrinsic(0)?;
                let descriptor = self.object_utility_intrinsic(3)?;
                let define = self.spread_intrinsic(2)?;
                let state = self.descriptor_snapshot(source, utility_object_id(&target)?)?;
                let result = self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![JsValue::Object(state), target, next, descriptor, define],
                    destination,
                    false,
                    host,
                );
                match result {
                    Ok(InvocationResult::Frame) => {
                        self.frames
                            .last_mut()
                            .expect("descriptor helper frame")
                            .spread_state = Some(state);
                        return Ok(InvocationResult::Frame);
                    }
                    Ok(InvocationResult::Value(_)) => {
                        self.release_object_spread(state);
                        return Err(JsError::Internal(
                            "descriptor helper did not create a frame".into(),
                        )
                        .into());
                    }
                    Err(error) => {
                        self.release_object_spread(state);
                        return Err(error);
                    }
                }
            }
            "[[objectUtility.descriptor]]" => {
                let JsValue::Object(state) = arg(0) else {
                    return Err(
                        JsError::Verification("descriptor snapshot is missing".into()).into(),
                    );
                };
                self.snapshot_descriptor(state)?
            }
            _ => return Err(JsError::Internal("unknown Object utility".into()).into()),
        };
        Ok(InvocationResult::Value(result))
    }
    fn object_utility_box(&mut self, value: JsValue) -> ResultValue {
        if matches!(value, JsValue::Undefined | JsValue::Null) {
            return Err(
                JsException::type_error("cannot convert null or undefined to object").into(),
            );
        }
        self.box_value(value)
    }
    fn object_utility_native_descriptor_target(&self, value: JsValue) -> Result<u64, Fault> {
        match value {
            JsValue::Object(id) => {
                if matches!(
                    self.get_object(id)?.kind,
                    ObjectKind::ArgumentList(_)
                        | ObjectKind::IteratorRecord(_)
                        | ObjectKind::ObjectSpread(_)
                        | ObjectKind::Json(_)
                        | ObjectKind::LegacyString(_)
                        | ObjectKind::HtmlString(_)
                        | ObjectKind::DynamicFunction(_)
                ) {
                    return Err(JsError::Verification(
                        "private state has no guest own descriptors".into(),
                    )
                    .into());
                }
                Ok(id)
            }
            JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsError::Unsupported(
                "native own-property descriptor capability is not implemented".into(),
            )
            .into()),
            _ => Err(JsError::Verification("Object utility target was not boxed".into()).into()),
        }
    }

    /// Materialize an own descriptor without a Property/key clone. In particular,
    /// mapped Arguments reads its live parameter cell instead of the stored value.
    pub(super) fn own_descriptor_object(&mut self, source: u64, name: DataKey) -> ResultValue {
        let lookup = self.data_key(&name)?;
        self.charge(lookup.scan_work(self.get_object(source)?))?;
        let lookup = self.data_key(&name)?;
        let object = self.get_object(source)?;
        let position = object
            .properties
            .iter()
            .position(|property| lookup.matches(&property.key));
        let mapping_work = if let ObjectKind::Arguments {
            environment,
            mapped,
        } = &object.kind
        {
            lookup
                .index()
                .and_then(|index| mapped.get(&index))
                .map_or(0, |binding| {
                    let count = match self.heap.get(environment) {
                        Some(HeapEntry::Environment { bindings, .. }) => bindings.len(),
                        _ => 0,
                    };
                    (binding.len() as u64 + 1).saturating_mul(2 * (count as u64 + 1))
                })
        } else {
            0
        };
        self.charge(mapping_work)?;
        let lookup = self.data_key(&name)?;
        let object = self.get_object(source)?;
        let descriptor = if let Some(index) = position {
            // Pre-admit all potentially copied payloads before cloning values.
            let property = &object.properties[index];
            let live = if let ObjectKind::Arguments {
                environment,
                mapped,
            } = &object.kind
            {
                lookup
                    .index()
                    .and_then(|index| mapped.get(&index))
                    .and_then(|binding| match self.heap.get(environment) {
                        Some(HeapEntry::Environment { bindings, .. }) => bindings
                            .get(binding)
                            .and_then(|binding| binding.value.as_ref()),
                        _ => None,
                    })
                    .unwrap_or(&property.value)
            } else {
                &property.value
            };
            let bytes = value_bytes(live)
                .checked_add(property.getter.as_ref().map_or(0, value_bytes))
                .and_then(|bytes| {
                    bytes.checked_add(property.setter.as_ref().map_or(0, value_bytes))
                })
                .ok_or_else(|| JsError::Resource("descriptor storage exhausted".into()))?;
            self.charge_bytes(bytes)?;
            // No guest operation or collection occurs across this reborrow.
            let object = self.get_object(source)?;
            let property = &object.properties[index];
            let live = if let ObjectKind::Arguments {
                environment,
                mapped,
            } = &object.kind
            {
                self.data_key(&name)?
                    .index()
                    .and_then(|index| mapped.get(&index))
                    .and_then(|binding| match self.heap.get(environment) {
                        Some(HeapEntry::Environment { bindings, .. }) => bindings
                            .get(binding)
                            .and_then(|binding| binding.value.as_ref()),
                        _ => None,
                    })
                    .unwrap_or(&property.value)
            } else {
                &property.value
            };
            DescriptorValues {
                value: live.clone(),
                getter: property.getter.clone().unwrap_or(JsValue::Undefined),
                setter: property.setter.clone().unwrap_or(JsValue::Undefined),
                accessor: property.accessor,
                writable: property.writable,
                enumerable: property.enumerable,
                configurable: property.configurable,
            }
        } else if let (ObjectKind::TypedArray(view), KeyRef::String(text)) = (&object.kind, lookup)
        {
            let Some(index) = typed_arrays::canonical_units(text) else {
                return Ok(JsValue::Undefined);
            };
            if !self.typed_valid(*view, index)? {
                return Ok(JsValue::Undefined);
            }
            DescriptorValues {
                value: self.typed_read_value(*view, index as u64)?,
                getter: JsValue::Undefined,
                setter: JsValue::Undefined,
                accessor: false,
                writable: true,
                enumerable: true,
                configurable: true,
            }
        } else if let ObjectKind::Boxed(JsValue::String(text)) = &object.kind {
            let Some(unit) = lookup
                .index()
                .and_then(|index| text.get(index as usize))
                .copied()
            else {
                return Ok(JsValue::Undefined);
            };
            self.charge_bytes(
                value_bytes(&JsValue::Undefined) + 2 + 2 * std::mem::size_of::<usize>(),
            )?;
            DescriptorValues {
                value: JsValue::utf16(vec![unit]),
                getter: JsValue::Undefined,
                setter: JsValue::Undefined,
                accessor: false,
                writable: false,
                enumerable: true,
                configurable: false,
            }
        } else {
            return Ok(JsValue::Undefined);
        };
        let target = self.ordinary()?;
        let id = utility_object_id(&target)?;
        let first = if descriptor.accessor { "get" } else { "value" };
        let second = if descriptor.accessor {
            "set"
        } else {
            "writable"
        };
        for (name, value) in [
            (
                first,
                if descriptor.accessor {
                    descriptor.getter
                } else {
                    descriptor.value
                },
            ),
            (
                second,
                if descriptor.accessor {
                    descriptor.setter
                } else {
                    JsValue::Boolean(descriptor.writable)
                },
            ),
            ("enumerable", JsValue::Boolean(descriptor.enumerable)),
            ("configurable", JsValue::Boolean(descriptor.configurable)),
        ] {
            self.define_ordinary_data(id, DataKey::Primitive(JsValue::string(name)), value)?;
        }
        Ok(target)
    }

    fn has_own_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ObjectHasOwn]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        self.save_helper(
            name.into(),
            vec!["target".into(), "key".into(), "finish".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "target".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "key".into(),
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
                    this: 3,
                    args: vec![0, 1],
                },
                I::Return { value: 0 },
            ],
            4,
        )
    }
    fn get_from_entries_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ObjectFromEntries]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        self.save_helper(
            name.into(),
            vec![
                "items".into(),
                "target".into(),
                "entry".into(),
                "define".into(),
            ],
            vec![
                I::GetName {
                    dst: 0,
                    name: "items".into(),
                }, // 0
                I::GetName {
                    dst: 1,
                    name: "target".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "entry".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "define".into(),
                },
                I::Constant {
                    dst: 4,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 5,
                    value: C::String(key("0").into()),
                },
                I::Constant {
                    dst: 6,
                    value: C::String(key("1").into()),
                },
                I::GetIterator { dst: 7, value: 0 },
                I::IteratorStep {
                    dst: 8,
                    iterator: 7,
                }, // 8
                I::JumpIfFalse {
                    condition: 8,
                    target: 22,
                },
                I::IteratorValue {
                    dst: 9,
                    iterator: 7,
                },
                I::PushFinally { target: 23 },
                I::Call {
                    dst: 9,
                    callee: 2,
                    this: 4,
                    args: vec![9],
                },
                I::GetProperty {
                    dst: 10,
                    object: 9,
                    key: 5,
                },
                I::GetProperty {
                    dst: 11,
                    object: 9,
                    key: 6,
                },
                I::ToPropertyKey { dst: 10, value: 10 },
                I::Call {
                    dst: 8,
                    callee: 3,
                    this: 4,
                    args: vec![1, 10, 11],
                },
                I::PopFinally,
                // Drop the last entry/key/value before the next potentially yielding
                // step; the result object alone retains successfully copied values.
                I::Constant {
                    dst: 9,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 10,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 11,
                    value: C::Undefined,
                },
                I::Jump { target: 8 },
                I::Return { value: 1 },           // 22
                I::IteratorClose { iterator: 7 }, // 23
                I::EndFinally,
            ],
            12,
        )
    }
    fn descriptors_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ObjectGetOwnPropertyDescriptors]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        self.save_helper(
            name.into(),
            ["state", "target", "next", "descriptor", "define"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            vec![
                I::GetName {
                    dst: 0,
                    name: "state".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "target".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "next".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "descriptor".into(),
                },
                I::GetName {
                    dst: 4,
                    name: "define".into(),
                },
                I::Constant {
                    dst: 5,
                    value: C::Undefined,
                },
                I::Call {
                    dst: 6,
                    callee: 2,
                    this: 5,
                    args: vec![0],
                }, // 6
                I::Binary {
                    dst: 7,
                    op: JsBinaryOp::StrictNotEqual,
                    left: 6,
                    right: 5,
                },
                I::JumpIfFalse {
                    condition: 7,
                    target: 15,
                },
                I::Call {
                    dst: 8,
                    callee: 3,
                    this: 5,
                    args: vec![0],
                },
                I::Binary {
                    dst: 7,
                    op: JsBinaryOp::StrictNotEqual,
                    left: 8,
                    right: 5,
                },
                I::JumpIfFalse {
                    condition: 7,
                    target: 6,
                },
                I::Call {
                    dst: 7,
                    callee: 4,
                    this: 5,
                    args: vec![0, 8],
                },
                I::Constant {
                    dst: 8,
                    value: C::Undefined,
                },
                I::Jump { target: 6 },
                I::Return { value: 1 },
            ],
            9,
        )
    }
}

#[cfg(test)]
#[path = "object_builtins_tests.rs"]
mod tests;
