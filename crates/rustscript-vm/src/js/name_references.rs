//! Captured identifier References for authored binding/assignment evaluation.
//! Callback effects may change a binding's value or remove it, but cannot make
//! PutValue resolve a different environment from the one selected originally.
use super::*;

#[derive(Clone, Copy, Debug)]
enum ReferenceBase {
    Environment(u64),
    Global(u64),
    /// The binding object of a `with` environment.
    With(u64),
    Unresolvable,
}

#[derive(Clone, Debug)]
pub(super) struct NameReference {
    base: ReferenceBase,
    name: String,
    strict: bool,
}
impl NameReference {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        match self.base {
            ReferenceBase::Environment(id)
            | ReferenceBase::Global(id)
            | ReferenceBase::With(id) => pending.push(id),
            ReferenceBase::Unresolvable => {}
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>().saturating_add(self.name.capacity())
    }
}

/// The binding under which a `with` environment holds its object. It starts
/// with a NUL, which no IdentifierName contains.
const WITH_OBJECT: &str = "\0with";

fn invalid() -> JsError {
    JsError::Verification("invalid captured name reference".into())
}

impl JsRuntime {
    fn name_reference_environment_charge(
        &mut self,
        environment: u64,
        name: &str,
    ) -> Result<(), JsError> {
        let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&environment) else {
            return Err(invalid());
        };
        // BTreeMap performs a bounded number of string comparisons per level.
        // Charge their worst-case equal-prefix work before the lookup itself.
        let count = bindings.len() as u64;
        let levels = u64::from(count.checked_ilog2().unwrap_or(0)) + 1;
        let comparisons = count.min(levels.saturating_mul(12));
        self.charge(1 + comparisons.saturating_mul(1 + name.len() as u64))
    }

    fn name_reference_key(&mut self, name: &str) -> Result<Key, JsError> {
        self.charge(1 + name.len() as u64)?;
        // UTF-8 byte count bounds the number of UTF-16 code units.
        self.charge_bytes(name.len().saturating_mul(2))?;
        Ok(pkey(name))
    }

    fn name_reference_global_has(&mut self, mut id: u64, name: &Key) -> Result<bool, Fault> {
        for _ in 0..128 {
            let count = self.get_object(id)?.properties.len();
            self.charge(1 + count as u64)?;
            let comparisons =
                self.get_object(id)?
                    .properties
                    .iter()
                    .fold(0u64, |work, property| match (&property.key, name) {
                        (Key::String(a), Key::String(b)) if a.len() == b.len() => {
                            work.saturating_add(a.len() as u64)
                        }
                        _ => work,
                    });
            self.charge(comparisons)?;
            if let Some(view) = self.typed_view(id)?
                && let Some(index) = typed_arrays::canonical_index(name)
            {
                return self.typed_valid(view, index).map_err(Into::into);
            }
            let object = self.get_object(id)?;
            if Self::object_property_slot(object, name).is_some()
                || self.string_index(id, name)?.is_some()
            {
                return Ok(true);
            }
            let Some(parent) = object.prototype else {
                return Ok(false);
            };
            id = parent;
        }
        Err(JsError::Resource("prototype depth exceeded".into()).into())
    }

    fn capture_name_reference(
        &mut self,
        mut environment: u64,
        name: String,
        strict: bool,
    ) -> Result<JsValue, Fault> {
        let base = loop {
            self.name_reference_environment_charge(environment, &name)?;
            let Some(HeapEntry::Environment {
                bindings, parent, ..
            }) = self.heap.get(&environment)
            else {
                return Err(invalid().into());
            };
            if bindings.contains_key(&name) {
                break ReferenceBase::Environment(environment);
            }
            if let Some(parent) = *parent {
                environment = parent;
                continue;
            }
            let key = self.name_reference_key(&name)?;
            break if self.name_reference_global_has(self.global_object, &key)? {
                ReferenceBase::Global(self.global_object)
            } else {
                ReferenceBase::Unresolvable
            };
        };
        self.object(
            ObjectKind::NameReference(Box::new(NameReference { base, name, strict })),
            None,
        )
        .map_err(Into::into)
    }

    /// ECMA-262 14.11.2: push an object Environment Record whose binding
    /// object is ToObject(value). The record is an ordinary environment that
    /// holds the object under a name no identifier can spell, so declarative
    /// lookups pass through it unchanged.
    pub(super) fn enter_with(&mut self, value: JsValue) -> Result<(), Fault> {
        if self.frames.last().ok_or_else(invalid)?.scopes.len() >= 256 {
            return Err(JsError::Resource("lexical scope depth exceeded".into()).into());
        }
        if matches!(value, JsValue::Undefined | JsValue::Null) {
            return Err(
                JsException::type_error("with statement object is null or undefined").into(),
            );
        }
        let object = self.box_value(value)?;
        let parent = self.frames.last().ok_or_else(invalid)?.environment;
        self.charge_bytes(WITH_OBJECT.len() + value_bytes(&object) + 96)?;
        let mut bindings = BTreeMap::new();
        bindings.insert(WITH_OBJECT.to_owned(), Binding::variable(object, false));
        let environment = self.allocate(HeapEntry::Environment {
            private_names: None,
            parent: Some(parent),
            bindings,
        })?;
        self.charge_bytes(std::mem::size_of::<u64>())?;
        let frame = self.frames.last_mut().ok_or_else(invalid)?;
        frame.scopes.push(parent);
        frame.environment = environment;
        Ok(())
    }

    /// True when the running code is lexically inside a `with` statement.
    pub(super) fn inside_with(&self) -> bool {
        let Some(frame) = self.frames.last() else {
            return false;
        };
        let mut environment = frame.environment;
        while let Some(HeapEntry::Environment {
            bindings, parent, ..
        }) = self.heap.get(&environment)
        {
            if bindings.contains_key(WITH_OBJECT) {
                return true;
            }
            let Some(parent) = *parent else { break };
            environment = parent;
        }
        false
    }

    /// The binding object of the `with` environment that follows `depth`
    /// nearer ones, unless a declarative binding for `name` comes first.
    pub(super) fn with_object(&mut self, depth: &JsValue, name: &str) -> Result<JsValue, Fault> {
        let JsValue::Number(depth) = depth else {
            return Err(invalid().into());
        };
        let mut remaining = *depth as u64;
        let mut environment = self.frames.last().ok_or_else(invalid)?.environment;
        loop {
            self.name_reference_environment_charge(environment, name)?;
            let Some(HeapEntry::Environment {
                bindings, parent, ..
            }) = self.heap.get(&environment)
            else {
                return Err(invalid().into());
            };
            if let Some(binding) = bindings.get(WITH_OBJECT) {
                if remaining == 0 {
                    return Ok(binding.value.clone().unwrap_or(JsValue::Undefined));
                }
                remaining -= 1;
            } else if bindings.contains_key(name) {
                return Ok(JsValue::Undefined);
            }
            let Some(parent) = *parent else {
                return Ok(JsValue::Undefined);
            };
            environment = parent;
        }
    }

    pub(super) fn with_reference(
        &mut self,
        dst: u16,
        base: JsValue,
        name: String,
    ) -> Result<(), Fault> {
        let object = match base {
            JsValue::Undefined => return self.resolve_name_reference(dst, name),
            JsValue::Object(id) => id,
            _ => {
                return Err(JsException::unsupported(
                    "a with statement over a native object cannot be an assignment target",
                )
                .into());
            }
        };
        let frame = self.frames.last().ok_or_else(invalid)?;
        let strict =
            self.programs[frame.program as usize].functions[frame.function as usize].strict;
        self.charge_bytes(name.len())?;
        let reference = self.object(
            ObjectKind::NameReference(Box::new(NameReference {
                base: ReferenceBase::With(object),
                name,
                strict,
            })),
            None,
        )?;
        self.put(dst, reference)?;
        Ok(())
    }

    pub(super) fn resolve_name_reference(&mut self, dst: u16, name: String) -> Result<(), Fault> {
        let frame = self.frames.last().ok_or_else(invalid)?;
        let environment = frame.environment;
        let strict =
            self.programs[frame.program as usize].functions[frame.function as usize].strict;
        let reference = self.capture_name_reference(environment, name, strict)?;
        self.put(dst, reference)?;
        Ok(())
    }

    pub(super) fn store_name_reference(
        &mut self,
        reference: JsValue,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let JsValue::Object(id) = reference else {
            return Err(invalid().into());
        };
        let ObjectKind::NameReference(record) = &self.get_object(id)?.kind else {
            return Err(invalid().into());
        };
        let (base, strict, bytes) = (record.base, record.strict, record.name.len());
        self.charge(1 + bytes as u64)?;
        self.charge_bytes(bytes)?;
        let ObjectKind::NameReference(record) = &self.get_object(id)?.kind else {
            unreachable!()
        };
        let name = record.name.clone();
        match base {
            ReferenceBase::Environment(environment) => {
                self.name_reference_environment_charge(environment, &name)?;
                let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&environment)
                else {
                    return Err(invalid().into());
                };
                if let Some(binding) = bindings.get(&name) {
                    if binding.value.is_none() {
                        return Err(JsException::new(
                            "ReferenceError",
                            format!("{name} is not initialized"),
                        )
                        .into());
                    }
                    if !binding.mutable {
                        // Const/class bindings are strict immutable cells. A
                        // named function's private self-name is non-strict
                        // immutable and ignores writes from sloppy code.
                        if strict || binding.lexical {
                            return Err(JsException::type_error(format!(
                                "assignment to constant {name}"
                            ))
                            .into());
                        }
                        return Ok(());
                    }
                    self.charge_bytes(value_bytes(&value))?;
                    let Some(HeapEntry::Environment { bindings, .. }) =
                        self.heap.get_mut(&environment)
                    else {
                        unreachable!()
                    };
                    bindings.get_mut(&name).expect("captured binding").value = Some(value);
                } else {
                    // DeclarativeEnvironmentRecord.SetMutableBinding recreates
                    // a deleted binding only for a non-strict Reference.
                    if strict {
                        return Err(JsException::new(
                            "ReferenceError",
                            format!("{name} is not defined"),
                        )
                        .into());
                    }
                    self.charge_bytes(
                        name.len()
                            .saturating_add(value_bytes(&value))
                            .saturating_add(96),
                    )?;
                    let Some(HeapEntry::Environment { bindings, .. }) =
                        self.heap.get_mut(&environment)
                    else {
                        unreachable!()
                    };
                    bindings.insert(name, Binding::variable(value, true));
                }
                Ok(())
            }
            ReferenceBase::Global(global) | ReferenceBase::With(global) => {
                let key = self.name_reference_key(&name)?;
                if strict && !self.name_reference_global_has(global, &key)? {
                    return Err(JsException::new(
                        "ReferenceError",
                        format!("{name} is not defined"),
                    )
                    .into());
                }
                self.store_global_reference(global, key, value, strict, host)
            }
            ReferenceBase::Unresolvable => {
                if strict {
                    return Err(JsException::new(
                        "ReferenceError",
                        format!("{name} is not defined"),
                    )
                    .into());
                }
                let key = self.name_reference_key(&name)?;
                self.store_global_reference(self.global_object, key, value, false, host)
            }
        }
    }

    fn store_global_reference(
        &mut self,
        global: u64,
        key: Key,
        value: JsValue,
        strict: bool,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let target = JsValue::Object(global);
        if strict {
            self.strict_receiver_set(target.clone(), target, key, value, host)
        } else {
            // The shared Set continuation calls an inherited setter with the
            // captured global receiver. False is ignored only for sloppy PutValue.
            self.receiver_set_property(target.clone(), target, key, value, None, host)?;
            Ok(())
        }
    }
}

#[cfg(test)]
#[path = "name_reference_tests.rs"]
mod tests;
