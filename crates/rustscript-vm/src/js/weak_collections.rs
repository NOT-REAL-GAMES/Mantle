//! ES2025 weak keyed collections. Keys are opaque identities; conditional
//! value reachability belongs to the ephemeron collector, never normal tracing.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
#[path = "weak_collection_code.rs"]
mod code;
#[path = "weak_collection_storage.rs"]
mod storage;
pub(super) use storage::{GC_COLLECTION_RESERVE, GC_SLOT_RESERVE, WeakCollection, WeakKey};
#[cfg(test)]
#[path = "weak_collections_tests.rs"]
mod tests;

fn invalid() -> JsError {
    JsError::Verification("invalid weak collection continuation".into())
}
fn storage() -> JsError {
    JsError::Resource("weak collection storage exhausted".into())
}
fn native_id(value: JsValue) -> u64 {
    if let JsValue::Object(id) = value {
        id
    } else {
        unreachable!("fresh weak collection intrinsic")
    }
}
impl JsRuntime {
    pub(super) fn initialize_weak_collections(&mut self) -> Result<(), JsError> {
        self.charge_bytes(std::mem::size_of::<[u64; 5]>())?;
        for (base, name) in [(0, "WeakMap"), (2, "WeakSet")] {
            let prototype =
                native_id(self.object(ObjectKind::Ordinary, Some(self.object_prototype))?);
            let constructor = native_id(self.builtin(name)?);
            self.weak_collection_intrinsics[base] = constructor;
            self.weak_collection_intrinsics[base + 1] = prototype;
            self.intrinsic_property(
                constructor,
                "prototype",
                JsValue::Object(prototype),
                false,
                false,
            )?;
            self.intrinsic_property(
                prototype,
                "constructor",
                JsValue::Object(constructor),
                true,
                true,
            )?;
            self.intrinsic_property(
                self.global_object,
                name,
                JsValue::Object(constructor),
                true,
                true,
            )?;
            let methods: &[&str] = if base == 0 {
                &["delete", "get", "has", "set"]
            } else {
                &["add", "delete", "has"]
            };
            for method in methods {
                self.method(prototype, method, &format!("{name}.prototype.{method}"))?;
            }
            let key = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
            self.own_set(prototype, key.clone(), JsValue::string(name))?;
            let property = self
                .get_object_mut(prototype)?
                .properties
                .iter_mut()
                .find(|p| p.key == key)
                .expect("installed weak collection tag");
            property.writable = false;
            property.enumerable = false;
            property.configurable = true;
        }
        self.weak_collection_intrinsics[4] = native_id(self.builtin("[[weakCollection]]")?);
        Ok(())
    }
    pub(super) fn is_weak_collection_builtin(name: &str) -> bool {
        matches!(
            name,
            "[[weakCollection]]"
                | "WeakMap.prototype.delete"
                | "WeakMap.prototype.get"
                | "WeakMap.prototype.has"
                | "WeakMap.prototype.set"
                | "WeakSet.prototype.add"
                | "WeakSet.prototype.delete"
                | "WeakSet.prototype.has"
        )
    }
    fn weak_admit(&mut self, bytes: usize) -> Result<(), JsError> {
        let owned = self.stats.owned_heap_bytes;
        let debt = self.bytes_since_collection;
        if let Err(error) = self.charge_bytes(bytes) {
            self.stats.owned_heap_bytes = owned;
            self.bytes_since_collection = debt;
            return Err(error);
        }
        Ok(())
    }
    fn weak_key(&self, value: &JsValue) -> Result<Option<WeakKey>, Fault> {
        match value {
            JsValue::Object(id) => {
                self.get_object(*id)?;
                Ok(Some(WeakKey::Object(*id)))
            }
            JsValue::Symbol(symbol) if !symbol.is_registered() => {
                Ok(Some(WeakKey::Symbol(symbol.identity())))
            }
            JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                Err(JsException::unsupported("native host weak-key lifetime is unavailable").into())
            }
            _ => Ok(None),
        }
    }
    fn weak_brand(&self, value: &JsValue, map: bool) -> Result<u64, Fault> {
        let JsValue::Object(id) = value else {
            return Err(JsException::type_error("incompatible weak collection receiver").into());
        };
        if self.weak_collection(*id)?.map != map {
            return Err(JsException::type_error("incompatible weak collection receiver").into());
        }
        Ok(*id)
    }
    pub(super) fn new_weak_collection(
        &mut self,
        map: bool,
        prototype: u64,
    ) -> Result<JsValue, JsError> {
        let bytes = std::mem::size_of::<WeakCollection>() + GC_COLLECTION_RESERVE;
        let owned = self.stats.owned_heap_bytes;
        let debt = self.bytes_since_collection;
        self.weak_admit(bytes)?;
        let state = Box::new(WeakCollection::new(map));
        // Move the unpublished Box's receipt into the object's complete fee.
        // There is no guest callback or collection between admission and handoff.
        self.stats.owned_heap_bytes = owned;
        self.bytes_since_collection = debt;
        match self.object(ObjectKind::WeakCollection(state), Some(prototype)) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.stats.owned_heap_bytes = owned;
                self.bytes_since_collection = debt;
                Err(error)
            }
        }
    }
    pub(super) fn construct_weak_collection(
        &mut self,
        map: bool,
        args: Vec<JsValue>,
        new_target: Option<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(target) = new_target else {
            return Err(JsException::type_error("weak collection constructor requires new").into());
        };
        let iterable = args.into_iter().next().unwrap_or(JsValue::Undefined);
        let helper = self.weak_collection_helper(map)?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                target,
                iterable,
                JsValue::Object(self.weak_collection_intrinsics[4]),
            ],
            destination,
            false,
            host,
        )
    }
    pub(super) fn call_weak_collection_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        _destination: Option<u16>,
        _host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[weakCollection]]" {
            return self.weak_collection_operation(args);
        }
        let map = name.starts_with("WeakMap.");
        let id = self.weak_brand(&this, map)?;
        let mut args = args.into_iter();
        let key = args.next().unwrap_or(JsValue::Undefined);
        let key = self.weak_key(&key)?;
        let operation = name.rsplit('.').next().ok_or_else(invalid)?;
        let value = match operation {
            "get" => match key {
                Some(key) => self.weak_get(id, key)?,
                None => JsValue::Undefined,
            },
            "has" => JsValue::Boolean(match key {
                Some(key) => self.weak_search(id, key)?.0.is_some(),
                None => false,
            }),
            "delete" => JsValue::Boolean(match key {
                Some(key) => self.weak_delete(id, key)?,
                None => false,
            }),
            "set" | "add" => {
                let key =
                    key.ok_or_else(|| JsException::type_error("key cannot be held weakly"))?;
                let value = if map {
                    args.next().unwrap_or(JsValue::Undefined)
                } else {
                    JsValue::Undefined
                };
                self.weak_insert(id, key, value)?;
                this
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }
    fn weak_collection_operation(&mut self, args: Vec<JsValue>) -> Result<InvocationResult, Fault> {
        let mut args = args.into_iter();
        let Some(JsValue::String(operation)) = args.next() else {
            return Err(invalid().into());
        };
        let a = args.next().unwrap_or(JsValue::Undefined);
        let b = args.next().unwrap_or(JsValue::Undefined);
        let is = |name: &str| operation.iter().copied().eq(name.encode_utf16());
        let value = if is("prototype") {
            match a {
                JsValue::Object(id) => {
                    self.get_object(id)?;
                    JsValue::Object(id)
                }
                JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                    return Err(JsException::unsupported(
                        "native weak collection prototype is unavailable",
                    )
                    .into());
                }
                _ => {
                    let target = args.next().unwrap_or(JsValue::Undefined);
                    JsValue::Object(self.fallback_prototype(
                        &target,
                        self.weak_collection_intrinsics[if b.is_truthy() { 1 } else { 3 }],
                    )?)
                }
            }
        } else if is("new") {
            let JsValue::Object(prototype) = b else {
                return Err(invalid().into());
            };
            self.new_weak_collection(a.is_truthy(), prototype)?
        } else if is("callable") {
            if !self.is_callable(&a) {
                return Err(
                    JsException::type_error("weak collection adder is not callable").into(),
                );
            }
            a
        } else if is("object") {
            if !is_object(&a) {
                return Err(
                    JsException::type_error("weak collection entry must be an object").into(),
                );
            }
            a
        } else {
            return Err(invalid().into());
        };
        Ok(InvocationResult::Value(value))
    }
}
