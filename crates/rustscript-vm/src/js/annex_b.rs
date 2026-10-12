//! Annex B's optional variable-environment bridge for block functions. Lexical
//! block closures remain ordinary bytecode bindings; these hooks never perform
//! a name search through the executing block when updating the outer variable.
use super::*;
impl JsRuntime {
    pub(super) fn declare_annex_b(&mut self, name: String) -> Result<bool, Fault> {
        let frame = self.frames.last().expect("frame");
        let variable = frame.variable_environment;
        let configurable = matches!(frame.kind, FrameKind::Eval { .. });
        let mut current = frame.environment;
        loop {
            self.charge(1 + name.len() as u64)?;
            let Some(HeapEntry::Environment {
                parent, bindings, ..
            }) = self.heap.get(&current)
            else {
                return Err(JsError::Internal("missing Annex B environment".into()).into());
            };
            // The existing catch environments use nonlexical mutable bindings;
            // Annex B permits crossing those, unlike ordinary let/const/class.
            if bindings.get(&name).is_some_and(|binding| binding.lexical) {
                return Ok(false);
            }
            if current == variable {
                break;
            }
            current =
                parent.ok_or_else(|| JsError::Internal("missing variable environment".into()))?;
        }
        if variable == self.global_env && !self.get_object(self.global_object)?.extensible {
            let property_key = key(&name);
            let count = self.get_object(self.global_object)?.properties.len();
            self.charge((count as u64).saturating_mul(1 + property_key.len() as u64))?;
            if !self
                .get_object(self.global_object)?
                .properties
                .iter()
                .any(|property| property.key == property_key)
            {
                return Ok(false);
            }
        }
        self.declare(variable, name, configurable)?;
        Ok(true)
    }
    pub(super) fn set_annex_b(
        &mut self,
        name: String,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let variable = self.frames.last().expect("frame").variable_environment;
        if variable != self.global_env {
            self.set_name(variable, name, value)?;
        } else {
            let name = pkey(&name);
            let global = JsValue::Object(self.global_object);
            if let Some(setter) = self
                .descriptor(self.global_object, &name)?
                .and_then(|property| property.setter)
            {
                self.invoke(setter, global, vec![value], None, false, host)?;
            } else {
                // Annex B SetMutableBinding is non-strict. Every program which
                // contains this instruction is verified to be non-strict.
                self.set(&global, name, value, host)?;
            }
        }
        Ok(())
    }
}
