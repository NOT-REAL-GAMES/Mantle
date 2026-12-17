//! Strong keyed collections (ECMA-262 edition 16 §24.1–24.2). Observable
//! protocol operations execute in ordinary VM frames; storage never calls JS.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
#[path = "collection_code.rs"]
mod code;
#[path = "collection_storage.rs"]
mod storage;
pub(super) use storage::Collection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Keys,
    Values,
    Entries,
    Private,
}
#[derive(Clone, Debug)]
pub(super) struct CollectionIterator {
    collection: Option<u64>,
    after: u64,
    current: Option<usize>,
    map: bool,
    kind: Kind,
}
impl CollectionIterator {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        if let Some(id) = self.collection {
            pending.push(id);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
    }
}
fn object_id(value: &JsValue) -> Result<u64, Fault> {
    match value {
        JsValue::Object(id) => Ok(*id),
        _ => Err(JsException::type_error("incompatible collection receiver").into()),
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid collection continuation".into())
}
fn native_id(value: JsValue) -> u64 {
    if let JsValue::Object(id) = value {
        id
    } else {
        unreachable!("fresh collection intrinsic")
    }
}
impl JsRuntime {
    pub(super) fn initialize_collections(&mut self) -> Result<(), JsError> {
        self.charge_bytes(std::mem::size_of::<[u64; 7]>())?;
        for (base, name) in [(0, "Map"), (3, "Set")] {
            let prototype =
                native_id(self.object(ObjectKind::Ordinary, Some(self.object_prototype))?);
            let constructor = native_id(self.builtin(name)?);
            let iterator =
                native_id(self.object(ObjectKind::Ordinary, Some(self.iterator_prototype))?);
            self.collection_intrinsics[base] = constructor;
            self.collection_intrinsics[base + 1] = prototype;
            self.collection_intrinsics[base + 2] = iterator;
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
                &[
                    "clear", "delete", "entries", "forEach", "get", "has", "keys", "set", "values",
                ]
            } else {
                &[
                    "add",
                    "clear",
                    "delete",
                    "entries",
                    "forEach",
                    "has",
                    "values",
                    "union",
                    "intersection",
                    "difference",
                    "symmetricDifference",
                    "isSubsetOf",
                    "isSupersetOf",
                    "isDisjointFrom",
                ]
            };
            let mut iterator_method = JsValue::Undefined;
            for method in methods {
                let function = self.builtin(&format!("{name}.prototype.{method}"))?;
                self.intrinsic_property(prototype, method, function.clone(), true, true)?;
                if (base == 0 && *method == "entries") || (base == 3 && *method == "values") {
                    iterator_method = function;
                }
            }
            if base == 3 {
                self.intrinsic_property(prototype, "keys", iterator_method.clone(), true, true)?;
            }
            self.collection_symbol_property(
                prototype,
                JsWellKnownSymbol::Iterator,
                iterator_method,
                true,
            )?;
            self.collection_symbol_property(
                prototype,
                JsWellKnownSymbol::ToStringTag,
                JsValue::string(name),
                false,
            )?;
            self.collection_symbol_property(
                iterator,
                JsWellKnownSymbol::ToStringTag,
                JsValue::string(format!("{name} Iterator")),
                false,
            )?;
            self.method(iterator, "next", &format!("{name}Iterator.prototype.next"))?;
            for (target, key, builtin) in [
                (
                    constructor,
                    Key::Symbol(JsWellKnownSymbol::Species.symbol()),
                    format!("get {name}[Symbol.species]"),
                ),
                (
                    prototype,
                    pkey("size"),
                    format!("get {name}.prototype.size"),
                ),
            ] {
                let getter = self.builtin(&builtin)?;
                self.define_accessor(target, key.clone(), Some(getter), None)?;
                let property = self
                    .get_object_mut(target)?
                    .properties
                    .iter_mut()
                    .find(|p| p.key == key)
                    .expect("collection accessor");
                property.enumerable = false;
                property.configurable = true;
            }
            if base == 0 {
                self.method(constructor, "groupBy", "Map.groupBy")?;
            }
        }
        self.collection_intrinsics[6] = native_id(self.builtin("[[collection]]")?);
        Ok(())
    }
    fn collection_symbol_property(
        &mut self,
        id: u64,
        symbol: JsWellKnownSymbol,
        value: JsValue,
        writable: bool,
    ) -> Result<(), JsError> {
        let key = Key::Symbol(symbol.symbol());
        self.own_set(id, key.clone(), value)?;
        let p = self
            .get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|p| p.key == key)
            .unwrap();
        p.writable = writable;
        p.enumerable = false;
        p.configurable = true;
        Ok(())
    }
    fn collection_brand(&self, value: &JsValue, map: bool) -> Result<u64, Fault> {
        let id = object_id(value)?;
        if self.collection(id)?.map != map {
            return Err(JsException::type_error("incompatible collection receiver").into());
        }
        Ok(id)
    }
    fn new_collection(&mut self, map: bool, prototype: Option<u64>) -> Result<JsValue, JsError> {
        let bytes = std::mem::size_of::<Collection>();
        self.collection_admit_bytes(bytes)?;
        let data = Box::new(Collection::new(map));
        // Transfer the fixed-box admission to object's complete entry fee;
        // there is no safepoint or guest call between these operations.
        self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(bytes);
        self.bytes_since_collection = self.bytes_since_collection.saturating_sub(bytes);
        self.object(ObjectKind::Collection(data), prototype)
    }
    fn collection_cursor(&mut self, id: u64, kind: Kind) -> Result<JsValue, Fault> {
        let map = self.collection(id)?.map;
        let proto = if kind == Kind::Private {
            None
        } else {
            Some(self.collection_intrinsics[if map { 2 } else { 5 }])
        };
        let bytes = std::mem::size_of::<CollectionIterator>();
        self.collection_admit_bytes(bytes)?;
        let data = Box::new(CollectionIterator {
            collection: Some(id),
            after: 0,
            current: None,
            map,
            kind,
        });
        self.stats.owned_heap_bytes = self.stats.owned_heap_bytes.saturating_sub(bytes);
        self.bytes_since_collection = self.bytes_since_collection.saturating_sub(bytes);
        Ok(self.object(ObjectKind::CollectionIterator(data), proto)?)
    }
    fn cursor(&self, id: u64) -> Result<&CollectionIterator, Fault> {
        match &self.get_object(id)?.kind {
            ObjectKind::CollectionIterator(c) => Ok(c),
            _ => Err(JsException::type_error("incompatible collection iterator receiver").into()),
        }
    }
    fn cursor_mut(&mut self, id: u64) -> Result<&mut CollectionIterator, JsError> {
        match &mut self.get_object_mut(id)?.kind {
            ObjectKind::CollectionIterator(c) => Ok(c),
            _ => Err(invalid()),
        }
    }
    fn collection_step(&mut self, cursor: u64) -> Result<bool, Fault> {
        let (id, after) = {
            let c = self.cursor(cursor)?;
            (c.collection, c.after)
        };
        let Some(id) = id else {
            return Ok(false);
        };
        let next = self.collection_after(id, after)?;
        let c = self.cursor_mut(cursor)?;
        if let Some((index, sequence)) = next {
            c.after = sequence;
            c.current = Some(index);
            Ok(true)
        } else {
            c.collection = None;
            c.current = None;
            Ok(false)
        }
    }
    fn cursor_value(&mut self, cursor: u64, key: bool) -> Result<JsValue, Fault> {
        let c = self.cursor(cursor)?;
        let (Some(id), Some(index)) = (c.collection, c.current) else {
            return Err(invalid().into());
        };
        self.collection_value(id, index, key)
    }
    fn collection_next(&mut self, this: JsValue, map: bool) -> ResultValue {
        let cursor = object_id(&this)?;
        let c = self.cursor(cursor)?;
        if c.map != map || c.kind == Kind::Private {
            return Err(
                JsException::type_error("incompatible collection iterator receiver").into(),
            );
        }
        let kind = c.kind;
        if !self.collection_step(cursor)? {
            return self.iterator_result(JsValue::Undefined, true);
        }
        let value = match kind {
            Kind::Keys => self.cursor_value(cursor, true)?,
            Kind::Values => self.cursor_value(cursor, !map)?,
            Kind::Entries => {
                let key = self.cursor_value(cursor, true)?;
                let value = if map {
                    self.cursor_value(cursor, false)?
                } else {
                    self.collection_clone(&key)?
                };
                self.array(vec![Some(key), Some(value)])?
            }
            Kind::Private => unreachable!(),
        };
        self.iterator_result(value, false)
    }
    fn collection_admit_bytes(&mut self, bytes: usize) -> Result<(), JsError> {
        let owned = self.stats.owned_heap_bytes;
        let debt = self.bytes_since_collection;
        if let Err(error) = self.charge_bytes(bytes) {
            self.stats.owned_heap_bytes = owned;
            self.bytes_since_collection = debt;
            return Err(error);
        }
        Ok(())
    }
    fn collection_clone(&mut self, value: &JsValue) -> Result<JsValue, JsError> {
        let bytes = value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>());
        self.charge(match value {
            JsValue::HostFunction(s) => s.len() as u64 + 1,
            _ => 1,
        })?;
        self.collection_admit_bytes(bytes)?;
        Ok(value.clone())
    }
    pub(super) fn construct_collection(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        new_target: Option<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(target) = new_target else {
            return Err(JsException::type_error("collection constructor requires new").into());
        };
        let map = name == "Map";
        let first = args.into_iter().next().unwrap_or(JsValue::Undefined);
        let helper = self.collection_helper(if map { "constructMap" } else { "constructSet" })?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                target,
                first,
                JsValue::Object(self.collection_intrinsics[6]),
                JsValue::Boolean(map),
                JsValue::Undefined,
            ],
            destination,
            false,
            host,
        )
    }
    pub(super) fn call_collection_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[collection]]" {
            return self.collection_operation(args, destination, host);
        }
        if matches!(name, "get Map[Symbol.species]" | "get Set[Symbol.species]") {
            return Ok(InvocationResult::Value(this));
        }
        if name == "MapIterator.prototype.next" || name == "SetIterator.prototype.next" {
            return Ok(InvocationResult::Value(
                self.collection_next(this, name.starts_with("Map"))?,
            ));
        }
        let mut args = args.into_iter();
        let first = args.next().unwrap_or(JsValue::Undefined);
        let second = args.next().unwrap_or(JsValue::Undefined);
        if name == "Object.groupBy" {
            let helper = self.collection_helper("groupByObject")?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    this,
                    first,
                    JsValue::Object(self.collection_intrinsics[6]),
                    second,
                    JsValue::Boolean(false),
                ],
                destination,
                false,
                host,
            );
        }
        let map = name.starts_with("Map.") || name.starts_with("get Map.");
        if name != "Map.groupBy" {
            self.collection_brand(&this, map)?;
        }
        let operation = name.rsplit('.').next().ok_or_else(invalid)?;
        let id = if name == "Map.groupBy" {
            0
        } else {
            object_id(&this)?
        };
        let value = match operation {
            "size" => JsValue::Number(self.collection(id)?.length as f64),
            "get" => self.collection_get(id, &first)?,
            "has" => JsValue::Boolean(self.collection_has(id, &first)?),
            "delete" => JsValue::Boolean(self.collection_delete(id, &first)?),
            "set" => {
                self.collection_insert(id, first, second)?;
                return Ok(InvocationResult::Value(this));
            }
            "add" => {
                self.collection_insert(id, first, JsValue::Undefined)?;
                return Ok(InvocationResult::Value(this));
            }
            "keys" => self.collection_cursor(id, Kind::Keys)?,
            "values" => self.collection_cursor(id, Kind::Values)?,
            "entries" => self.collection_cursor(id, Kind::Entries)?,
            _ => {
                let helper = self.collection_helper(operation)?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![
                        this,
                        first,
                        JsValue::Object(self.collection_intrinsics[6]),
                        second,
                        JsValue::Boolean(map),
                    ],
                    destination,
                    false,
                    host,
                );
            }
        };
        Ok(InvocationResult::Value(value))
    }
    fn collection_operation(
        &mut self,
        args: Vec<JsValue>,
        _destination: Option<u16>,
        _host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        // Move operands: private calls must not clone owning HostFunction names
        // before the corresponding storage/copy admission.
        let mut args = args.into_iter();
        let op = args.next().ok_or_else(invalid)?;
        let JsValue::String(op) = op else {
            return Err(invalid().into());
        };
        let a = args.next().unwrap_or(JsValue::Undefined);
        let b = args.next().unwrap_or(JsValue::Undefined);
        let c = args.next().unwrap_or(JsValue::Undefined);
        let is = |text: &str| op.iter().copied().eq(text.encode_utf16());
        let value = if is("prototype") {
            match a {
                JsValue::Object(id) => {
                    self.get_object(id)?;
                    JsValue::Object(id)
                }
                JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                    return Err(JsException::unsupported(
                        "native collection prototype is unsupported",
                    )
                    .into());
                }
                _ => JsValue::Object(self.fallback_prototype(
                    &c,
                    self.collection_intrinsics[if b.is_truthy() { 1 } else { 4 }],
                )?),
            }
        } else if is("new") {
            let prototype = if let JsValue::Object(id) = b {
                Some(id)
            } else {
                Some(self.collection_intrinsics[if a.is_truthy() { 1 } else { 4 }])
            };
            self.new_collection(a.is_truthy(), prototype)?
        } else if is("callable") {
            if !self.is_callable(&a) {
                return Err(JsException::type_error("collection callback is not callable").into());
            }
            a
        } else if is("object") {
            if !is_object(&a) {
                return Err(JsException::type_error("collection entry must be an object").into());
            }
            a
        } else if is("coercible") {
            if matches!(a, JsValue::Null | JsValue::Undefined) {
                return Err(JsException::type_error("groupBy items are nullish").into());
            }
            a
        } else if is("cursor") {
            self.collection_cursor(object_id(&a)?, Kind::Private)?
        } else if is("step") {
            JsValue::Boolean(self.collection_step(object_id(&a)?)?)
        } else if is("key") {
            self.cursor_value(object_id(&a)?, true)?
        } else if is("value") {
            self.cursor_value(object_id(&a)?, false)?
        } else if is("size") {
            JsValue::Number(self.collection(object_id(&a)?)?.length as f64)
        } else if is("has") {
            JsValue::Boolean(self.collection_has(object_id(&a)?, &b)?)
        } else if is("put") {
            self.collection_insert(object_id(&a)?, b, c)?;
            JsValue::Undefined
        } else if is("delete") {
            JsValue::Boolean(self.collection_delete(object_id(&a)?, &b)?)
        } else if is("clearStep") {
            let id = object_id(&a)?;
            if let Some((slot, _)) = self.collection_after(id, 0)? {
                self.collection_delete_slot(id, slot)?;
                JsValue::Boolean(true)
            } else {
                JsValue::Boolean(false)
            }
        } else if is("setSize") {
            let JsValue::Number(n) = a else {
                return Err(invalid().into());
            };
            if n.is_nan() {
                return Err(JsException::type_error("set-like size is NaN").into());
            }
            let n = number_builtins::to_integer_or_infinity(n);
            if n < 0.0 {
                return Err(JsException::new("RangeError", "set-like size is negative").into());
            }
            JsValue::Number(n)
        } else if is("groupLimit") {
            if let JsValue::Number(n) = a {
                if n >= array_like::MAX_LENGTH as f64 {
                    return Err(JsException::type_error(
                        "groupBy index exceeds maximum safe integer",
                    )
                    .into());
                }
            } else {
                return Err(invalid().into());
            }
            JsValue::Undefined
        } else if is("groupTarget") {
            self.object(ObjectKind::Ordinary, None)?
        } else if is("groupProperty") {
            let id = object_id(&a)?;
            let name = self.reflect_converted_key(b)?;
            self.charge(self.get_object(id)?.properties.len() as u64 + 1)?;
            let existing = self
                .get_object(id)?
                .properties
                .iter()
                .find(|property| property.key == name)
                .map(|property| property.value.clone());
            let array = if let Some(array) = existing {
                array
            } else {
                let array = self.array(Vec::new())?;
                self.array_from_define(a, name, array.clone())?;
                array
            };
            let length = match self.get_object(object_id(&array)?)?.kind {
                ObjectKind::Array(n) => n,
                _ => return Err(invalid().into()),
            };
            self.array_from_define(array, pkey(&length.to_string()), c)?;
            JsValue::Undefined
        } else if is("group") {
            let id = object_id(&a)?;
            let existing = self.collection_get(id, &b)?;
            let array = if matches!(existing, JsValue::Undefined) {
                let array = self.array(Vec::new())?;
                self.collection_insert(id, b, array.clone())?;
                array
            } else {
                existing
            };
            let aid = object_id(&array)?;
            let length = match self.get_object(aid)?.kind {
                ObjectKind::Array(n) => n,
                _ => return Err(invalid().into()),
            };
            self.array_from_define(array, pkey(&length.to_string()), c)?;
            JsValue::Undefined
        } else {
            return Err(invalid().into());
        };
        Ok(InvocationResult::Value(value))
    }
}

#[cfg(test)]
#[path = "collections_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "collections_bigint_tests.rs"]
mod bigint_tests;
