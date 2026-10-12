//! Realm-local Promise and AsyncFunction intrinsic identities (ECMA-262 16,
//! 27.2 and 27.7). Promise algorithms and async suspension live separately.
use super::*;

fn id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        unreachable!("fresh intrinsic object")
    };
    id
}

impl JsRuntime {
    pub(super) fn initialize_promises(&mut self) -> Result<(), JsError> {
        // The prototype itself has no Promise internal slots.
        self.promise_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.object_prototype))?);
        self.promise_constructor = id(self.builtin("Promise")?);
        self.intrinsic_property(
            self.promise_constructor,
            "prototype",
            JsValue::Object(self.promise_prototype),
            false,
            false,
        )?;
        self.intrinsic_property(
            self.promise_prototype,
            "constructor",
            JsValue::Object(self.promise_constructor),
            true,
            true,
        )?;
        for method in ["then", "catch", "finally"] {
            self.method(
                self.promise_prototype,
                method,
                &format!("Promise.prototype.{method}"),
            )?;
        }
        for method in [
            "all",
            "allSettled",
            "any",
            "race",
            "resolve",
            "reject",
            "withResolvers",
            "try",
        ] {
            self.method(
                self.promise_constructor,
                method,
                &format!("Promise.{method}"),
            )?;
        }
        let getter = self.builtin("get Promise[Symbol.species]")?;
        let species = Key::Symbol(JsWellKnownSymbol::Species.symbol());
        self.define_accessor(
            self.promise_constructor,
            species.clone(),
            Some(getter),
            None,
        )?;
        let property = self
            .get_object_mut(self.promise_constructor)?
            .properties
            .iter_mut()
            .find(|property| property.key == species)
            .expect("installed Promise species");
        property.enumerable = false;
        property.configurable = true;
        self.intrinsic_property(
            self.global_object,
            "Promise",
            JsValue::Object(self.promise_constructor),
            true,
            true,
        )?;

        // AsyncFunction is reachable through async functions' prototype chain,
        // not a global binding. Its constructor inherits the intrinsic Function
        // constructor; AsyncFunction.prototype is an ordinary noncallable object.
        self.async_function_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.function_prototype))?);
        self.async_function_constructor = id(self.builtin("AsyncFunction")?);
        let function_constructor = self
            .get_object(self.function_prototype)?
            .properties
            .iter()
            .find(|property| property.key == key("constructor"))
            .expect("initialized Function constructor")
            .value
            .clone();
        self.get_object_mut(self.async_function_constructor)?
            .prototype = Some(id(function_constructor));
        self.intrinsic_property(
            self.async_function_constructor,
            "prototype",
            JsValue::Object(self.async_function_prototype),
            false,
            false,
        )?;
        self.intrinsic_property(
            self.async_function_prototype,
            "constructor",
            JsValue::Object(self.async_function_constructor),
            false,
            true,
        )?;
        for (target, tag) in [
            (self.promise_prototype, "Promise"),
            (self.async_function_prototype, "AsyncFunction"),
        ] {
            let key = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
            self.own_set(target, key.clone(), JsValue::string(tag))?;
            let property = self
                .get_object_mut(target)?
                .properties
                .iter_mut()
                .find(|property| property.key == key)
                .expect("installed Promise/AsyncFunction tag");
            property.writable = false;
            property.enumerable = false;
            property.configurable = true;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "promise_intrinsics_tests.rs"]
mod tests;
