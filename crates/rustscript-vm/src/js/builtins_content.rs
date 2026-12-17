//! Component-builder builtins. Guest getters, setters and coercions run through
//! ordinary bytecode frames so they retain yielding, exception and quota rules.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

struct Code(Vec<I>);
impl Code {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn emit(&mut self, instruction: I) -> usize {
        let at = self.0.len();
        self.0.push(instruction);
        at
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: value } | I::JumpIfFalse { target: value, .. } => *value = target,
            _ => unreachable!("helper branch"),
        }
    }
    fn name(&mut self, dst: u16, name: &str) {
        self.emit(I::GetName {
            dst,
            name: name.into(),
        });
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
        });
    }
    fn get(&mut self, dst: u16, object: u16, key: u16) {
        self.emit(I::GetProperty { dst, object, key });
    }
    fn add(&mut self, dst: u16, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op: B::Add,
            left,
            right,
        });
    }
}

impl JsRuntime {
    pub(super) fn install_content_prototype_accessors(&mut self) -> Result<(), JsError> {
        let getter = self.builtin("[[content.legacyProtoGet]]")?;
        let setter = self.builtin("[[content.legacyProtoSet]]")?;
        for (function, name, length) in [
            (&getter, "get __proto__", 0.0),
            (&setter, "set __proto__", 1.0),
        ] {
            let JsValue::Object(id) = function else {
                unreachable!()
            };
            self.hidden(*id, "name", JsValue::string(name))?;
            self.hidden(*id, "length", JsValue::Number(length))?;
        }
        self.define_accessor(
            self.object_prototype,
            key("__proto__"),
            Some(getter),
            Some(setter),
        )?;
        self.get_object_mut(self.object_prototype)?
            .properties
            .iter_mut()
            .find(|property| property.key == key("__proto__"))
            .expect("installed accessor")
            .enumerable = false;
        Ok(())
    }
    pub(super) fn content_set_prototype(
        &mut self,
        target: JsValue,
        prototype: JsValue,
    ) -> ResultValue {
        if matches!(target, JsValue::Null | JsValue::Undefined) {
            return Err(
                JsException::type_error("cannot set prototype of null or undefined").into(),
            );
        }
        if !matches!(prototype, JsValue::Null) && !is_object(&prototype) {
            return Err(JsException::type_error("prototype must be object or null").into());
        }
        let id = match target {
            JsValue::Object(id) => id,
            JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                return Err(JsException::unsupported(
                    "native object prototype mutation is not implemented",
                )
                .into());
            }
            // Object.setPrototypeOf returns primitives unchanged, but only
            // after validating the supplied prototype's type.
            _ => return Ok(target),
        };
        if !self.set_prototype_internal(id, prototype)? {
            return Err(JsException::type_error("prototype mutation was rejected").into());
        }
        Ok(target)
    }
    pub(super) fn is_content_builtin(name: &str) -> bool {
        matches!(
            name,
            "Object.entries"
                | "Object.values"
                | "Object.assign"
                | "String.prototype.padStart"
                | "String.prototype.padEnd"
                | "String.prototype.replaceAll"
        ) || name.starts_with("[[content.")
    }
    pub(super) fn call_content_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        construct: bool,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if construct {
            return Err(JsException::type_error("builtin is not a constructor").into());
        }
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "[[content.legacyProtoGet]]" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(
                        JsException::type_error("prototype receiver is null or undefined").into(),
                    );
                }
                if matches!(this, JsValue::HostFunction(_)) {
                    JsValue::Object(self.function_prototype)
                } else {
                    let value = self.box_value(this)?;
                    let JsValue::Object(id) = value else {
                        return Err(JsException::type_error(
                            "native object prototype inspection is not supported",
                        )
                        .into());
                    };
                    self.get_object(id)?
                        .prototype
                        .map_or(JsValue::Null, JsValue::Object)
                }
            }
            "[[content.legacyProtoSet]]" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(
                        JsException::type_error("prototype receiver is null or undefined").into(),
                    );
                }
                if (is_object(&arg(0)) || matches!(arg(0), JsValue::Null)) && is_object(&this) {
                    self.content_set_prototype(this, arg(0))?;
                }
                JsValue::Undefined
            }

            "Object.entries" | "Object.values" => {
                if matches!(arg(0), JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot convert null or undefined to object",
                    )
                    .into());
                }
                let helper = self.content_enumeration_helper()?;
                let keys = self.builtin("[[content.stringKeys]]")?;
                let enumerable = self.builtin("[[content.enumerable]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![
                        arg(0),
                        keys,
                        enumerable,
                        JsValue::Boolean(name == "Object.entries"),
                    ],
                    destination,
                    false,
                    host,
                );
            }
            "Object.assign" => {
                if matches!(arg(0), JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "cannot convert null or undefined to object",
                    )
                    .into());
                }
                let target = self.box_value(arg(0))?;
                let sources = self.content_array(args.into_iter().skip(1).map(Some).collect())?;
                let helper = self.content_assign_helper()?;
                let keys = self.builtin("[[content.keys]]")?;
                let enumerable = self.builtin("[[content.enumerable]]")?;
                let check = self.builtin("[[content.assignCheck]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![target, sources, keys, enumerable, check],
                    destination,
                    false,
                    host,
                );
            }
            "[[content.keys]]" | "[[content.stringKeys]]" => {
                let keys = self.content_own_keys(&arg(0), host)?;
                self.content_array(
                    keys.into_iter()
                        .filter(|key| name != "[[content.stringKeys]]" || key.as_string().is_some())
                        .map(|key| Some(key.to_value()))
                        .collect(),
                )?
            }
            "[[content.enumerable]]" => {
                let key = self.coerce_property_key(&arg(1))?;
                JsValue::Boolean(self.content_enumerable(&arg(0), &key, host)?)
            }
            "[[content.assignCheck]]" => {
                if matches!(arg(1),JsValue::String(ref value) if value.as_ref()==key("__proto__"))
                    && let JsValue::HostObject(id) = arg(0)
                {
                    let keys = host.own_keys(id);
                    if !self.finish_host(host, keys)?.contains(&pkey("__proto__")) {
                        return Err(JsException::type_error(
                            "native object prototype mutation is not supported",
                        )
                        .into());
                    }
                }

                let assigned_key = self.coerce_property_key(&arg(1))?;
                if let JsValue::Object(id) = arg(0)
                    && let ObjectKind::Boxed(JsValue::String(text)) = &self.get_object(id)?.kind
                    && (arg(1) == JsValue::string("length")
                        || property_index(&assigned_key).is_some_and(|i| (i as usize) < text.len()))
                {
                    return Err(
                        JsException::type_error("string indices and length are read-only").into(),
                    );
                }
                JsValue::Undefined
            }
            "String.prototype.padStart" | "String.prototype.padEnd" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(
                        JsException::type_error("string receiver is null or undefined").into(),
                    );
                }
                let helper = self.content_pad_helper()?;
                let converter = self.primitive_function()?;
                let needed = self.builtin("[[content.padNeeded]]")?;
                let finish = self.builtin("[[content.padFinish]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![
                        this,
                        arg(0),
                        arg(1),
                        JsValue::Boolean(name.ends_with("padStart")),
                        converter,
                        needed,
                        finish,
                    ],
                    destination,
                    false,
                    host,
                );
            }
            "[[content.padNeeded]]" => JsValue::Boolean(
                content_length(self.number_value(&arg(1))?) > self.coerce_units(&arg(0))?.len(),
            ),
            "[[content.padFinish]]" => {
                self.content_pad(arg(0), arg(1), arg(2), arg(3).is_truthy())?
            }
            "String.prototype.replaceAll" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(
                        JsException::type_error("string receiver is null or undefined").into(),
                    );
                }
                let regex = self.regex(&arg(0));
                if let Some(regex) = &regex
                    && !regex.global
                {
                    return Err(JsException::type_error(
                        "replaceAll requires a global regular expression",
                    )
                    .into());
                }
                let helper = self.content_replace_helper()?;
                let converter = self.primitive_function()?;
                let finish = self.builtin("[[content.replaceFinish]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![
                        this,
                        arg(0),
                        arg(1),
                        JsValue::Boolean(regex.is_some()),
                        JsValue::Boolean(self.is_callable(&arg(1))),
                        converter,
                        finish,
                    ],
                    destination,
                    false,
                    host,
                );
            }
            "[[content.replaceFinish]]" => {
                let text = self.coerce_units(&arg(0))?;
                let matches = self.content_matches(&arg(1), &text)?;
                let regex = self.regex(&arg(1));
                if self.is_callable(&arg(2)) {
                    return self.content_replace_callback(
                        text,
                        matches,
                        regex,
                        arg(2),
                        destination,
                        host,
                    );
                }
                {
                    let replacement = self.coerce_units(&arg(2))?;
                    self.content_replace_text(&text, &matches, regex.as_ref(), &replacement)?
                }
            }
            "[[content.callbackArgs]]" => {
                let captures = self.array_values(&arg(0), host)?;
                let mut values = captures.into_iter().map(Some).collect::<Vec<_>>();
                values.extend([Some(arg(1)), Some(arg(2))]);
                // A pattern with named groups also passes its groups object.
                if !matches!(arg(3), JsValue::Undefined) {
                    values.push(Some(arg(3).clone()));
                }
                self.content_array(values)?
            }
            _ => return Err(JsError::Internal("unknown component builtin".into()).into()),
        };
        Ok(InvocationResult::Value(value))
    }
    pub(super) fn content_array(
        &mut self,
        values: Vec<Option<JsValue>>,
    ) -> Result<JsValue, JsError> {
        // The fresh Array builder admits storage and charges its linear scans
        // and index creation. It does not search prior properties on insertion.
        self.array(values)
    }
    pub(super) fn content_own_keys(
        &mut self,
        value: &JsValue,
        host: &mut impl JsHost,
    ) -> Result<Vec<Key>, Fault> {
        let mut keys = match value {
            JsValue::Object(id) => {
                return Ok(self
                    .own_keys(*id)?
                    .into_iter()
                    .map(|(key, _)| key)
                    .collect());
            }
            JsValue::String(text) => {
                self.charge(text.len() as u64)?;
                self.charge_bytes(text.len().saturating_mul(48))?;
                let mut keys = (0..text.len())
                    .map(|i| pkey(&i.to_string()))
                    .collect::<Vec<_>>();
                keys.push(pkey("length"));
                keys
            }
            JsValue::HostObject(id) => {
                let result = host.own_keys(*id);
                self.finish_host(host, result)?
            }
            _ => Vec::new(),
        };
        keys.sort_by_key(|key| {
            property_index(key).map_or((if key.as_string().is_some() { 1 } else { 2 }, 0), |i| {
                (0, i)
            })
        });
        // String exotic indices precede ordinary keys and must appear once.
        let mut seen = BTreeSet::new();
        keys.retain(|key| seen.insert(key.clone()));
        Ok(keys)
    }
    fn content_enumerable(
        &mut self,
        value: &JsValue,
        name: &Key,
        host: &mut impl JsHost,
    ) -> Result<bool, Fault> {
        match value {
            JsValue::Object(id) => {
                let object = self.get_object(*id)?;
                let work = object
                    .properties
                    .iter()
                    .map(|p| 1 + p.key.owned_bytes())
                    .sum::<usize>();
                let result = self
                    .own_descriptor(*id, name)?
                    .is_some_and(|p| p.enumerable);
                self.charge(work as u64)?;
                Ok(result)
            }
            JsValue::String(text) => {
                Ok(property_index(name).is_some_and(|i| (i as usize) < text.len()))
            }
            JsValue::HostObject(id) => {
                let result = host.own_keys(*id);
                Ok(self
                    .finish_host(host, result)?
                    .iter()
                    .any(|key| key == name))
            }
            _ => Ok(false),
        }
    }
    fn content_enumeration_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ObjectEnumerableValues]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code::new();
        for (i, name) in ["source", "keys", "enumerable", "pairs"].iter().enumerate() {
            c.name(i as u16, name);
        }
        c.constant(4, C::Undefined);
        c.constant(5, C::Number(0.0));
        c.constant(6, C::Number(1.0));
        c.constant(7, C::String(key("length").into()));
        c.call(8, 1, 4, &[0]);
        c.get(9, 8, 7);
        c.emit(I::Array {
            dst: 10,
            items: vec![],
        });
        c.constant(11, C::Number(0.0));
        c.constant(12, C::Number(0.0));
        let next = c.at();
        c.emit(I::Binary {
            dst: 13,
            op: B::Less,
            left: 11,
            right: 9,
        });
        let end = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });
        c.get(14, 8, 11);
        c.call(13, 2, 4, &[0, 14]);
        let skip = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });
        c.get(15, 0, 14);
        let flat = c.emit(I::JumpIfFalse {
            condition: 3,
            target: 0,
        });
        c.emit(I::Array {
            dst: 15,
            items: vec![Some(14), Some(15)],
        });
        c.patch(flat, c.at());
        c.emit(I::DefineDataProperty {
            object: 10,
            key: 12,
            value: 15,
        });
        c.add(12, 12, 6);
        c.patch(skip, c.at());
        c.add(11, 11, 6);
        c.emit(I::Jump { target: next });
        c.patch(end, c.at());
        c.emit(I::Return { value: 10 });
        self.save_helper(
            name.into(),
            vec![
                "source".into(),
                "keys".into(),
                "enumerable".into(),
                "pairs".into(),
            ],
            c.0,
            16,
        )
    }
    fn content_assign_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ObjectAssign]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code::new();
        for (i, name) in ["target", "sources", "keys", "enumerable", "check"]
            .iter()
            .enumerate()
        {
            c.name(i as u16, name);
        }
        c.constant(5, C::Undefined);
        c.constant(6, C::Null);
        c.constant(7, C::Number(0.0));
        c.constant(8, C::Number(1.0));
        c.constant(9, C::String(key("length").into()));
        c.get(10, 1, 9);
        c.constant(11, C::Number(0.0));
        let outer = c.at();
        c.emit(I::Binary {
            dst: 12,
            op: B::Less,
            left: 11,
            right: 10,
        });
        let end = c.emit(I::JumpIfFalse {
            condition: 12,
            target: 0,
        });
        c.get(13, 1, 11);
        c.emit(I::Binary {
            dst: 12,
            op: B::StrictNotEqual,
            left: 13,
            right: 6,
        });
        c.emit(I::Binary {
            dst: 18,
            op: B::StrictNotEqual,
            left: 13,
            right: 5,
        });
        c.emit(I::Binary {
            dst: 12,
            op: B::BitAnd,
            left: 12,
            right: 18,
        });
        let skip_source = c.emit(I::JumpIfFalse {
            condition: 12,
            target: 0,
        });
        c.call(14, 2, 5, &[13]);
        c.get(15, 14, 9);
        c.constant(16, C::Number(0.0));
        let inner = c.at();
        c.emit(I::Binary {
            dst: 12,
            op: B::Less,
            left: 16,
            right: 15,
        });
        let inner_end = c.emit(I::JumpIfFalse {
            condition: 12,
            target: 0,
        });
        c.get(17, 14, 16);
        c.call(12, 3, 5, &[13, 17]);
        let skip = c.emit(I::JumpIfFalse {
            condition: 12,
            target: 0,
        });
        c.get(18, 13, 17);
        c.call(12, 4, 5, &[0, 17]);
        c.emit(I::SetProperty {
            object: 0,
            key: 17,
            value: 18,
        });
        c.patch(skip, c.at());
        c.add(16, 16, 8);
        c.emit(I::Jump { target: inner });
        c.patch(inner_end, c.at());
        c.patch(skip_source, c.at());
        c.add(11, 11, 8);
        c.emit(I::Jump { target: outer });
        c.patch(end, c.at());
        c.emit(I::Return { value: 0 });
        self.save_helper(
            name.into(),
            vec![
                "target".into(),
                "sources".into(),
                "keys".into(),
                "enumerable".into(),
                "check".into(),
            ],
            c.0,
            19,
        )
    }
    fn content_pad_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[StringPad]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code::new();
        for (i, name) in [
            "text",
            "length",
            "padding",
            "start",
            "converter",
            "needed",
            "finish",
        ]
        .iter()
        .enumerate()
        {
            c.name(i as u16, name);
        }
        c.constant(7, C::Undefined);
        c.constant(8, C::String(key("string").into()));
        c.constant(9, C::String(key("number").into()));
        c.call(0, 4, 7, &[0, 8]);
        c.emit(I::PrimitiveToString { dst: 0, value: 0 });
        c.call(1, 4, 7, &[1, 9]);
        c.emit(I::Unary {
            dst: 1,
            op: JsUnaryOp::Plus,
            value: 1,
        });
        c.call(10, 5, 7, &[0, 1]);
        let done = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.emit(I::Binary {
            dst: 10,
            op: B::StrictNotEqual,
            left: 2,
            right: 7,
        });
        let default = c.emit(I::JumpIfFalse {
            condition: 10,
            target: 0,
        });
        c.call(2, 4, 7, &[2, 8]);
        c.emit(I::PrimitiveToString { dst: 2, value: 2 });
        let finish = c.emit(I::Jump { target: 0 });
        c.patch(default, c.at());
        c.constant(2, C::String(key(" ").into()));
        c.patch(finish, c.at());
        c.call(0, 6, 7, &[0, 1, 2, 3]);
        c.patch(done, c.at());
        c.emit(I::Return { value: 0 });
        self.save_helper(
            name.into(),
            [
                "text",
                "length",
                "padding",
                "start",
                "converter",
                "needed",
                "finish",
            ]
            .map(str::to_owned)
            .into(),
            c.0,
            11,
        )
    }
    fn content_pad(
        &mut self,
        text: JsValue,
        length: JsValue,
        padding: JsValue,
        start: bool,
    ) -> ResultValue {
        let text = self.coerce_units(&text)?;
        let length = content_length(self.number_value(&length)?);
        let padding = self.coerce_units(&padding)?;
        if length <= text.len() || padding.is_empty() {
            return Ok(JsValue::utf16(text));
        }
        self.content_output_admit(length)?;
        let count = length - text.len();
        let mut output = Vec::with_capacity(length);
        if !start {
            output.extend_from_slice(&text);
        }
        for index in 0..count {
            output.push(padding[index % padding.len()]);
        }
        if start {
            output.extend_from_slice(&text);
        }
        Ok(JsValue::utf16(output))
    }
    fn content_output_admit(&mut self, units: usize) -> Result<(), JsError> {
        let bytes = units
            .checked_mul(2)
            .ok_or_else(|| JsError::Resource("string output size overflow".into()))?;
        self.charge_category(units as u64, ChargeKind::String)?;
        self.charge_bytes(bytes.saturating_add(32))
    }
    fn content_replace_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[StringReplaceAll]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code::new();
        for (i, name) in [
            "text",
            "search",
            "replacement",
            "regex",
            "callback",
            "converter",
            "finish",
        ]
        .iter()
        .enumerate()
        {
            c.name(i as u16, name);
        }
        c.constant(7, C::Undefined);
        c.constant(8, C::String(key("string").into()));
        c.call(0, 5, 7, &[0, 8]);
        c.emit(I::PrimitiveToString { dst: 0, value: 0 });
        let plain = c.emit(I::JumpIfFalse {
            condition: 3,
            target: 0,
        });
        let skip_search = c.emit(I::Jump { target: 0 });
        c.patch(plain, c.at());
        c.call(1, 5, 7, &[1, 8]);
        c.emit(I::PrimitiveToString { dst: 1, value: 1 });
        c.patch(skip_search, c.at());
        let string = c.emit(I::JumpIfFalse {
            condition: 4,
            target: 0,
        });
        let skip_replacement = c.emit(I::Jump { target: 0 });
        c.patch(string, c.at());
        c.call(2, 5, 7, &[2, 8]);
        c.emit(I::PrimitiveToString { dst: 2, value: 2 });
        c.patch(skip_replacement, c.at());
        c.call(0, 6, 7, &[0, 1, 2]);
        c.emit(I::Return { value: 0 });
        self.save_helper(
            name.into(),
            [
                "text",
                "search",
                "replacement",
                "regex",
                "callback",
                "converter",
                "finish",
            ]
            .map(str::to_owned)
            .into(),
            c.0,
            9,
        )
    }
    fn content_validate_regex_dispatch(&self, pattern: &JsValue) -> Result<(), Fault> {
        let JsValue::Object(id) = pattern else {
            return Ok(());
        };
        // Guest receiver/replacement coercion may change exec or lastIndex, so
        // validate immediately before matching rather than at method entry.
        let exec = self.descriptor(*id, &pkey("exec"))?;
        if exec.is_none_or(|property| {
            property.accessor
                || !matches!(property.value,
            JsValue::Object(function) if self.get_object(function).is_ok_and(|object|
                matches!(&object.kind,ObjectKind::Builtin(name) if name=="RegExp.prototype.exec")))
        }) {
            return Err(JsException::type_error(
                "custom regexp exec in replaceAll is not supported",
            )
            .into());
        }
        if let Some(property) = self.descriptor(*id, &pkey("lastIndex"))? {
            if property.accessor {
                return Err(JsException::type_error(
                    "custom regexp lastIndex accessors in replaceAll are not supported",
                )
                .into());
            }
            if !property.writable {
                return Err(
                    JsException::type_error("regular expression lastIndex is read-only").into(),
                );
            }
        }
        Ok(())
    }
    fn content_matches(&mut self, pattern: &JsValue, text: &[u16]) -> Result<Vec<Match>, Fault> {
        if self.regex(pattern).is_some() {
            self.content_validate_regex_dispatch(pattern)?;
            return self.replacement_matches(pattern, text);
        }
        let pattern = self.coerce_units(pattern)?;
        let mut matches = Vec::new();
        let mut cursor = 0;
        while cursor <= text.len() {
            let Some(start) = self.find_units(text, &pattern, cursor, false)? else {
                break;
            };
            let end = start + pattern.len();
            self.charge(1)?;
            self.charge_bytes(96)?;
            matches.push(Match {
                start,
                end,
                captures: vec![Some((start, end))],
            });
            cursor = end.saturating_add(usize::from(pattern.is_empty()));
        }
        Ok(matches)
    }
    fn content_replace_text(
        &mut self,
        text: &[u16],
        matches: &[Match],
        regex: Option<&Regex>,
        replacement: &[u16],
    ) -> ResultValue {
        let mut output = Vec::new();
        let mut cursor = 0;
        for matched in matches {
            self.content_extend(&mut output, &text[cursor..matched.start])?;
            let mut i = 0;
            while i < replacement.len() {
                self.charge_category(1, ChargeKind::String)?;
                if replacement[i] == 36
                    && let Some(next) = replacement.get(i + 1)
                {
                    let slice = match *next {
                        36 => Some(&replacement[i..i + 1]),
                        38 => Some(&text[matched.start..matched.end]),
                        96 => Some(&text[..matched.start]),
                        39 => Some(&text[matched.end..]),
                        _ => None,
                    };
                    if *next == 60
                        && let Some((capture, consumed)) =
                            regexp_results::named_reference(regex, matched, replacement, i)
                    {
                        if let Some((a, b)) = capture {
                            self.content_extend(&mut output, &text[a..b])?;
                        }
                        i += consumed;
                        continue;
                    }
                    if let Some(slice) = slice {
                        self.content_extend(&mut output, slice)?;
                        i += 2;
                        continue;
                    }
                    if (48..=57).contains(next) {
                        let mut capture = usize::from(*next - 48);
                        let mut count = 2;
                        if let Some(digit) =
                            replacement.get(i + 2).filter(|d| (48..=57).contains(*d))
                        {
                            let double = capture * 10 + usize::from(*digit - 48);
                            if double > 0 && double < matched.captures.len() {
                                capture = double;
                                count = 3;
                            }
                        }
                        if capture > 0 && capture < matched.captures.len() {
                            if let Some((a, b)) = matched.captures[capture] {
                                self.content_extend(&mut output, &text[a..b])?;
                            }
                            i += count;
                            continue;
                        }
                    }
                }
                self.content_extend(&mut output, &replacement[i..i + 1])?;
                i += 1;
            }
            cursor = matched.end;
        }
        self.content_extend(&mut output, &text[cursor..])?;
        Ok(JsValue::utf16(output))
    }
    fn content_extend(&mut self, output: &mut Vec<u16>, slice: &[u16]) -> Result<(), JsError> {
        let length = output
            .len()
            .checked_add(slice.len())
            .ok_or_else(|| JsError::Resource("string output size overflow".into()))?;
        self.charge_category(slice.len() as u64, ChargeKind::String)?;
        if length > output.capacity() {
            let capacity = length.max(output.capacity().saturating_mul(2)).max(8);
            self.charge_bytes((capacity - output.capacity()).saturating_mul(2))?;
            output.reserve_exact(capacity - output.len());
        }
        output.extend_from_slice(slice);
        Ok(())
    }
    fn content_replace_callback(
        &mut self,
        text: Arc<[u16]>,
        matches: Vec<Match>,
        regex: Option<Regex>,
        callback: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let mut entries = Vec::new();
        let mut cursor = 0;
        for matched in matches {
            self.content_output_admit(matched.start - cursor)?;
            let prefix = JsValue::utf16(text[cursor..matched.start].to_vec());
            let groups = match &regex {
                Some(regex) => self.regex_groups(regex, &matched, |vm, _, (a, b)| {
                    vm.content_output_admit(b - a)?;
                    Ok(JsValue::utf16(text[a..b].to_vec()))
                })?,
                None => JsValue::Undefined,
            };
            let mut captures = Vec::new();
            for capture in matched.captures {
                captures.push(Some(if let Some((a, b)) = capture {
                    self.content_output_admit(b - a)?;
                    JsValue::utf16(text[a..b].to_vec())
                } else {
                    JsValue::Undefined
                }));
            }
            let captures = self.content_array(captures)?;
            let entry = self.content_array(vec![
                Some(prefix),
                Some(captures),
                Some(JsValue::Number(matched.start as f64)),
                Some(groups),
            ])?;
            entries.push(Some(entry));
            cursor = matched.end;
        }
        let entries = self.content_array(entries)?;
        self.content_output_admit(text.len() - cursor)?;
        let suffix = JsValue::utf16(text[cursor..].to_vec());
        let helper = self.content_callback_helper()?;
        let args = self.builtin("[[content.callbackArgs]]")?;
        let apply = self.builtin("Function.prototype.apply")?;
        let converter = self.primitive_function()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                callback,
                entries,
                suffix,
                JsValue::utf16(text),
                args,
                apply,
                converter,
            ],
            destination,
            false,
            host,
        )
    }
    fn content_callback_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ReplaceAllCallbacks]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code::new();
        for (i, name) in [
            "callback",
            "entries",
            "suffix",
            "text",
            "args",
            "apply",
            "converter",
        ]
        .iter()
        .enumerate()
        {
            c.name(i as u16, name);
        }
        c.constant(7, C::Undefined);
        c.constant(8, C::Number(0.0));
        c.constant(9, C::Number(1.0));
        c.constant(10, C::Number(2.0));
        c.constant(11, C::String(key("length").into()));
        c.constant(12, C::String(key("string").into()));
        c.constant(13, C::String(vec![].into()));
        c.constant(14, C::Number(0.0));
        c.get(15, 1, 11);
        let next = c.at();
        c.emit(I::Binary {
            dst: 16,
            op: B::Less,
            left: 14,
            right: 15,
        });
        let end = c.emit(I::JumpIfFalse {
            condition: 16,
            target: 0,
        });
        c.get(16, 1, 14);
        c.get(17, 16, 8);
        c.add(13, 13, 17);
        c.get(17, 16, 9);
        c.get(18, 16, 10);
        c.constant(19, C::Number(3.0));
        c.get(19, 16, 19);
        c.call(17, 4, 7, &[17, 18, 3, 19]);
        c.call(17, 5, 0, &[7, 17]);
        c.call(17, 6, 7, &[17, 12]);
        c.emit(I::PrimitiveToString { dst: 17, value: 17 });
        c.add(13, 13, 17);
        c.add(14, 14, 9);
        c.emit(I::Jump { target: next });
        c.patch(end, c.at());
        c.add(13, 13, 2);
        c.emit(I::Return { value: 13 });
        self.save_helper(
            name.into(),
            [
                "callback",
                "entries",
                "suffix",
                "text",
                "args",
                "apply",
                "converter",
            ]
            .map(str::to_owned)
            .into(),
            c.0,
            20,
        )
    }
}
fn content_length(value: f64) -> usize {
    if value.is_nan() || value <= 0.0 {
        0
    } else {
        value.trunc().min(9_007_199_254_740_991.0) as usize
    }
}
