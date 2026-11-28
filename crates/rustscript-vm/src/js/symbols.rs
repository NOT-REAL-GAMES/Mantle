//! ECMAScript 2025 Symbol intrinsics (20.4). Symbol descriptions and registry
//! keys are real UTF-16 strings; symbols are opaque identities, never strings.
//! Registry locks contain only bounded native work and never surround guest code.
use super::*;
use std::sync::Mutex;

#[derive(Clone, Debug)]
struct RegistryEntry {
    key: Arc<[u16]>,
    symbol: JsSymbol,
}

#[derive(Debug, Default)]
struct Registry {
    entries: Vec<RegistryEntry>,
    retained_bytes: usize,
}

/// A fresh runtime starts a fresh ECMAScript agent. A future related-realm API
/// may explicitly clone this handle; unrelated documents never share a registry.
/// The append-only registry is bounded by the ordinary VM heap/fuel admission.
#[derive(Clone, Debug, Default)]
pub(super) struct SymbolAgent(Arc<Mutex<Registry>>);

impl SymbolAgent {
    pub(super) fn owned_bytes(&self) -> usize {
        let registry = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        std::mem::size_of::<Mutex<Registry>>()
            + 2 * std::mem::size_of::<usize>()
            + registry.retained_bytes
    }
}

impl JsRuntime {
    pub(super) fn initialize_symbols(&mut self) -> Result<(), JsError> {
        self.charge_bytes(self.symbol_agent.owned_bytes())?;
        let JsValue::Object(prototype) =
            self.object(ObjectKind::Ordinary, Some(self.object_prototype))?
        else {
            unreachable!()
        };
        self.symbol_prototype = prototype;
        let constructor = self.builtin("Symbol")?;
        let JsValue::Object(id) = constructor else {
            unreachable!()
        };
        self.symbol_intrinsic_property(
            id,
            pkey("prototype"),
            JsValue::Object(prototype),
            false,
            false,
        )?;
        self.hidden(prototype, "constructor", constructor.clone())?;
        self.method(id, "for", "Symbol.for")?;
        self.method(id, "keyFor", "Symbol.keyFor")?;
        for well_known in JsWellKnownSymbol::ALL {
            self.symbol_intrinsic_property(
                id,
                pkey(well_known.name()),
                JsValue::Symbol(well_known.symbol()),
                false,
                false,
            )?;
        }
        self.method(prototype, "toString", "Symbol.prototype.toString")?;
        self.method(prototype, "valueOf", "Symbol.prototype.valueOf")?;
        let getter = self.builtin("Symbol.prototype.description")?;
        self.define_accessor(prototype, pkey("description"), Some(getter), None)?;
        self.get_object_mut(prototype)?
            .properties
            .iter_mut()
            .find(|property| property.key == pkey("description"))
            .expect("installed Symbol description accessor")
            .enumerable = false;
        let to_primitive = self.builtin("Symbol.prototype.@@toPrimitive")?;
        self.symbol_intrinsic_property(
            prototype,
            JsPropertyKey::Symbol(JsWellKnownSymbol::ToPrimitive.symbol()),
            to_primitive,
            false,
            true,
        )?;
        self.symbol_intrinsic_property(
            prototype,
            JsPropertyKey::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
            JsValue::string("Symbol"),
            false,
            true,
        )?;
        self.hidden(self.global_object, "Symbol", constructor)?;
        Ok(())
    }

    /// ES2025 Array.prototype [ @@unscopables ]. This exists independently of whether
    /// this frontend admits `with` statements that consume its names.
    pub(super) fn initialize_array_unscopables(&mut self) -> Result<(), JsError> {
        let value = self.object(ObjectKind::Ordinary, None)?;
        let JsValue::Object(id) = value else {
            unreachable!()
        };
        for name in [
            "at",
            "copyWithin",
            "entries",
            "fill",
            "find",
            "findIndex",
            "findLast",
            "findLastIndex",
            "flat",
            "flatMap",
            "includes",
            "keys",
            "toReversed",
            "toSorted",
            "toSpliced",
            "values",
        ] {
            self.own_set(id, pkey(name), JsValue::Boolean(true))?;
        }
        self.symbol_intrinsic_property(
            self.array_prototype,
            Key::Symbol(JsWellKnownSymbol::Unscopables.symbol()),
            value,
            false,
            true,
        )
    }

    pub(super) fn symbol_intrinsic_property(
        &mut self,
        object: u64,
        name: JsPropertyKey,
        value: JsValue,
        writable: bool,
        configurable: bool,
    ) -> Result<(), JsError> {
        self.own_set(object, name.clone(), value)?;
        let property = self
            .get_object_mut(object)?
            .properties
            .iter_mut()
            .find(|property| property.key == name)
            .expect("installed Symbol intrinsic property");
        property.writable = writable;
        property.enumerable = false;
        property.configurable = configurable;
        Ok(())
    }

    pub(super) fn is_symbol_builtin(name: &str) -> bool {
        matches!(
            name,
            "Symbol"
                | "Symbol.for"
                | "Symbol.keyFor"
                | "Symbol.prototype.description"
                | "Symbol.prototype.toString"
                | "Symbol.prototype.valueOf"
                | "Symbol.prototype.@@toPrimitive"
                | "[[symbol.create]]"
                | "[[symbol.register]]"
        )
    }

    pub(super) fn call_symbol_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        construct: bool,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        // Symbol has [[Construct]], but it always throws before any coercion.
        // Its methods have no [[Construct]] and are rejected by builtin metadata.
        if construct {
            return Err(JsException::type_error("Symbol cannot be constructed").into());
        }
        let input = args.first().cloned().unwrap_or(JsValue::Undefined);
        let result = match name {
            "Symbol" if matches!(input, JsValue::Undefined) => self.new_symbol_value(None)?,
            "Symbol" | "Symbol.for" => {
                let helper = self.symbol_string_helper()?;
                let finish = self.builtin(if name == "Symbol" {
                    "[[symbol.create]]"
                } else {
                    "[[symbol.register]]"
                })?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![input, finish],
                    destination,
                    false,
                    host,
                );
            }
            "[[symbol.create]]" | "[[symbol.register]]" => {
                let JsValue::String(text) = input else {
                    return Err(
                        JsError::Internal("Symbol description was not converted".into()).into(),
                    );
                };
                if name == "[[symbol.create]]" {
                    self.new_symbol_value(Some(text))?
                } else {
                    self.register_symbol(text)?
                }
            }
            "Symbol.keyFor" => {
                let JsValue::Symbol(symbol) = input else {
                    return Err(JsException::type_error(
                        "Symbol.keyFor requires a Symbol primitive",
                    )
                    .into());
                };
                let agent = self.symbol_agent.clone();
                let registry = agent.0.lock().unwrap_or_else(|poison| poison.into_inner());
                let mut found = JsValue::Undefined;
                for entry in &registry.entries {
                    self.charge(1)?;
                    if entry.symbol == symbol {
                        found = JsValue::String(entry.key.clone());
                        break;
                    }
                }
                found
            }
            "Symbol.prototype.description" => {
                let symbol = self.this_symbol_value(&this)?;
                match symbol.description() {
                    None => JsValue::Undefined,
                    Some(description) => {
                        // The opaque symbol API exposes borrowed units. Admit
                        // the new Arc copy before allocating it.
                        self.charge_category(description.len() as u64, ChargeKind::String)?;
                        self.charge_bytes(description.len().saturating_mul(2).saturating_add(16))?;
                        JsValue::String(Arc::from(description))
                    }
                }
            }
            "Symbol.prototype.toString" => {
                let symbol = self.this_symbol_value(&this)?;
                self.symbol_descriptive_string(&symbol)?
            }
            "Symbol.prototype.valueOf" | "Symbol.prototype.@@toPrimitive" => {
                // @@toPrimitive intentionally ignores its hint argument.
                JsValue::Symbol(self.this_symbol_value(&this)?)
            }
            _ => return Err(JsError::Internal("unknown Symbol builtin".into()).into()),
        };
        Ok(InvocationResult::Value(result))
    }

    pub(super) fn this_symbol_value(&self, value: &JsValue) -> Result<JsSymbol, Fault> {
        match value {
            JsValue::Symbol(symbol) => Ok(symbol.clone()),
            JsValue::Object(id) => match &self.get_object(*id)?.kind {
                ObjectKind::Boxed(JsValue::Symbol(symbol)) => Ok(symbol.clone()),
                _ => {
                    Err(JsException::type_error("Symbol method receiver has no Symbol data").into())
                }
            },
            _ => Err(JsException::type_error("Symbol method receiver has no Symbol data").into()),
        }
    }

    pub(super) fn symbol_descriptive_string(
        &mut self,
        symbol: &JsSymbol,
    ) -> Result<JsValue, JsError> {
        let description = symbol.description().unwrap_or(&[]);
        let length = description.len().checked_add(8).ok_or_else(|| {
            JsError::Resource("Symbol descriptive string capacity exceeded".into())
        })?;
        // Vec construction and conversion into Arc may both retain a copy.
        self.charge_category(length as u64 * 2, ChargeKind::String)?;
        self.charge_bytes(
            length
                .checked_mul(4)
                .and_then(|n| n.checked_add(40))
                .ok_or_else(|| {
                    JsError::Resource("Symbol descriptive string capacity exceeded".into())
                })?,
        )?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(length)
            .map_err(|_| JsError::Resource("Symbol descriptive string allocation failed".into()))?;
        output.extend_from_slice(&[83, 121, 109, 98, 111, 108, 40]);
        output.extend_from_slice(description);
        output.push(41);
        Ok(JsValue::utf16(output))
    }

    fn new_symbol_value(&mut self, description: Option<Arc<[u16]>>) -> Result<JsValue, JsError> {
        self.charge_bytes(JsSymbol::allocation_bytes(
            description.as_ref().map_or(0, |text| text.len()),
        ))?;
        Ok(JsValue::Symbol(JsSymbol::new(description)))
    }

    fn register_symbol(&mut self, text: Arc<[u16]>) -> Result<JsValue, Fault> {
        let agent = self.symbol_agent.clone();
        let mut registry = agent.0.lock().unwrap_or_else(|poison| poison.into_inner());
        for entry in &registry.entries {
            self.charge(1)?;
            if entry.key.len() != text.len() {
                continue;
            }
            let mut equal = true;
            for (left, right) in entry.key.iter().zip(text.iter()) {
                self.charge_category(1, ChargeKind::String)?;
                if left != right {
                    equal = false;
                    break;
                }
            }
            if equal {
                return Ok(JsValue::Symbol(entry.symbol.clone()));
            }
        }
        if registry.entries.len() == registry.entries.capacity() {
            let old = registry.entries.capacity();
            let capacity = old.saturating_mul(2).max(4);
            let bytes = capacity
                .checked_sub(old)
                .and_then(|n| n.checked_mul(std::mem::size_of::<RegistryEntry>()))
                .ok_or_else(|| JsError::Resource("Symbol registry capacity exhausted".into()))?;
            self.charge_bytes(bytes)?;
            registry
                .entries
                .try_reserve_exact(capacity - old)
                .map_err(|_| JsError::Resource("Symbol registry allocation failed".into()))?;
            let actual_growth = registry.entries.capacity() - old;
            registry.retained_bytes = registry
                .retained_bytes
                .saturating_add(actual_growth * std::mem::size_of::<RegistryEntry>());
            let extra = registry.entries.capacity().saturating_sub(capacity);
            if extra != 0 {
                self.charge_bytes(extra * std::mem::size_of::<RegistryEntry>())?;
            }
        }
        // The key and description share the same immutable units, but count
        // both conservatively like ordinary retained Arc string values.
        self.charge_bytes(text.len().saturating_mul(2))?;
        self.charge_bytes(JsSymbol::allocation_bytes(text.len()))?;
        let symbol = JsSymbol::new_registered(Some(text.clone()));
        registry.retained_bytes = registry.retained_bytes.saturating_add(
            text.len()
                .saturating_mul(2)
                .saturating_add(symbol.owned_bytes()),
        );
        registry.entries.push(RegistryEntry {
            key: text,
            symbol: symbol.clone(),
        });
        Ok(JsValue::Symbol(symbol))
    }

    fn symbol_string_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[SymbolStringConversion]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        use JsInstruction as I;
        self.save_helper(
            name.into(),
            vec!["input".into(), "finish".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "input".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "finish".into(),
                },
                I::Constant {
                    dst: 2,
                    value: JsConstant::Undefined,
                },
                I::ToString { dst: 0, value: 0 },
                I::Call {
                    dst: 0,
                    callee: 1,
                    this: 2,
                    args: vec![0],
                },
                I::Return { value: 0 },
            ],
            3,
        )
    }
}
