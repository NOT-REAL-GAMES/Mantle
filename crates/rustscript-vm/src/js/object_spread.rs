//! Edition 16 CopyDataProperties with prepared property-key exclusions. A private key
//! snapshot belongs to one trusted continuation frame, never a guest Array.
use super::*;
use JsConstant as C;
use JsInstruction as I;

#[derive(Clone, Debug)]
struct SnapshotKey {
    key: Key,
    order: usize,
}

#[derive(Clone, Debug)]
pub(super) struct SpreadState {
    source: Option<u64>,
    target: Option<u64>,
    keys: Vec<SnapshotKey>,
    cursor: usize,
    admission: usize,
    collection: u64,
    released: bool,
}
impl SpreadState {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        pending.extend(self.source);
        pending.extend(self.target);
        for entry in &self.keys {
            pending.key(&entry.key);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.admission
    }
    fn current(&self) -> Result<&Key, JsError> {
        self.cursor
            .checked_sub(1)
            .and_then(|index| self.keys.get(index))
            .map(|entry| &entry.key)
            .ok_or_else(invalid)
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid or released object spread state".into())
}
fn overflow() -> JsError {
    JsError::Resource("object spread storage exhausted".into())
}
fn clone_key(name: &Key) -> Result<Key, JsError> {
    match name {
        Key::String(text) => {
            let mut copy = Vec::new();
            copy.try_reserve_exact(text.len()).map_err(|_| overflow())?;
            copy.extend_from_slice(text);
            Ok(Key::String(copy))
        }
        Key::Symbol(symbol) => Ok(Key::Symbol(symbol.clone())),
    }
}
fn key_payload(name: &Key) -> Result<usize, JsError> {
    match name {
        Key::String(text) => text.len().checked_mul(2).ok_or_else(overflow),
        Key::Symbol(symbol) => Ok(symbol.owned_bytes()),
    }
}
fn scan_work(object: &Object, name: &Key) -> u64 {
    // Key metadata inspection plus the ensuing equality comparisons. Equal-
    // length UTF-16 strings may share their whole prefix; pointer/key counts
    // alone would hide that work. Symbol comparison uses identity only.
    object.properties.iter().fold(0u64, |units, property| {
        let comparison = match (&property.key, name) {
            (Key::String(left), Key::String(right)) if left.len() == right.len() => {
                left.len() as u64
            }
            _ => 0,
        };
        units.saturating_add(2).saturating_add(comparison)
    })
}

/// A key already normalized by ToPropertyKey, or the current captured key of a
/// private snapshot. Borrowing either form avoids an unaccounted key clone.
pub(super) enum DataKey {
    Primitive(JsValue),
    Snapshot(u64),
}
#[derive(Clone, Copy)]
pub(super) enum KeyRef<'a> {
    String(&'a [u16]),
    Symbol(&'a JsSymbol),
}
impl KeyRef<'_> {
    pub(super) fn matches(self, key: &Key) -> bool {
        match (self, key) {
            (Self::String(left), Key::String(right)) => left == right,
            (Self::Symbol(left), Key::Symbol(right)) => left == right,
            _ => false,
        }
    }
    pub(super) fn index(self) -> Option<u32> {
        match self {
            Self::String(text) => array_index(text),
            _ => None,
        }
    }
    pub(super) fn scan_work(self, object: &Object) -> u64 {
        object.properties.iter().fold(1u64, |work, property| {
            let comparison = match (self, &property.key) {
                (Self::String(left), Key::String(right)) if left.len() == right.len() => {
                    left.len() as u64
                }
                _ => 0,
            };
            work.saturating_add(2).saturating_add(comparison)
        })
    }
    fn payload(self) -> Result<usize, JsError> {
        match self {
            Self::String(text) => text.len().checked_mul(2).ok_or_else(overflow),
            Self::Symbol(symbol) => Ok(symbol.owned_bytes()),
        }
    }
    fn copy_work(self) -> u64 {
        match self {
            Self::String(text) => text.len() as u64 + 1,
            _ => 1,
        }
    }
    fn copy(self) -> Result<Key, JsError> {
        match self {
            Self::String(text) => {
                let mut copy = Vec::new();
                copy.try_reserve_exact(text.len()).map_err(|_| overflow())?;
                copy.extend_from_slice(text);
                Ok(Key::String(copy))
            }
            Self::Symbol(symbol) => Ok(Key::Symbol(symbol.clone())),
        }
    }
}

impl JsRuntime {
    fn spread_state(&self, id: u64) -> Result<&SpreadState, JsError> {
        match &self.get_object(id).map_err(|_| invalid())?.kind {
            ObjectKind::ObjectSpread(state) if !state.released => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn spread_state_mut(&mut self, id: u64) -> Result<&mut SpreadState, JsError> {
        match &mut self.get_object_mut(id).map_err(|_| invalid())?.kind {
            ObjectKind::ObjectSpread(state) if !state.released => Ok(state),
            _ => Err(invalid()),
        }
    }
    fn spread_admit(&mut self, state: u64, bytes: usize) -> Result<(), JsError> {
        self.stats
            .owned_heap_bytes
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        self.bytes_since_collection
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        let state = self.spread_state_mut(state)?;
        // Record even a failed admission: charge_bytes adds it before returning
        // the fatal error, and the owning native scope must release it once.
        state.admission = state.admission.checked_add(bytes).ok_or_else(overflow)?;
        self.charge_bytes(bytes)
    }
    pub(super) fn release_object_spread(&mut self, id: u64) {
        let Some(HeapEntry::Object(Object {
            kind: ObjectKind::ObjectSpread(state),
            ..
        })) = self.heap.get_mut(&id)
        else {
            self.deferred_fault = Some(JsError::Internal("missing owned spread state".into()));
            return;
        };
        if state.released {
            return;
        }
        let bytes = state.admission;
        let same_collection = state.collection == self.stats.collections;
        state.keys = Vec::new();
        state.source = None;
        state.target = None;
        state.cursor = 0;
        state.admission = 0;
        state.released = true;
        let Some(owned) = self.stats.owned_heap_bytes.checked_sub(bytes) else {
            self.deferred_fault = Some(JsError::Internal(
                "spread ownership accounting underflow".into(),
            ));
            return;
        };
        self.stats.owned_heap_bytes = owned;
        // After collection the gross-allocation debt was reset, but the live
        // snapshot was recounted. Its retained bytes are still released above.
        if same_collection {
            if let Some(debt) = self.bytes_since_collection.checked_sub(bytes) {
                self.bytes_since_collection = debt;
            } else {
                self.deferred_fault = Some(JsError::Internal(
                    "spread collection accounting underflow".into(),
                ));
            }
        }
    }
    fn spread_snapshot(&mut self, state: u64) -> Result<(), JsError> {
        let source = self.spread_state(state)?.source.ok_or_else(invalid)?;
        let object = self.get_object(source)?;
        let virtual_length = match &object.kind {
            ObjectKind::Boxed(JsValue::String(text)) => text.len(),
            ObjectKind::TypedArray(view) => self.typed_length(*view)?.unwrap_or(0) as usize,
            _ => 0,
        };
        let properties = object.properties.len();
        let count = virtual_length
            .checked_add(properties)
            .ok_or_else(overflow)?;
        // Scanning and sorting are charged before constructing any key list.
        self.charge(
            (count as u64).saturating_mul(3 + u64::from(count.checked_ilog2().unwrap_or(0))),
        )?;
        let capacity_bytes = count
            .checked_mul(std::mem::size_of::<SnapshotKey>())
            .ok_or_else(overflow)?;
        self.spread_admit(state, capacity_bytes)?;
        let mut keys = Vec::new();
        keys.try_reserve_exact(count).map_err(|_| overflow())?;
        let extra = (keys.capacity() - count)
            .checked_mul(std::mem::size_of::<SnapshotKey>())
            .ok_or_else(overflow)?;
        self.spread_admit(state, extra)?;
        self.spread_state_mut(state)?.keys = keys;
        for index in 0..virtual_length {
            // Decimal UTF-16 keys without an intermediate heap String.
            let mut digits = [0u16; 20];
            let mut at = digits.len();
            let mut remaining = index;
            loop {
                at -= 1;
                digits[at] = u16::from(b'0') + (remaining % 10) as u16;
                remaining /= 10;
                if remaining == 0 {
                    break;
                }
            }
            self.spread_admit(state, (digits.len() - at) * 2)?;
            let mut key = Vec::new();
            key.try_reserve_exact(digits.len() - at)
                .map_err(|_| overflow())?;
            key.extend_from_slice(&digits[at..]);
            self.spread_admit(state, (key.capacity() - key.len()) * 2)?;
            self.spread_state_mut(state)?.keys.push(SnapshotKey {
                key: Key::String(key),
                order: index,
            });
        }
        for index in 0..properties {
            let name = &self.get_object(source)?.properties[index].key;
            if property_index(name).is_some_and(|index| (index as usize) < virtual_length) {
                continue;
            }
            let bytes = key_payload(name)?;
            self.charge(name.as_string().map_or(1, |text| text.len() as u64 + 1))?;
            self.spread_admit(state, bytes)?;
            let name = clone_key(&self.get_object(source)?.properties[index].key)?;
            self.spread_admit(
                state,
                name.owned_bytes().checked_sub(bytes).ok_or_else(overflow)?,
            )?;
            let state = self.spread_state_mut(state)?;
            let order = state.keys.len();
            state.keys.push(SnapshotKey { key: name, order });
        }
        // No stable-sort allocation: the ordinal explicitly preserves creation
        // order among non-index strings and among symbols.
        self.spread_state_mut(state)?
            .keys
            .sort_unstable_by_key(|entry| {
                property_index(&entry.key).map_or(
                    (
                        if entry.key.as_string().is_some() {
                            1
                        } else {
                            2
                        },
                        0,
                        entry.order,
                    ),
                    |index| (0, index, entry.order),
                )
            });
        Ok(())
    }
    pub(super) fn descriptor_snapshot(&mut self, source: u64, target: u64) -> Result<u64, JsError> {
        if matches!(
            self.get_object(source)?.kind,
            ObjectKind::ArgumentList(_)
                | ObjectKind::IteratorRecord(_)
                | ObjectKind::ObjectSpread(_)
                | ObjectKind::Json(_)
                | ObjectKind::LegacyString(_)
                | ObjectKind::HtmlString(_)
                | ObjectKind::DynamicFunction(_)
        ) {
            return Err(JsError::Verification(
                "private state is not a descriptor source".into(),
            ));
        }
        let JsValue::Object(state) = self.object(
            ObjectKind::ObjectSpread(Box::new(SpreadState {
                source: Some(source),
                target: Some(target),
                keys: Vec::new(),
                cursor: 0,
                admission: 0,
                collection: self.stats.collections,
                released: false,
            })),
            None,
        )?
        else {
            return Err(JsError::Verification(
                "descriptor snapshot allocation returned a non-object".into(),
            ));
        };
        if let Err(error) = self.spread_snapshot(state) {
            self.release_object_spread(state);
            return Err(error);
        }
        Ok(state)
    }
    pub(super) fn snapshot_descriptor(&mut self, state: u64) -> ResultValue {
        let source = self.spread_state(state)?.source.ok_or_else(invalid)?;
        self.own_descriptor_object(source, DataKey::Snapshot(state))
    }
    pub(super) fn copy_data_properties(
        &mut self,
        target: JsValue,
        source: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        self.copy_data_properties_except(target, source, &[], host)
    }
    pub(super) fn copy_data_properties_except(
        &mut self,
        target: JsValue,
        source: JsValue,
        excluded: &[u16],
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let JsValue::Object(target) = target else {
            return Err(
                JsError::Verification("spread target must be an ordinary object".into()).into(),
            );
        };
        if !matches!(self.get_object(target)?.kind, ObjectKind::Ordinary) {
            return Err(
                JsError::Verification("spread target must be an ordinary object".into()).into(),
            );
        }
        if matches!(source, JsValue::Null | JsValue::Undefined) {
            return Ok(());
        }
        if matches!(source, JsValue::HostObject(_) | JsValue::HostFunction(_)) {
            return Err(JsError::Unsupported(
                "object spread native own-property descriptors are not implemented".into(),
            )
            .into());
        }
        let JsValue::Object(source) = self.box_value(source)? else {
            return Err(invalid().into());
        };
        if self.is_proxy(&JsValue::Object(source)) {
            let mut keys = Vec::with_capacity(excluded.len());
            for register in excluded {
                keys.push(self.coerce_property_key(&self.reg(*register))?.to_value());
            }
            return self.proxy_copy_data(
                JsValue::Object(target),
                JsValue::Object(source),
                keys,
                host,
            );
        }
        if matches!(
            self.get_object(source)?.kind,
            ObjectKind::ArgumentList(_)
                | ObjectKind::IteratorRecord(_)
                | ObjectKind::ObjectSpread(_)
                | ObjectKind::Json(_)
                | ObjectKind::LegacyString(_)
                | ObjectKind::HtmlString(_)
                | ObjectKind::DynamicFunction(_)
        ) {
            return Err(
                JsError::Verification("private state is not a spread source".into()).into(),
            );
        }
        let helper = self.object_spread_helper()?;
        let next = self.spread_intrinsic(0)?;
        let enumerable = self.spread_intrinsic(1)?;
        let define = self.spread_intrinsic(2)?;
        let JsValue::Object(state) = self.object(
            ObjectKind::ObjectSpread(Box::new(SpreadState {
                source: Some(source),
                target: Some(target),
                keys: Vec::new(),
                cursor: 0,
                admission: 0,
                collection: self.stats.collections,
                released: false,
            })),
            None,
        )?
        else {
            unreachable!()
        };
        let result = (|| {
            self.spread_snapshot(state)?;
            self.spread_exclude_keys(state, excluded)?;
            self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    JsValue::Object(state),
                    JsValue::Object(source),
                    next,
                    enumerable,
                    define,
                ],
                None,
                false,
                host,
            )
        })();
        match result {
            Ok(InvocationResult::Frame) => {
                self.frames
                    .last_mut()
                    .expect("spread helper frame")
                    .spread_state = Some(state);
                Ok(())
            }
            Ok(InvocationResult::Value(_)) => {
                self.release_object_spread(state);
                Err(JsError::Internal("spread helper did not create a frame".into()).into())
            }
            Err(error) => {
                self.release_object_spread(state);
                Err(error)
            }
        }
    }
    fn spread_exclude_keys(&mut self, state: u64, excluded: &[u16]) -> Result<(), JsError> {
        if excluded.is_empty() {
            return Ok(());
        }
        // The compiler has already applied ToPropertyKey in source order.
        // Read only variants/lengths here, after admitting that metadata walk.
        self.charge(1 + excluded.len() as u64)?;
        let registers = &self.frames.last().ok_or_else(invalid)?.registers;
        let work_per_key = excluded.iter().try_fold(1u64, |work, index| {
            let units = match registers.get(usize::from(*index)).ok_or_else(invalid)? {
                JsValue::String(text) => {
                    1u64.checked_add(text.len() as u64).ok_or_else(overflow)?
                }
                JsValue::Symbol(_) => 1,
                _ => {
                    return Err(JsError::Verification(
                        "object rest exclusion is not a property key".into(),
                    ));
                }
            };
            work.checked_add(units).ok_or_else(overflow)
        })?;
        // Every possible comparison is paid before any key is removed. There
        // are no callbacks or collections between admission and this walk.
        let work = (self.spread_state(state)?.keys.len() as u64)
            .checked_mul(work_per_key)
            .ok_or_else(overflow)?;
        self.charge(work)?;
        let registers = &self.frames.last().ok_or_else(invalid)?.registers;
        let Some(HeapEntry::Object(Object {
            kind: ObjectKind::ObjectSpread(snapshot),
            ..
        })) = self.heap.get_mut(&state)
        else {
            return Err(invalid());
        };
        snapshot.keys.retain(|entry| {
            !excluded.iter().any(
                |index| match (&entry.key, &registers[usize::from(*index)]) {
                    (Key::String(left), JsValue::String(right)) => {
                        left.as_slice() == right.as_ref()
                    }
                    (Key::Symbol(left), JsValue::Symbol(right)) => left == right,
                    _ => false,
                },
            )
        });
        // Keep the original snapshot admission until its owning continuation
        // releases it. retain() allocates nothing; exclusions need no storage
        // across user getters, yields, cancellation or collection.
        Ok(())
    }
    pub(super) fn spread_intrinsic(&mut self, index: usize) -> Result<JsValue, JsError> {
        const NAMES: [&str; 3] = [
            "[[objectSpread.next]]",
            "[[objectSpread.enumerable]]",
            "[[objectSpread.define]]",
        ];
        let name = NAMES.get(index).ok_or_else(invalid)?;
        if self.spread_intrinsics[index] != 0 {
            return Ok(JsValue::Object(self.spread_intrinsics[index]));
        }
        let value = self.builtin(name)?;
        let JsValue::Object(id) = value else {
            unreachable!()
        };
        self.spread_intrinsics[index] = id;
        Ok(value)
    }
    pub(super) fn call_object_spread_builtin(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
    ) -> Result<InvocationResult, Fault> {
        let Some(JsValue::Object(state)) = args.first() else {
            return Err(invalid().into());
        };
        let state = *state;
        let result = match name {
            "[[objectSpread.next]]" => {
                let snapshot = self.spread_state(state)?;
                let Some(entry) = snapshot.keys.get(snapshot.cursor) else {
                    return Ok(InvocationResult::Value(JsValue::Undefined));
                };
                let bytes = key_payload(&entry.key)?;
                self.charge(
                    entry
                        .key
                        .as_string()
                        .map_or(1, |text| text.len() as u64 + 1),
                )?;
                self.charge_bytes(
                    bytes
                        .checked_add(std::mem::size_of::<JsValue>())
                        .ok_or_else(overflow)?,
                )?;
                let snapshot = self.spread_state_mut(state)?;
                let name = &snapshot.keys[snapshot.cursor].key;
                let value = match name {
                    Key::String(text) => JsValue::String(Arc::from(text.as_slice())),
                    Key::Symbol(symbol) => JsValue::Symbol(symbol.clone()),
                };
                snapshot.cursor += 1;
                value
            }
            "[[objectSpread.enumerable]]" => {
                let snapshot = self.spread_state(state)?;
                let source = snapshot.source.ok_or_else(invalid)?;
                let work = scan_work(self.get_object(source)?, snapshot.current()?);
                self.charge(work.saturating_add(1))?;
                let name = self.spread_state(state)?.current()?;
                let object = self.get_object(source)?;
                let enumerable = if let Some(property) = object
                    .properties
                    .iter()
                    .find(|property| property.key == *name)
                {
                    property.enumerable
                } else if let ObjectKind::TypedArray(view) = object.kind {
                    if let Some(index) = typed_arrays::canonical_index(name) {
                        self.typed_valid(view, index)?
                    } else {
                        false
                    }
                } else if let ObjectKind::Boxed(JsValue::String(text)) = &object.kind {
                    property_index(name).is_some_and(|index| (index as usize) < text.len())
                } else {
                    false
                };
                if enumerable {
                    // The following GetProperty first searches for an accessor
                    // and, for data, performs its ordinary value lookup. No
                    // guest code runs between this admission and that Get.
                    self.charge(work.saturating_mul(2))?;
                    let bytes = key_payload(self.spread_state(state)?.current()?)?;
                    // The ordinary Get path copies its lookup key and one
                    // descriptor key. Admit that bounded scratch before it can
                    // enter either native lookup (normal VM accounting remains
                    // conservative until collection).
                    self.charge_bytes(bytes.checked_mul(2).ok_or_else(overflow)?)?;
                }
                JsValue::Boolean(enumerable)
            }
            "[[objectSpread.define]]" => {
                let value = args.get(1).cloned().ok_or_else(invalid)?;
                self.object_spread_define(state, value)?;
                JsValue::Undefined
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }
    fn object_spread_define(&mut self, state: u64, value: JsValue) -> Result<(), Fault> {
        let target = self.spread_state(state)?.target.ok_or_else(invalid)?;
        self.define_ordinary_data(target, DataKey::Snapshot(state), value)
    }
    pub(super) fn data_key<'a>(&'a self, name: &'a DataKey) -> Result<KeyRef<'a>, JsError> {
        match name {
            DataKey::Snapshot(state) => match self.spread_state(*state)?.current()? {
                Key::String(text) => Ok(KeyRef::String(text)),
                Key::Symbol(symbol) => Ok(KeyRef::Symbol(symbol)),
            },
            DataKey::Primitive(JsValue::String(text)) => Ok(KeyRef::String(text)),
            DataKey::Primitive(JsValue::Symbol(symbol)) => Ok(KeyRef::Symbol(symbol)),
            _ => Err(JsError::Verification(
                "own definition requires a normalized property key".into(),
            )),
        }
    }
    pub(super) fn define_ordinary_data(
        &mut self,
        target: u64,
        source: DataKey,
        value: JsValue,
    ) -> Result<(), Fault> {
        if !matches!(self.get_object(target)?.kind, ObjectKind::Ordinary) {
            return Err(
                JsError::Verification("own definition target must be ordinary".into()).into(),
            );
        }
        let count = self.get_object(target)?.properties.len();
        // One lookup plus the possible Vec relocation, before any mutation.
        let work = self.data_key(&source)?.scan_work(self.get_object(target)?);
        self.charge(work.saturating_add(count as u64).saturating_add(1))?;
        let name = self.data_key(&source)?;
        let object = self.get_object(target)?;
        let previous = object
            .properties
            .iter()
            .position(|property| name.matches(&property.key));
        if let Some(index) = previous {
            if !object.properties[index].configurable {
                return Err(JsException::type_error(
                    "cannot redefine a non-configurable spread target property",
                )
                .into());
            }
        } else if !object.extensible {
            return Err(JsException::type_error("spread target object is not extensible").into());
        }
        let key_bytes = name.payload()?;
        let payload = key_bytes
            .checked_add(value_bytes(&value))
            .and_then(|bytes| bytes.checked_add(96))
            .ok_or_else(overflow)?;
        self.charge(name.copy_work())?;
        self.admit_spread_temporary(payload)?;
        let mut admission = payload;
        let prepare = (|| {
            let name = self.data_key(&source)?.copy()?;
            // try_reserve_exact may still report a larger capacity. Include
            // that real storage in both retained accounting and failure unwind.
            let extra = name
                .owned_bytes()
                .checked_sub(key_bytes)
                .ok_or_else(overflow)?;
            let combined = admission.checked_add(extra).ok_or_else(overflow)?;
            self.admit_spread_temporary(extra)?;
            admission = combined;
            if previous.is_none() {
                self.reserve_spread_property(target)?;
            }
            Ok::<_, JsError>(name)
        })();
        let name = match prepare {
            Ok(name) => name,
            Err(error) => {
                self.release_spread_temporary(admission)?;
                return Err(error.into());
            }
        };
        let property = Property {
            key: name,
            value,
            getter: None,
            setter: None,
            accessor: false,
            writable: true,
            enumerable: true,
            configurable: true,
        };
        let object = self.get_object_mut(target)?;
        if let Some(index) = previous {
            object.properties[index] = property;
        } else {
            object.properties.push(property);
        }
        Ok(())
    }
    fn release_spread_temporary(&mut self, bytes: usize) -> Result<(), JsError> {
        let owned = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(|| JsError::Internal("spread temporary accounting underflow".into()))?;
        let debt = self
            .bytes_since_collection
            .checked_sub(bytes)
            .ok_or_else(|| JsError::Internal("spread temporary debt underflow".into()))?;
        self.stats.owned_heap_bytes = owned;
        self.bytes_since_collection = debt;
        Ok(())
    }
    fn admit_spread_temporary(&mut self, bytes: usize) -> Result<(), JsError> {
        self.stats
            .owned_heap_bytes
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        self.bytes_since_collection
            .checked_add(bytes)
            .ok_or_else(overflow)?;
        if let Err(error) = self.charge_bytes(bytes) {
            self.release_spread_temporary(bytes)?;
            return Err(error);
        }
        Ok(())
    }
    fn reserve_spread_property(&mut self, target: u64) -> Result<(), JsError> {
        let properties = &self.get_object(target)?.properties;
        if properties.len() < properties.capacity() {
            return Ok(());
        }
        let old = properties.capacity();
        let length = properties.len();
        let next = old
            .checked_mul(2)
            .map(|capacity| capacity.max(4))
            .ok_or_else(overflow)?;
        let unit = std::mem::size_of::<Property>();
        let bytes = next.checked_mul(unit).ok_or_else(overflow)?;
        // Reserve while admitting both old and new buffers. Existing per-entry
        // admission covers the occupied old storage; spare capacity survives GC.
        self.admit_spread_temporary(bytes)?;
        let result = self
            .get_object_mut(target)?
            .properties
            .try_reserve_exact(next - length);
        if result.is_err() {
            self.release_spread_temporary(bytes)?;
            return Err(overflow());
        }
        let extra = self.get_object(target)?.properties.capacity() - next;
        self.charge_bytes(extra.checked_mul(unit).ok_or_else(overflow)?)?;
        // Retain the full buffer admission conservatively until collection:
        // preexisting ordinary-property writers use per-entry accounting, so
        // subtracting an assumed old-capacity charge could steal payload bytes.
        // entry_bytes recomputes actual retained capacity at the next GC.
        Ok(())
    }
    fn object_spread_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[CopyDataProperties]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        self.save_helper(
            name.into(),
            ["state", "source", "next", "enumerable", "define"]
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
                    name: "source".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "next".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "enumerable".into(),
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
                },
                I::Binary {
                    dst: 7,
                    op: JsBinaryOp::StrictNotEqual,
                    left: 6,
                    right: 5,
                },
                I::JumpIfFalse {
                    condition: 7,
                    target: 14,
                },
                I::Call {
                    dst: 7,
                    callee: 3,
                    this: 5,
                    args: vec![0],
                },
                I::JumpIfFalse {
                    condition: 7,
                    target: 6,
                },
                I::GetProperty {
                    dst: 8,
                    object: 1,
                    key: 6,
                },
                I::Call {
                    dst: 7,
                    callee: 4,
                    this: 5,
                    args: vec![0, 8],
                },
                I::Jump { target: 6 },
                I::Return { value: 5 },
            ],
            9,
        )
    }
}

#[cfg(test)]
#[path = "object_spread_tests.rs"]
mod tests;
