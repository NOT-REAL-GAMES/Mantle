//! Array exotic own-property rules. Length changes visit retained properties,
//! never the numeric range, so a sparse array may have the full u32 length.
use super::*;
const LENGTH: &[u16] = &[108, 101, 110, 103, 116, 104];

impl JsRuntime {
    pub(super) fn array_length_number(&mut self, value: &JsValue) -> Result<u32, Fault> {
        let number = self.number_value(value)?;
        if !number.is_finite()
            || !(0.0..=f64::from(u32::MAX)).contains(&number)
            || number.fract() != 0.0
        {
            return Err(JsException::new("RangeError", "invalid array length").into());
        }
        // This also canonicalizes -0 to the required +0 length value.
        Ok(number as u32)
    }

    /// True when `object.length = value` is an Array's ArraySetLength with an
    /// object value. Its two numeric conversions may reach guest code, also
    /// through an element of a nested array, so they run in a frame.
    pub(super) fn array_length_needs_frame(
        &self,
        object: &JsValue,
        name: &Key,
        value: &JsValue,
    ) -> Result<bool, Fault> {
        let (JsValue::Object(id), JsValue::Object(_)) = (object, value) else {
            return Ok(false);
        };
        Ok(*name == LENGTH && matches!(self.get_object(*id)?.kind, ObjectKind::Array(_)))
    }

    pub(super) fn array_index_writable(
        &self,
        id: u64,
        name: &Key,
        throw: bool,
    ) -> Result<bool, Fault> {
        let object = self.get_object(id)?;
        if let ObjectKind::Array(length) = object.kind
            && property_index(name).is_some_and(|index| index >= length)
            && !object
                .properties
                .iter()
                .find(|p| p.key == LENGTH)
                .ok_or_else(|| JsError::Internal("array length descriptor is absent".into()))?
                .writable
        {
            if throw {
                return Err(JsException::type_error("array length is read-only").into());
            }
            return Ok(false);
        }
        Ok(true)
    }

    /// The caller has validated the ordinary descriptor invariants and normalized
    /// the value. On failed shrink, ES5 still commits the requested writable:false.
    pub(super) fn array_apply_length(
        &mut self,
        id: u64,
        property: Property,
        throw: bool,
    ) -> Result<(), Fault> {
        let applied = self.array_apply_length_result(id, property)?;
        if !applied && throw {
            return Err(JsException::type_error("array element is not configurable").into());
        }
        Ok(())
    }

    pub(super) fn array_apply_length_result(
        &mut self,
        id: u64,
        mut property: Property,
    ) -> Result<bool, Fault> {
        let JsValue::Number(number) = property.value else {
            return Err(JsError::Internal("array length is not normalized".into()).into());
        };
        let requested = number as u32;
        let object = self.get_object(id)?;
        let ObjectKind::Array(old_length) = object.kind else {
            return Err(JsError::Internal("array length target is not array".into()).into());
        };
        // Only a shrinking length inspects and removes elements.
        let work = if requested < old_length {
            (object.properties.len() as u64).saturating_mul(3)
        } else {
            1
        };
        self.charge(work)?;
        // Ordinary array indices have no observable deletion hooks. Finding the
        // highest nonconfigurable index is equivalent to descending deletion and
        // stopping there, without allocating or walking billions of absent slots.
        let blocked = if requested < old_length {
            self.get_object(id)?
                .properties
                .iter()
                .filter(|p| !p.configurable)
                .filter_map(|p| property_index(&p.key))
                .filter(|index| *index >= requested)
                .max()
        } else {
            None
        };
        let length = blocked.map_or(requested, |index| index + 1);
        property.value = JsValue::Number(f64::from(length));
        let object = self.get_object_mut(id)?;
        if length < old_length {
            object
                .properties
                .retain(|p| property_index(&p.key).is_none_or(|index| index < length));
        }
        object.kind = ObjectKind::Array(length);
        *object
            .properties
            .iter_mut()
            .find(|p| p.key == LENGTH)
            .ok_or_else(|| JsError::Internal("array length descriptor is absent".into()))? =
            property;
        Ok(blocked.is_none())
    }

    /// Receiver [[DefineOwnProperty]] after both observable ArraySetLength
    /// numeric conversions. A conversion can mutate length or its writability,
    /// so consult the current descriptor only at this final stage.
    pub(super) fn array_set_normalized_length(
        &mut self,
        id: u64,
        length: u32,
    ) -> Result<bool, Fault> {
        let object = self.get_object(id)?;
        let ObjectKind::Array(old_length) = object.kind else {
            return Err(
                JsError::Verification("array length receiver is not an array".into()).into(),
            );
        };
        // An Array is created with its length first, so the search for the
        // descriptor normally ends at the first property.
        let position = object
            .properties
            .iter()
            .position(|property| property.key == LENGTH)
            .ok_or_else(|| JsError::Internal("array length descriptor is absent".into()))?;
        let mut property = object.properties[position].clone();
        self.charge(position as u64 + 1)?;
        if !property.writable && length != old_length {
            return Ok(false);
        }
        property.value = JsValue::Number(f64::from(length));
        self.array_apply_length_result(id, property)
    }

    pub(super) fn array_assign_length(
        &mut self,
        id: u64,
        value: &JsValue,
        throw: bool,
    ) -> Result<(), Fault> {
        let mut property = self
            .get_object(id)?
            .properties
            .iter()
            .find(|p| p.key == LENGTH)
            .ok_or_else(|| JsError::Internal("array length descriptor is absent".into()))?
            .clone();
        if !property.writable {
            return if throw {
                Err(JsException::type_error("array length is read-only").into())
            } else {
                Ok(())
            };
        }
        property.value = JsValue::Number(f64::from(self.array_length_number(value)?));
        self.array_apply_length(id, property, throw)
    }
}
