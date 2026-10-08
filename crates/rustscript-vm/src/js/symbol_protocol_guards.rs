//! Honest admission for well-known-symbol protocols not implemented yet.
//! These guards never call guest accessors or substitute a successful result.
//! Ordinary absent hooks retain existing behavior; a consulted custom hook
//! produces the VM's catchable, sticky UnsupportedError evidence.
use super::*;

impl JsRuntime {
    /// Entry guards for already-exposed methods. Array result creation also
    /// needs guard_array_species at its real algorithm checkpoint, after guest
    /// length/index coercion and callback validation. Concat rechecks each input
    /// immediately before IsConcatSpreadable, because earlier getters may mutate
    /// a later input. Checking only here would miss such mutations.
    pub(super) fn guard_symbol_builtin(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let undefined = JsValue::Undefined;
        let first = args.first().unwrap_or(&undefined);
        match name {
            "String.prototype.match"
            | "String.prototype.search"
            | "String.prototype.replace"
            | "String.prototype.replaceAll"
            | "String.prototype.split"
            | "String.prototype.matchAll" => {
                // RequireObjectCoercible precedes GetMethod on the argument.
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Ok(());
                }
                if matches!(
                    name,
                    "String.prototype.replaceAll" | "String.prototype.matchAll"
                ) {
                    self.guard_is_regexp_hook(first, name, host)?;
                }
                let hook = match name {
                    "String.prototype.match" => JsWellKnownSymbol::Match,
                    "String.prototype.search" => JsWellKnownSymbol::Search,
                    "String.prototype.replace" | "String.prototype.replaceAll" => {
                        JsWellKnownSymbol::Replace
                    }
                    "String.prototype.split" => JsWellKnownSymbol::Split,
                    "String.prototype.matchAll" => JsWellKnownSymbol::MatchAll,
                    _ => unreachable!(),
                };
                self.guard_symbol_method(first, hook, name, host)?;
                // Default RegExp @@split uses SpeciesConstructor. This guard
                // applies only to actual regex separators, not ordinary strings.
                if name == "String.prototype.split" && self.protocol_is_regexp(first)? {
                    self.guard_species_constructor(first, "RegExp @@split species", host)?;
                }
            }
            "String.prototype.startsWith"
            | "String.prototype.endsWith"
            | "String.prototype.includes" => {
                if !matches!(this, JsValue::Null | JsValue::Undefined) {
                    self.guard_is_regexp_hook(first, name, host)?;
                }
            }
            "RegExp" => self.guard_is_regexp_hook(first, name, host)?,
            "Array.prototype.concat" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Ok(());
                }
                self.guard_array_species(this, host)?;
            }
            // map/filter/slice/splice must use guard_array_species at their
            // actual creation checkpoint. Entry inspection would precede length
            // and callback/index validation and could replace an earlier throw.
            // every/some/reduce/forEach never use ArraySpeciesCreate.
            _ => {}
        }
        Ok(())
    }

    /// Must precede the current callable-only instanceof fallback. A plain
    /// object may legally define @@hasInstance; reporting TypeError would hide
    /// the missing custom protocol behind an unrelated exception.
    pub(super) fn guard_symbol_instanceof(
        &mut self,
        right: &JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let mut value = right.clone();
        for _ in 0..128 {
            self.guard_symbol_method(&value, JsWellKnownSymbol::HasInstance, "instanceof", host)?;
            let JsValue::Object(id) = value else {
                return Ok(());
            };
            match &self.get_object(id)?.kind {
                ObjectKind::Bound { target, .. } => value = target.clone(),
                _ => return Ok(()),
            }
        }
        Err(JsError::Resource("bound instanceof protocol depth exceeded".into()).into())
    }

    pub(super) fn guard_array_species(
        &mut self,
        value: &JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        if let JsValue::Object(id) = value
            && matches!(self.get_object(*id)?.kind, ObjectKind::Array(_))
        {
            self.guard_species_constructor(value, "Array species construction", host)?;
        }
        Ok(())
    }

    pub(super) fn guard_concat_spreadability(
        &mut self,
        value: &JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        // IsConcatSpreadable returns false for primitives before looking up a
        // property. A Symbol.isConcatSpreadable on Number.prototype is irrelevant.
        if !is_object(value) {
            return Ok(());
        }
        if let Some(property) = self.protocol_descriptor(
            value,
            &JsPropertyKey::Symbol(JsWellKnownSymbol::IsConcatSpreadable.symbol()),
            host,
        )? && Self::protocol_value_is_present(&property, false)
        {
            return Self::missing_symbol_protocol("Array concat @@isConcatSpreadable");
        }
        Ok(())
    }

    fn guard_is_regexp_hook(
        &mut self,
        value: &JsValue,
        context: &str,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        // IsRegExp only consults @@match on objects, never boxed primitives
        // created merely by a property read on a primitive.
        if !is_object(value) {
            return Ok(());
        }
        if let Some(property) = self.protocol_descriptor(
            value,
            &JsPropertyKey::Symbol(JsWellKnownSymbol::Match.symbol()),
            host,
        )? && Self::protocol_value_is_present(&property, false)
        {
            return Self::missing_symbol_protocol(context);
        }
        Ok(())
    }

    fn guard_symbol_method(
        &mut self,
        value: &JsValue,
        symbol: JsWellKnownSymbol,
        context: &str,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        if let Some(property) =
            self.protocol_descriptor(value, &JsPropertyKey::Symbol(symbol.symbol()), host)?
            && Self::protocol_value_is_present(&property, true)
        {
            return Self::missing_symbol_protocol(context);
        }
        Ok(())
    }

    fn protocol_value_is_present(property: &Property, null_is_absent: bool) -> bool {
        if property.accessor {
            // An accessor with no getter is ordinary undefined; any getter is
            // observable and cannot be run by this native admission guard.
            property.getter.is_some()
        } else {
            !matches!(property.value, JsValue::Undefined)
                && !(null_is_absent && matches!(property.value, JsValue::Null))
        }
    }

    fn guard_species_constructor(
        &mut self,
        value: &JsValue,
        context: &str,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let Some(constructor) = self.protocol_descriptor(value, &pkey("constructor"), host)? else {
            return Ok(());
        };
        if constructor.accessor {
            return if constructor.getter.is_some() {
                Self::missing_symbol_protocol(context)
            } else {
                Ok(())
            };
        }
        if is_object(&constructor.value)
            && let Some(species) = self.protocol_descriptor(
                &constructor.value,
                &JsPropertyKey::Symbol(JsWellKnownSymbol::Species.symbol()),
                host,
            )?
            && Self::protocol_value_is_present(&species, true)
        {
            return Self::missing_symbol_protocol(context);
        }
        Ok(())
    }

    fn protocol_is_regexp(&self, value: &JsValue) -> Result<bool, JsError> {
        match value {
            JsValue::Object(id) => Ok(matches!(self.get_object(*id)?.kind, ObjectKind::RegExp(_))),
            _ => Ok(false),
        }
    }

    /// Descriptor-only lookup performs no getter and charges each scanned slot.
    /// String indices do not matter for these non-index protocol keys. Native
    /// hosts expose typed, bounded value properties through get_key; they do not
    /// execute guest accessor functions through that synchronous boundary.
    fn protocol_descriptor(
        &mut self,
        value: &JsValue,
        key: &Key,
        host: &mut impl JsHost,
    ) -> Result<Option<Property>, Fault> {
        if let JsValue::HostObject(id) = value {
            let result = host.get_key(*id, key);
            let value = self.finish_host(host, result)?;
            if matches!(value, JsValue::Undefined) {
                let result = host.own_keys(*id);
                let keys = self.finish_host(host, result)?;
                self.charge(keys.len() as u64)?;
                if !keys.iter().any(|candidate| candidate == key) {
                    return self.protocol_descriptor(
                        &JsValue::Object(self.object_prototype),
                        key,
                        host,
                    );
                }
            }
            return Ok(Some(Property {
                key: key.clone(),
                value,
                getter: None,
                setter: None,
                accessor: false,
                writable: true,
                enumerable: true,
                configurable: true,
            }));
        }
        let mut current = match value {
            JsValue::Object(id) => Some(*id),
            JsValue::String(_) => Some(self.string_prototype),
            JsValue::Number(_) => Some(self.number_prototype),
            JsValue::Boolean(_) => Some(self.boolean_prototype),
            JsValue::Symbol(_) => Some(self.symbol_prototype),
            JsValue::HostFunction(_) => Some(self.function_prototype),
            _ => None,
        };
        for _ in 0..128 {
            let Some(id) = current else {
                return Ok(None);
            };
            self.charge(self.get_object(id)?.properties.len() as u64 + 1)?;
            let object = self.get_object(id)?;
            if let Some(property) = object
                .properties
                .iter()
                .find(|property| property.key == *key)
            {
                return Ok(Some(property.clone()));
            }
            current = object.prototype;
        }
        if current.is_some() {
            Err(JsError::Resource("symbol protocol prototype depth exceeded".into()).into())
        } else {
            Ok(None)
        }
    }

    fn missing_symbol_protocol(context: &str) -> Result<(), Fault> {
        Err(JsException::unsupported(format!(
            "custom symbol protocol is not implemented: {context}"
        ))
        .into())
    }
}
