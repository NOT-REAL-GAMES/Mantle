//! Shared own-property lookup and virtual String/typed-array properties.
use super::*;

impl JsRuntime {
    pub(super) fn string_index(&self, id: u64, name: &Key) -> Result<Option<u16>, JsError> {
        let ObjectKind::Boxed(JsValue::String(text)) = &self.get_object(id)?.kind else {
            return Ok(None);
        };
        Ok(property_index(name).and_then(|index| text.get(index as usize).copied()))
    }

    pub(super) fn own_descriptor(&self, id: u64, name: &Key) -> Result<Option<Property>, JsError> {
        let object = self.get_object(id)?;
        if let ObjectKind::TypedArray(view) = object.kind
            && let Some(index) = typed_arrays::canonical_index(name)
        {
            return self.typed_descriptor(view, name, index);
        }
        if matches!(object.kind, ObjectKind::Proxy(_)) {
            return Err(proxy::native_path());
        }
        Ok(Self::object_own_descriptor(object, name))
    }

    /// Fresh dense Arrays store length first, followed by their numeric keys.
    /// Treat that layout only as a hint: deletion, insertion, or reordered
    /// descriptors may invalidate the position, so require the current key to
    /// match and otherwise retain the full search. No mutation invalidation or
    /// additional object storage is needed. The checked addition also handles
    /// the highest Array index on wasm32 without narrowing or wrapping.
    pub(super) fn object_property_slot(object: &Object, name: &Key) -> Option<usize> {
        if let ObjectKind::Array(length) = object.kind
            && let Some(index) = property_index(name)
        {
            // An Array's length exceeds every index it owns, so an index at
            // or past it is absent. Appending must not scan the elements.
            if index >= length {
                return None;
            }
            if let Some(slot) = usize::try_from(index)
                .ok()
                .and_then(|index| index.checked_add(1))
                && object
                    .properties
                    .get(slot)
                    .is_some_and(|property| property.key == name)
            {
                return Some(slot);
            }
        }
        object
            .properties
            .iter()
            .position(|property| property.key == name)
    }

    // The prototype walker already holds the object. Reuse that borrow rather
    // than resolving its heap identity again for every ordinary property read.
    pub(super) fn object_own_descriptor(object: &Object, name: &Key) -> Option<Property> {
        if let Some(slot) = Self::object_property_slot(object, name) {
            return Some(object.properties[slot].clone());
        }
        let ObjectKind::Boxed(JsValue::String(text)) = &object.kind else {
            return None;
        };
        let unit = property_index(name)
            .and_then(|index| text.get(index as usize))
            .copied()?;
        Some(Property {
            key: name.clone(),
            value: JsValue::utf16(vec![unit]),
            getter: None,
            setter: None,
            accessor: false,
            writable: false,
            enumerable: true,
            configurable: false,
        })
    }

    /// Snapshot keys and enumerability, including virtual string indices. Charge
    /// scratch storage before constructing the potentially large index list.
    pub(super) fn own_keys(&mut self, id: u64) -> Result<Vec<(Key, bool)>, JsError> {
        let object = self.get_object(id)?;
        if matches!(object.kind, ObjectKind::Proxy(_)) {
            return Err(proxy::native_path());
        }
        let length = match &object.kind {
            ObjectKind::Boxed(JsValue::String(text)) => text.len(),
            ObjectKind::TypedArray(view) => self.typed_length(*view)?.unwrap_or(0) as usize,
            _ => 0,
        };
        let count = length.saturating_add(object.properties.len());
        let bytes = length.saturating_mul(64).saturating_add(
            object
                .properties
                .iter()
                .map(|p| p.key.owned_bytes() + 64)
                .sum::<usize>(),
        );
        self.charge(
            (count as u64).saturating_mul(1 + u64::from(count.checked_ilog2().unwrap_or(0))),
        )?;
        self.charge_bytes(bytes)?;
        let mut keys = Vec::with_capacity(count);
        for index in 0..length {
            keys.push((pkey(&index.to_string()), true));
        }
        for property in &self.get_object(id)?.properties {
            if !property_index(&property.key).is_some_and(|i| (i as usize) < length) {
                keys.push((property.key.clone(), property.enumerable));
            }
        }
        // Stable sorting retains insertion order of non-index properties.
        keys.sort_by_key(|(name, _)| {
            property_index(name).map_or((if name.as_string().is_some() { 1 } else { 2 }, 0), |i| {
                (0, i)
            })
        });
        Ok(keys)
    }
}

#[cfg(test)]
#[path = "array_property_tests.rs"]
mod tests;
