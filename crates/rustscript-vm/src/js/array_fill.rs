//! Bounded fill slices for proved ordinary Array writes. Coercions and uncertain
//! descriptors stay in the generic helper. No proof survives this native call.
use super::*;

pub(super) const CHUNK: usize = 1024;
const PROOF_PROPERTIES: usize = 32_768;
const ABSENT: usize = usize::MAX;

fn exhausted() -> JsError {
    JsError::Resource("Array fill storage exhausted".into())
}

impl JsRuntime {
    fn admit_fill_proof_scan(&mut self, id: u64) -> Result<(), JsError> {
        let count =
            u64::try_from(self.get_object(id)?.properties.len()).map_err(|_| exhausted())?;
        // Admit the metadata pass before inspecting key variants or lengths.
        // Both passes visit every property. Only strings of at most ten units
        // can reach array_index's character loop; other keys reject in O(1).
        self.charge(count.checked_add(1).ok_or_else(exhausted)?)?;
        let walk = self
            .get_object(id)?
            .properties
            .iter()
            .try_fold(count, |work, property| {
                let units = property
                    .key
                    .as_string()
                    .filter(|key| key.len() <= 10)
                    .map_or(0, |key| key.len() as u64);
                work.checked_add(units).ok_or_else(exhausted)
            })?;
        // No callbacks, allocation or collection separates these admissions
        // from the proof walk, so its key-length bound remains current.
        self.charge(walk)
    }

    pub(super) fn array_fill_chunk(
        &mut self,
        receiver: &JsValue,
        start: f64,
        end: f64,
        value: &JsValue,
    ) -> Result<f64, JsError> {
        if ![start, end]
            .into_iter()
            .all(|n| n.is_finite() && (0.0..=MAX_LENGTH as f64).contains(&n) && n.fract() == 0.0)
        {
            return Err(invalid());
        }
        let JsValue::Object(id) = receiver else {
            return Ok(start);
        };
        let object = self.get_object(*id)?;
        let ObjectKind::Array(length) = object.kind else {
            return Ok(start);
        };
        let finish = end.min(start + CHUNK as f64);
        if finish <= start || finish > f64::from(length) {
            return Ok(start);
        }
        let (start_index, end_index) = (start as u32, finish as u32);
        let count = (end_index - start_index) as usize;
        let mut remaining_proof = PROOF_PROPERTIES;
        let own_count = object.properties.len();
        if own_count > remaining_proof {
            return Ok(start);
        }
        self.admit_fill_proof_scan(*id)?;
        remaining_proof -= own_count;
        let mut slots = [ABSENT; CHUNK];
        let object = self.get_object(*id)?;
        for (slot, property) in object.properties.iter().enumerate() {
            if let Some(index) = property_index(&property.key)
                && (start_index..end_index).contains(&index)
            {
                if property.accessor || !property.writable {
                    return Ok(start);
                }
                slots[(index - start_index) as usize] = slot;
            }
        }
        let missing = slots[..count]
            .iter()
            .filter(|&&slot| slot == ABSENT)
            .count();
        if missing > 0 {
            if !object.extensible {
                return Ok(start);
            }
            let mut parent = object.prototype;
            let mut resolved = [false; CHUNK];
            let mut unresolved = missing;
            for _ in 0..127 {
                let Some(parent_id) = parent else { break };
                let ancestor = self.get_object(parent_id)?;
                // Exotic numeric semantics and unknown receiver behavior must
                // use ordinary Set. Existing own data shadows them completely.
                if !matches!(ancestor.kind, ObjectKind::Ordinary | ObjectKind::Array(_)) {
                    return Ok(start);
                }
                let properties = ancestor.properties.len();
                if properties > remaining_proof {
                    return Ok(start);
                }
                self.admit_fill_proof_scan(parent_id)?;
                remaining_proof -= properties;
                let ancestor = self.get_object(parent_id)?;
                for property in &ancestor.properties {
                    if let Some(index) = property_index(&property.key)
                        && (start_index..end_index).contains(&index)
                    {
                        let offset = (index - start_index) as usize;
                        if slots[offset] == ABSENT && !resolved[offset] {
                            if property.accessor || !property.writable {
                                return Ok(start);
                            }
                            resolved[offset] = true;
                            unresolved -= 1;
                        }
                    }
                }
                parent = ancestor.prototype;
                if unresolved == 0 {
                    parent = None;
                    break;
                }
            }
            // The slow path owns the established prototype-depth error.
            if parent.is_some() {
                return Ok(start);
            }
        }
        // Every retained value/key and potential Vec growth is admitted before
        // mutation. Resource termination is fatal, never a caught partial Set.
        let clone_work = match value {
            JsValue::HostFunction(name) => name.len() as u64 + 1,
            _ => 1,
        };
        self.charge((count as u64).saturating_mul(12u64.saturating_add(clone_work)))?;
        let admitted = value_bytes(value)
            .checked_add(20 + 96)
            .and_then(|bytes| bytes.checked_mul(count))
            .ok_or_else(exhausted)?;
        self.charge_bytes(admitted)?;
        let object = self.get_object(*id)?;
        let needed = object
            .properties
            .len()
            .checked_add(missing)
            .ok_or_else(invalid)?;
        let old_capacity = object.properties.capacity();
        if needed > old_capacity {
            self.charge_bytes(
                (needed - old_capacity)
                    .checked_mul(std::mem::size_of::<Property>())
                    .ok_or_else(exhausted)?,
            )?;
            let properties = &mut self.get_object_mut(*id)?.properties;
            properties
                .try_reserve_exact(needed - properties.len())
                .map_err(|_| exhausted())?;
            let extra = properties.capacity().saturating_sub(needed);
            self.charge_bytes(
                extra
                    .checked_mul(std::mem::size_of::<Property>())
                    .ok_or_else(exhausted)?,
            )?;
        }
        let object = self.get_object_mut(*id)?;
        for (offset, &slot) in slots[..count].iter().enumerate() {
            if slot == ABSENT {
                object.properties.push(Property {
                    key: pkey(&(start_index + offset as u32).to_string()),
                    value: value.clone(),
                    getter: None,
                    setter: None,
                    accessor: false,
                    writable: true,
                    enumerable: true,
                    configurable: true,
                });
            } else {
                object.properties[slot].value = value.clone();
            }
        }
        Ok(finish)
    }
}

#[cfg(test)]
#[path = "array_fill_tests.rs"]
mod tests;
