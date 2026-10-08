//! Ordinary class and super semantics. Every guest body still executes in the
//! VM's explicit frame stack; constructor completion never recursively runs it.
use super::*;

impl JsRuntime {
    pub(super) fn current_this(&self) -> ResultValue {
        let context = self.frames.last().expect("executing frame").context;
        match self.heap.get(&context) {
            Some(HeapEntry::FunctionContext {
                this: Some(value), ..
            }) => Ok(value.clone()),
            Some(HeapEntry::FunctionContext { this: None, .. }) => Err(JsException::new(
                "ReferenceError",
                "this is uninitialized before super()",
            )
            .into()),
            _ => Err(JsError::Internal("missing function context".into()).into()),
        }
    }
    fn class_data(
        &mut self,
        object: u64,
        name: impl Into<Key>,
        value: JsValue,
        writable: bool,
        configurable: bool,
    ) -> Result<(), JsError> {
        let name = name.into();
        self.own_set(object, name.clone(), value)?;
        let property = self
            .get_object_mut(object)?
            .properties
            .iter_mut()
            .find(|p| p.key == name)
            .expect("defined class property");
        property.writable = writable;
        property.enumerable = false;
        property.configurable = configurable;
        Ok(())
    }
    pub(super) fn create_class(
        &mut self,
        constructor: u32,
        name: &str,
        superclass: Option<JsValue>,
        host: &mut impl JsHost,
    ) -> ResultValue {
        let derived = superclass.is_some();
        let (constructor_parent, instance_parent) = match superclass {
            None => (Some(self.function_prototype), Some(self.object_prototype)),
            Some(JsValue::Null) => (Some(self.function_prototype), None),
            Some(JsValue::Object(id)) => {
                self.require_class_constructor(JsValue::Object(id))?;
                let prototype = self.get(&JsValue::Object(id), &pkey("prototype"), host)?;
                let prototype = match prototype {
                    JsValue::Object(id) => Some(id),
                    JsValue::Null => None,
                    _ => {
                        return Err(JsException::type_error(
                            "superclass prototype is not an object or null",
                        )
                        .into());
                    }
                };
                (Some(id), prototype)
            }
            Some(JsValue::HostFunction(_)) => {
                return Err(JsException::type_error(
                    "subclassing native constructors is not implemented",
                )
                .into());
            }
            Some(_) => {
                return Err(
                    JsException::type_error("class extends value is not a constructor").into(),
                );
            }
        };
        let frame = self.frames.last().expect("frame");
        let (program, environment) = (frame.program, frame.environment);
        let value = self.closure(program, constructor, environment)?;
        let JsValue::Object(id) = value else {
            unreachable!()
        };
        let prototype = self.object(ObjectKind::Ordinary, instance_parent)?;
        let JsValue::Object(prototype_id) = prototype else {
            unreachable!()
        };
        let object = self.get_object_mut(id)?;
        object.prototype = constructor_parent;
        let ObjectKind::Function {
            home_object,
            class_derived,
            constructible,
            ..
        } = &mut object.kind
        else {
            unreachable!()
        };
        *home_object = Some(prototype_id);
        *class_derived = Some(derived);
        *constructible = true;
        self.class_data(id, key("prototype"), prototype.clone(), false, false)?;
        self.class_data(prototype_id, key("constructor"), value.clone(), true, true)?;
        self.class_data(id, key("name"), JsValue::string(name), false, true)?;
        let length = self.programs[program as usize].functions[constructor as usize]
            .params
            .len();
        self.class_data(
            id,
            key("length"),
            JsValue::Number(length as f64),
            false,
            true,
        )?;
        Ok(value)
    }
    pub(super) fn class_method(
        &mut self,
        class: JsValue,
        name: JsValue,
        function: u32,
        kind: JsClassMethodKind,
        is_static: bool,
    ) -> Result<(), Fault> {
        let JsValue::Object(class) = class else {
            return Err(JsError::Verification("class method target is not object".into()).into());
        };
        if !matches!(
            self.get_object(class)?.kind,
            ObjectKind::Function {
                class_derived: Some(_),
                ..
            }
        ) {
            return Err(JsError::Verification("class method target is not a class".into()).into());
        }
        let target = if is_static {
            class
        } else {
            let Some(property) = self.descriptor(class, &pkey("prototype"))? else {
                return Err(JsError::Verification("class prototype is missing".into()).into());
            };
            let JsValue::Object(id) = property.value else {
                return Err(JsError::Verification("class prototype is invalid".into()).into());
            };
            id
        };
        let name = self.coerce_property_key(&name)?;
        if is_static && name == key("prototype") {
            return Err(
                JsException::type_error("static class member cannot redefine prototype").into(),
            );
        }
        let frame = self.frames.last().expect("frame");
        let (program, environment) = (frame.program, frame.environment);
        let method = self.closure(program, function, environment)?;
        let JsValue::Object(id) = method else {
            unreachable!()
        };
        let object = self.get_object_mut(id)?;
        let ObjectKind::Function {
            home_object,
            constructible,
            ..
        } = &mut object.kind
        else {
            unreachable!()
        };
        *home_object = Some(target);
        *constructible = false;
        object.properties.retain(|p| p.key != key("prototype"));
        let mut method_name = match kind {
            JsClassMethodKind::Method => vec![],
            JsClassMethodKind::Getter => key("get "),
            JsClassMethodKind::Setter => key("set "),
        };
        match &name {
            Key::String(text) => method_name.extend(text),
            Key::Symbol(symbol) => {
                if let Some(description) = symbol.description() {
                    method_name.push(u16::from(b'['));
                    method_name.extend(description);
                    method_name.push(u16::from(b']'));
                }
            }
        }
        self.class_data(id, key("name"), JsValue::utf16(method_name), false, true)?;
        let length = self.programs[program as usize].functions[function as usize]
            .params
            .len();
        self.class_data(
            id,
            key("length"),
            JsValue::Number(length as f64),
            false,
            true,
        )?;
        match kind {
            JsClassMethodKind::Method => {
                self.literal_data(target, name, method, false)?;
            }
            JsClassMethodKind::Getter | JsClassMethodKind::Setter => {
                self.define_accessor(
                    target,
                    name.clone(),
                    (kind == JsClassMethodKind::Getter).then(|| method.clone()),
                    (kind == JsClassMethodKind::Setter).then_some(method),
                )?;
                self.get_object_mut(target)?
                    .properties
                    .iter_mut()
                    .find(|p| p.key == name)
                    .expect("accessor")
                    .enumerable = false;
            }
        }
        Ok(())
    }
    pub(super) fn invoke_guest(
        &mut self,
        id: u64,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        new_target: Option<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let ObjectKind::Function {
            program,
            function,
            environment,
            lexical_context,
            home_object,
            constructible,
            class_derived,
        } = self.get_object(id)?.kind.clone()
        else {
            unreachable!()
        };
        let construct = new_target.is_some();
        if construct && !constructible {
            return Err(JsException::type_error("function is not a constructor").into());
        }
        if !construct && class_derived.is_some() {
            return Err(JsException::type_error("class constructor requires new").into());
        }
        let this = if let Some(context) = lexical_context {
            match self.heap.get(&context) {
                Some(HeapEntry::FunctionContext { this, .. }) => {
                    this.clone().unwrap_or(JsValue::Undefined)
                }
                _ => return Err(JsError::Internal("stale lexical function context".into()).into()),
            }
        } else {
            this
        };
        let (this, constructed) = if construct && class_derived != Some(true) {
            let prototype = self.get(
                new_target.as_ref().expect("new target"),
                &pkey("prototype"),
                host,
            )?;
            let prototype = if let JsValue::Object(id) = prototype {
                id
            } else {
                self.object_prototype
            };
            let object = self.object(ObjectKind::Ordinary, Some(prototype))?;
            (object.clone(), Some(object))
        } else if class_derived == Some(true) {
            (JsValue::Undefined, None)
        } else {
            (this, None)
        };
        self.push_frame(
            program,
            function,
            environment,
            this,
            args,
            destination,
            constructed,
            if lexical_context.is_some() {
                FrameKind::Arrow
            } else {
                FrameKind::Function
            },
        )?;
        let frame = self.frames.last_mut().expect("new frame");
        frame.class_derived = class_derived;
        if let Some(context) = lexical_context {
            frame.context = context;
        } else {
            let context = frame.context;
            let Some(HeapEntry::FunctionContext {
                this,
                new_target: target,
                function,
                home_object: home,
            }) = self.heap.get_mut(&context)
            else {
                unreachable!()
            };
            if class_derived == Some(true) {
                *this = None;
            }
            *target = new_target.unwrap_or(JsValue::Undefined);
            *function = Some(id);
            *home = home_object;
        }
        if !self.programs[program as usize].functions[function as usize].strict
            && let Some(arguments) = self.frames.last().and_then(|frame| frame.arguments)
        {
            self.hidden(arguments, "callee", JsValue::Object(id))?;
        }
        Ok(InvocationResult::Frame)
    }
    pub(super) fn super_base(&self) -> Result<(JsValue, JsValue), Fault> {
        let receiver = self.current_this()?;
        let context = self.frames.last().expect("frame").context;
        let Some(HeapEntry::FunctionContext {
            home_object: Some(home),
            ..
        }) = self.heap.get(&context)
        else {
            return Err(JsException::new("ReferenceError", "super has no home object").into());
        };
        let base = self
            .get_object(*home)?
            .prototype
            .map_or(JsValue::Null, JsValue::Object);
        Ok((base, receiver))
    }
    pub(super) fn super_get(
        &mut self,
        destination: u16,
        base: JsValue,
        receiver: JsValue,
        name: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let name = self.coerce_property_key(&name)?;
        if let Some(getter) = self.accessor(&base, &name, true)? {
            if let InvocationResult::Value(value) =
                self.invoke(getter, receiver, Vec::new(), Some(destination), false, host)?
            {
                self.put(destination, value)?;
            }
        } else {
            let value = self.get(&base, &name, host)?;
            self.put(destination, value)?;
        }
        Ok(())
    }
    pub(super) fn super_set(
        &mut self,
        base: JsValue,
        receiver: JsValue,
        name: JsValue,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let name = self.coerce_property_key(&name)?;
        let JsValue::Object(base) = base else {
            return Err(JsException::type_error("super prototype is null").into());
        };
        if let Some((_, index)) = self.typed_numeric(&JsValue::Object(base), &name)?
            && receiver == JsValue::Object(base)
        {
            self.typed_set_call(base, index, value, None, host)?;
            return Ok(());
        }
        if self.typed_set_ignored(base, &name)? {
            return Ok(());
        }
        if let Some(property) = self.descriptor(base, &name)? {
            if property.accessor {
                let Some(setter) = property.setter else {
                    return Err(JsException::type_error("super property has no setter").into());
                };
                self.invoke(setter, receiver, vec![value], None, false, host)?;
                return Ok(());
            }
            if !property.writable {
                return Err(JsException::type_error("super property is not writable").into());
            }
        }
        match receiver {
            JsValue::Object(id) => {
                if let Some(result) =
                    self.typed_create_data(JsValue::Object(id), &name, value.clone(), None, host)?
                {
                    let _ = result;
                    return Ok(());
                }
                if let Some(property) = self
                    .get_object(id)?
                    .properties
                    .iter()
                    .find(|p| p.key == name)
                    && (property.accessor || !property.writable)
                {
                    return Err(JsException::type_error(
                        "super receiver property is not writable data",
                    )
                    .into());
                }
                let object = self.get_object(id)?;
                let array_length =
                    matches!(object.kind, ObjectKind::Array(_)) && name == key("length");
                if !object.extensible
                    && !array_length
                    && !object.properties.iter().any(|p| p.key == name)
                {
                    return Err(JsException::type_error("super receiver is not extensible").into());
                }
                self.super_define_data(id, name, value)?;
            }
            JsValue::HostObject(id) => {
                let result = host.set_key(id, &name, value);
                self.finish_host(host, result)?;
            }
            _ => return Err(JsException::type_error("super receiver is not an object").into()),
        }
        Ok(())
    }
    /// OrdinarySetWithOwnDescriptor writes through the receiver's own property
    /// semantics, without consulting the receiver's unrelated prototype chain.
    fn super_define_data(&mut self, id: u64, name: Key, value: JsValue) -> Result<(), Fault> {
        let object = self.get_object(id)?;
        if let ObjectKind::Boxed(JsValue::String(text)) = &object.kind
            && (name == key("length")
                || property_index(&name).is_some_and(|index| (index as usize) < text.len()))
        {
            return Err(JsException::type_error("string receiver property is read-only").into());
        }
        if matches!(object.kind, ObjectKind::Array(_)) && name == key("length") {
            return self.array_assign_length(id, &value, true);
        }
        self.array_index_writable(id, &name, true)?;
        let object = self.get_object(id)?;
        let mapping = if let ObjectKind::Arguments {
            environment,
            mapped,
        } = &object.kind
        {
            property_index(&name)
                .and_then(|index| mapped.get(&index))
                .map(|binding| (*environment, binding.clone()))
        } else {
            None
        };
        if let Some((environment, binding)) = mapping {
            self.set_name(environment, binding, value.clone())?;
        }
        self.own_set(id, name, value)?;
        Ok(())
    }
    pub(super) fn bind_super_this(
        &mut self,
        context: u64,
        value: JsValue,
    ) -> Result<(), JsException> {
        let Some(HeapEntry::FunctionContext { this, .. }) = self.heap.get_mut(&context) else {
            return Err(JsException::type_error(
                "missing derived constructor context",
            ));
        };
        if this.is_some() {
            return Err(JsException::new(
                "ReferenceError",
                "super() initialized this more than once",
            ));
        }
        *this = Some(value);
        Ok(())
    }
    pub(super) fn super_constructor(&self) -> ResultValue {
        let context = self.frames.last().expect("frame").context;
        let Some(HeapEntry::FunctionContext {
            function: Some(function),
            ..
        }) = self.heap.get(&context)
        else {
            return Err(
                JsException::new("ReferenceError", "super() is outside a constructor").into(),
            );
        };
        if !matches!(
            self.get_object(*function)?.kind,
            ObjectKind::Function {
                class_derived: Some(true),
                ..
            }
        ) {
            return Err(JsException::new(
                "ReferenceError",
                "super() is outside a derived constructor",
            )
            .into());
        }
        Ok(self
            .get_object(*function)?
            .prototype
            .map_or(JsValue::Null, JsValue::Object))
    }
    fn require_class_constructor(&mut self, mut candidate: JsValue) -> Result<(), Fault> {
        for _ in 0..128 {
            self.charge(1)?;
            let JsValue::Object(id) = candidate else {
                return Err(JsException::type_error(
                    "class superclass is not a supported constructor",
                )
                .into());
            };
            match &self.get_object(id)?.kind {
                ObjectKind::Function {
                    constructible: true,
                    ..
                } => return Ok(()),
                ObjectKind::Bound { target, .. } => candidate = target.clone(),
                // Function and Array preserve newTarget and return their exotic
                // result through the normal super continuation. Symbol's
                // [[Construct]] always throws, as required by its intrinsic.
                ObjectKind::Builtin(name)
                    if matches!(
                        name.as_str(),
                        "Function" | "Symbol" | "Array" | "ArrayBuffer" | "DataView" | "TypedArray"
                    ) || typed_arrays::Element::from_name(name).is_some() =>
                {
                    return Ok(());
                }
                ObjectKind::Builtin(_) => {
                    return Err(JsException::type_error(
                        "subclassing intrinsic constructors is not implemented",
                    )
                    .into());
                }
                _ => {
                    return Err(
                        JsException::type_error("class superclass is not a constructor").into(),
                    );
                }
            }
        }
        Err(JsError::Resource("bound constructor depth exceeded".into()).into())
    }
    pub(super) fn super_call(
        &mut self,
        destination: u16,
        constructor: JsValue,
        args: Vec<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let context = self.frames.last().expect("frame").context;
        let Some(HeapEntry::FunctionContext { new_target, .. }) = self.heap.get(&context) else {
            return Err(JsError::Internal("missing constructor context".into()).into());
        };
        let new_target = new_target.clone();
        self.require_class_constructor(constructor.clone())?;
        match self.invoke_target(
            constructor,
            JsValue::Undefined,
            args,
            Some(destination),
            Some(new_target),
            host,
        )? {
            InvocationResult::Frame => {
                self.frames.last_mut().expect("super frame").super_return = Some(context)
            }
            InvocationResult::Value(value) => {
                self.bind_super_this(context, value.clone())?;
                self.put(destination, value)?;
            }
        }
        Ok(())
    }
}
