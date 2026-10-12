//! ECMA-262 16 async iterator and async generator intrinsic identities.
//! Prototype objects carry no generator state and are never public globals.
use super::*;

fn id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        unreachable!("fresh intrinsic object")
    };
    id
}

impl JsRuntime {
    pub(super) fn initialize_async_generators(&mut self) -> Result<(), JsError> {
        self.async_iterator_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.object_prototype))?);
        let iterator_self = self.builtin("[[asyncIterator.self]]")?;
        let iterator_key = Key::Symbol(JsWellKnownSymbol::AsyncIterator.symbol());
        self.own_set(
            self.async_iterator_prototype,
            iterator_key.clone(),
            iterator_self,
        )?;
        self.get_object_mut(self.async_iterator_prototype)?
            .properties
            .iter_mut()
            .find(|property| property.key == iterator_key)
            .expect("installed async iterator identity")
            .enumerable = false;

        self.async_from_sync_iterator_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.async_iterator_prototype))?);
        self.async_generator_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.async_iterator_prototype))?);
        self.async_generator_function_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.function_prototype))?);
        self.async_generator_function_constructor = id(self.builtin("AsyncGeneratorFunction")?);
        let function_constructor = self
            .get_object(self.function_prototype)?
            .properties
            .iter()
            .find(|property| property.key == key("constructor"))
            .expect("initialized Function constructor")
            .value
            .clone();
        self.get_object_mut(self.async_generator_function_constructor)?
            .prototype = Some(id(function_constructor));
        self.intrinsic_property(
            self.async_generator_function_constructor,
            "prototype",
            JsValue::Object(self.async_generator_function_prototype),
            false,
            false,
        )?;
        self.intrinsic_property(
            self.async_generator_function_prototype,
            "constructor",
            JsValue::Object(self.async_generator_function_constructor),
            false,
            true,
        )?;
        self.intrinsic_property(
            self.async_generator_function_prototype,
            "prototype",
            JsValue::Object(self.async_generator_prototype),
            false,
            true,
        )?;
        self.intrinsic_property(
            self.async_generator_prototype,
            "constructor",
            JsValue::Object(self.async_generator_function_prototype),
            false,
            true,
        )?;
        for (prototype, prefix) in [
            (self.async_generator_prototype, "AsyncGenerator.prototype"),
            (
                self.async_from_sync_iterator_prototype,
                "AsyncFromSyncIterator.prototype",
            ),
        ] {
            for name in ["next", "return", "throw"] {
                self.method(prototype, name, &format!("{prefix}.{name}"))?;
            }
        }
        for (target, tag) in [
            (
                self.async_generator_function_prototype,
                "AsyncGeneratorFunction",
            ),
            (self.async_generator_prototype, "AsyncGenerator"),
        ] {
            let tag_key = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
            self.own_set(target, tag_key.clone(), JsValue::string(tag))?;
            let property = self
                .get_object_mut(target)?
                .properties
                .iter_mut()
                .find(|property| property.key == tag_key)
                .expect("installed async generator tag");
            property.writable = false;
            property.enumerable = false;
            property.configurable = true;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "async_generator_intrinsics_tests.rs"]
mod tests;
