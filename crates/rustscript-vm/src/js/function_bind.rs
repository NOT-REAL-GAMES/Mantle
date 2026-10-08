//! ECMA-262 edition 16, 20.2.3.2 and 10.4.1.3: Function.prototype.bind.
//! Capture [[Prototype]] before any observable metadata Get, then run those
//! Gets in a normal helper frame. Bound invocation/argument forwarding stays
//! in arguments_list.rs. Native callable descriptor/prototype queries, Proxy
//! traps and foreign-realm object transfer are not available in this VM.
use super::*;
use JsConstant as C;
use JsInstruction as I;

const LENGTH: [u16; 6] = [108, 101, 110, 103, 116, 104];
const NAME: [u16; 4] = [110, 97, 109, 101];
const PREFIX: [u16; 6] = [98, 111, 117, 110, 100, 32];
const INTRINSICS: [&str; 2] = ["[[functionBind.length]]", "[[functionBind.name]]"];

fn storage_error() -> JsError {
    JsError::Resource("bound function metadata storage exhausted".into())
}
fn invalid() -> JsError {
    JsError::Verification("invalid bound function metadata operation".into())
}

impl JsRuntime {
    pub(super) fn call_function_bind(
        &mut self,
        target: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.type_of(&target) != "function" {
            return Err(JsException::type_error("bind receiver is not callable").into());
        }
        let JsValue::Object(target_id) = target else {
            return Err(JsException::unsupported(
                "native callable prototype and own metadata descriptors are not implemented for bind",
            )
            .into());
        };
        let prototype = self.get_object(target_id)?.prototype;
        let bound_this = args.first().cloned().unwrap_or(JsValue::Undefined);
        let bound_args = self.copy_arguments(args.get(1..).unwrap_or_default())?;
        let bound = self.object(
            ObjectKind::Bound {
                target: target.clone(),
                this: bound_this,
                args: bound_args,
            },
            prototype,
        )?;
        let JsValue::Object(bound_id) = bound else {
            return Err(invalid().into());
        };
        // No guest can observe this unfinished object. Reserve its two future
        // data descriptors before callbacks and retain spare capacity at GC.
        self.reserve_bound_metadata(bound_id)?;
        let count = self.get_object(target_id)?.properties.len();
        self.charge((count as u64).saturating_mul(8).saturating_add(1))?;
        let has_length = self
            .get_object(target_id)?
            .properties
            .iter()
            .any(|property| property.key.as_string().is_some_and(|name| name == LENGTH));
        if has_length {
            self.charge_bound_metadata_get(target_id, &LENGTH)?;
        }
        let helper = self.function_bind_helper()?;
        let length = self.function_bind_intrinsic(0)?;
        let name = self.function_bind_intrinsic(1)?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![bound, target, JsValue::Boolean(has_length), length, name],
            destination,
            false,
            host,
        )
    }

    pub(super) fn call_function_bind_metadata(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
    ) -> Result<InvocationResult, Fault> {
        let Some(JsValue::Object(id)) = args.first() else {
            return Err(invalid().into());
        };
        let id = *id;
        let (target, count) = match &self.get_object(id)?.kind {
            ObjectKind::Bound {
                target: JsValue::Object(target),
                args,
                ..
            } => (*target, args.len()),
            _ => return Err(invalid().into()),
        };
        let value = args.get(1).cloned().unwrap_or(JsValue::Undefined);
        match name {
            "[[functionBind.length]]" => {
                // Only a primitive Number participates. No ToNumber, numeric
                // string parsing, ToPrimitive or inherited length is involved.
                let length = match value {
                    JsValue::Number(value) if value == f64::INFINITY => value,
                    JsValue::Number(value) if value.is_finite() && value > 0.0 => {
                        (value.trunc() - count as f64).max(0.0)
                    }
                    _ => 0.0,
                };
                self.define_bound_metadata(id, &LENGTH, JsValue::Number(length))?;
                // The following helper Get may traverse an arbitrary ordinary
                // prototype chain. Charge comparisons before scanning, and
                // cover the subsequent accessor/data lookup traversals too.
                self.charge_bound_metadata_get(target, &NAME)?;
            }
            "[[functionBind.name]]" => {
                let suffix = match &value {
                    JsValue::String(text) => text.as_ref(),
                    _ => &[],
                };
                let count = PREFIX
                    .len()
                    .checked_add(suffix.len())
                    .ok_or_else(storage_error)?;
                self.charge_category(count as u64, ChargeKind::String)?;
                // Vec and immutable Arc overlap during conversion. Pre-admit
                // both payloads/header, then any allocator excess capacity.
                let bytes = count
                    .checked_mul(4)
                    .and_then(|n| n.checked_add(2 * std::mem::size_of::<usize>()))
                    .ok_or_else(storage_error)?;
                self.charge_bytes(bytes)?;
                let mut text = Vec::new();
                text.try_reserve_exact(count).map_err(|_| storage_error())?;
                self.charge_bytes(
                    text.capacity()
                        .checked_sub(count)
                        .and_then(|n| n.checked_mul(2))
                        .ok_or_else(storage_error)?,
                )?;
                text.extend_from_slice(&PREFIX);
                text.extend_from_slice(suffix);
                self.define_bound_metadata(id, &NAME, JsValue::utf16(text))?;
            }
            _ => return Err(invalid().into()),
        }
        Ok(InvocationResult::Value(JsValue::Undefined))
    }

    fn reserve_bound_metadata(&mut self, id: u64) -> Result<(), JsError> {
        if !self.get_object(id)?.properties.is_empty() {
            return Err(invalid());
        }
        let unit = std::mem::size_of::<Property>();
        self.charge_bytes(2 * unit)?;
        self.get_object_mut(id)?
            .properties
            .try_reserve_exact(2)
            .map_err(|_| storage_error())?;
        let extra = self
            .get_object(id)?
            .properties
            .capacity()
            .checked_sub(2)
            .and_then(|n| n.checked_mul(unit))
            .ok_or_else(storage_error)?;
        self.charge_bytes(extra)
    }

    fn define_bound_metadata(
        &mut self,
        id: u64,
        name: &[u16],
        value: JsValue,
    ) -> Result<(), JsError> {
        let object = self.get_object(id)?;
        let expected = usize::from(name == NAME);
        if !matches!(object.kind, ObjectKind::Bound { .. })
            || !object.extensible
            || object.properties.len() != expected
            || object.properties.capacity() <= expected
            || (name != LENGTH && name != NAME)
            || (expected == 1
                && !object.properties[0]
                    .key
                    .as_string()
                    .is_some_and(|key| key == LENGTH))
        {
            return Err(invalid());
        }
        self.charge_bytes(name.len() * 2 + value_bytes(&value) + 96)?;
        let mut key = Vec::new();
        key.try_reserve_exact(name.len())
            .map_err(|_| storage_error())?;
        self.charge_bytes(
            key.capacity()
                .checked_sub(name.len())
                .and_then(|n| n.checked_mul(2))
                .ok_or_else(storage_error)?,
        )?;
        key.extend_from_slice(name);
        self.get_object_mut(id)?.properties.push(Property {
            key: Key::String(key),
            value,
            getter: None,
            setter: None,
            accessor: false,
            writable: false,
            enumerable: false,
            configurable: true,
        });
        Ok(())
    }

    fn charge_bound_metadata_get(&mut self, mut id: u64, key: &[u16]) -> Result<(), JsError> {
        for _ in 0..128 {
            let count = self.get_object(id)?.properties.len();
            // The pre-scan plus GetProperty's accessor/data scans. Key length
            // is at most six; no unmetered long-prefix string comparison.
            self.charge(
                (count as u64)
                    .saturating_mul(key.len() as u64 + 2)
                    .saturating_add(1)
                    .saturating_mul(3),
            )?;
            let object = self.get_object(id)?;
            if object
                .properties
                .iter()
                .any(|p| p.key.as_string().is_some_and(|name| name == key))
            {
                return Ok(());
            }
            let Some(parent) = object.prototype else {
                return Ok(());
            };
            id = parent;
        }
        Err(JsError::Resource("prototype depth exceeded".into()))
    }

    fn function_bind_intrinsic(&mut self, index: usize) -> Result<JsValue, JsError> {
        let name = INTRINSICS.get(index).ok_or_else(invalid)?;
        if self.function_bind_intrinsics[index] == 0 {
            let JsValue::Object(id) = self.builtin(name)? else {
                return Err(invalid());
            };
            self.function_bind_intrinsics[index] = id;
        }
        Ok(JsValue::Object(self.function_bind_intrinsics[index]))
    }

    fn function_bind_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[FunctionBindMetadata]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        self.save_helper(
            name.into(),
            ["bound", "target", "hasLength", "length", "name"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            vec![
                I::GetName {
                    dst: 0,
                    name: "bound".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "target".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "hasLength".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "length".into(),
                },
                I::GetName {
                    dst: 4,
                    name: "name".into(),
                },
                I::Constant {
                    dst: 5,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 7,
                    value: C::Number(0.0),
                },
                I::JumpIfFalse {
                    condition: 2,
                    target: 10,
                },
                I::Constant {
                    dst: 6,
                    value: C::String(LENGTH.to_vec().into()),
                },
                I::GetProperty {
                    dst: 7,
                    object: 1,
                    key: 6,
                },
                I::Call {
                    dst: 7,
                    callee: 3,
                    this: 5,
                    args: vec![0, 7],
                },
                I::Constant {
                    dst: 6,
                    value: C::String(NAME.to_vec().into()),
                },
                I::GetProperty {
                    dst: 8,
                    object: 1,
                    key: 6,
                },
                I::Call {
                    dst: 8,
                    callee: 4,
                    this: 5,
                    args: vec![0, 8],
                },
                I::Return { value: 0 },
            ],
            9,
        )
    }
}

#[cfg(test)]
#[path = "function_bind_tests.rs"]
mod tests;
