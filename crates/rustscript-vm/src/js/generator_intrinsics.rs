//! ECMA-262 generator intrinsic identities and descriptors. These are realm
//! roots, independent of guest changes to global Function or shared prototypes.
use super::*;

fn id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        unreachable!("fresh intrinsic object")
    };
    id
}

impl JsRuntime {
    pub(super) fn initialize_generators(&mut self) -> Result<(), JsError> {
        self.generator_function_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.function_prototype))?);
        self.generator_prototype =
            id(self.object(ObjectKind::Ordinary, Some(self.iterator_prototype))?);
        self.generator_constructor = id(self.builtin("GeneratorFunction")?);
        let function_constructor = self
            .get_object(self.function_prototype)?
            .properties
            .iter()
            .find(|property| property.key == key("constructor"))
            .expect("initialized Function constructor")
            .value
            .clone();
        self.get_object_mut(self.generator_constructor)?.prototype = Some(id(function_constructor));
        // GeneratorFunction is reachable through the intrinsic prototype chain,
        // but is not a standard global binding.
        self.intrinsic_property(
            self.generator_constructor,
            "prototype",
            JsValue::Object(self.generator_function_prototype),
            false,
            false,
        )?;
        self.intrinsic_property(
            self.generator_function_prototype,
            "constructor",
            JsValue::Object(self.generator_constructor),
            false,
            true,
        )?;
        self.intrinsic_property(
            self.generator_function_prototype,
            "prototype",
            JsValue::Object(self.generator_prototype),
            false,
            true,
        )?;
        self.intrinsic_property(
            self.generator_prototype,
            "constructor",
            JsValue::Object(self.generator_function_prototype),
            false,
            true,
        )?;
        for name in ["next", "return", "throw"] {
            self.method(
                self.generator_prototype,
                name,
                &format!("Generator.prototype.{name}"),
            )?;
        }
        for (target, tag) in [
            (self.generator_function_prototype, "GeneratorFunction"),
            (self.generator_prototype, "Generator"),
        ] {
            let key = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
            self.own_set(target, key.clone(), JsValue::string(tag))?;
            let property = self
                .get_object_mut(target)?
                .properties
                .iter_mut()
                .find(|property| property.key == key)
                .expect("installed generator tag");
            property.writable = false;
            property.enumerable = false;
            property.configurable = true;
        }
        Ok(())
    }
}
