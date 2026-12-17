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
        self.create_class_parts(
            constructor,
            name,
            derived,
            constructor_parent,
            instance_parent,
        )
    }
    pub(super) fn validate_class_heritage(&mut self, superclass: JsValue) -> Result<(), Fault> {
        if matches!(superclass, JsValue::Null) {
            Ok(())
        } else {
            self.require_class_constructor(superclass)
        }
    }
    pub(super) fn create_class_with_prototype(
        &mut self,
        constructor: u32,
        name: &str,
        superclass: JsValue,
        prototype: JsValue,
    ) -> ResultValue {
        self.validate_class_heritage(superclass.clone())?;
        let constructor_parent = match superclass {
            JsValue::Object(id) => Some(id),
            JsValue::Null => Some(self.function_prototype),
            _ => {
                return Err(
                    JsException::unsupported("native class heritage is unavailable").into(),
                );
            }
        };
        let instance_parent = match prototype {
            JsValue::Object(id) => {
                self.get_object(id)?;
                Some(id)
            }
            JsValue::Null => None,
            JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                return Err(
                    JsException::unsupported("native prototype chains are unavailable").into(),
                );
            }
            _ => {
                return Err(JsException::type_error(
                    "superclass prototype is not an object or null",
                )
                .into());
            }
        };
        self.create_class_parts(constructor, name, true, constructor_parent, instance_parent)
    }
    fn create_class_parts(
        &mut self,
        constructor: u32,
        name: &str,
        derived: bool,
        constructor_parent: Option<u64>,
        instance_parent: Option<u64>,
    ) -> ResultValue {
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
        let length =
            self.programs[program as usize].functions[constructor as usize].expected_length();
        self.class_data(
            id,
            key("length"),
            JsValue::Number(length as f64),
            false,
            true,
        )?;
        Ok(value)
    }
    pub(super) fn make_method(&mut self, function: JsValue, home: JsValue) -> Result<(), Fault> {
        let (JsValue::Object(function), JsValue::Object(home)) = (function, home) else {
            return Err(
                JsError::Verification("method metadata requires local objects".into()).into(),
            );
        };
        self.get_object(home)?;
        let object = self.get_object(function)?;
        let ObjectKind::Function {
            program,
            function: definition,
            class_derived: None,
            ..
        } = object.kind
        else {
            return Err(JsError::Verification(
                "method metadata requires an ordinary closure".into(),
            )
            .into());
        };
        if self.programs[program as usize].functions[definition as usize].arrow {
            return Err(
                JsError::Verification("an arrow cannot be made into a method".into()).into(),
            );
        }
        let generator = self.programs[program as usize].functions[definition as usize].generator;
        // The intrinsic transition cannot invoke guest property behavior. Its
        // scan compares at most these three bounded metadata keys per property.
        self.charge(
            (object.properties.len() as u64)
                .saturating_mul(25)
                .saturating_add(1),
        )?;
        let object = self.get_object_mut(function)?;
        let ObjectKind::Function {
            home_object,
            constructible,
            ..
        } = &mut object.kind
        else {
            unreachable!("validated method closure")
        };
        *home_object = Some(home);
        *constructible = false;
        const PROTOTYPE: &[u16] = &[112, 114, 111, 116, 111, 116, 121, 112, 101];
        const CALLER: &[u16] = &[99, 97, 108, 108, 101, 114];
        const ARGUMENTS: &[u16] = &[97, 114, 103, 117, 109, 101, 110, 116, 115];
        object.properties.retain(|property| {
            let name = property.key.as_string();
            (generator || name != Some(PROTOTYPE))
                && name != Some(CALLER)
                && name != Some(ARGUMENTS)
        });
        Ok(())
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
        self.make_method(method.clone(), JsValue::Object(target))?;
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
        let length = self.programs[program as usize].functions[function as usize].expected_length();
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
        if new_target.is_none()
            && let ObjectKind::Function {
                program, function, ..
            } = self.get_object(id)?.kind
            && self.programs[program as usize].functions[function as usize].async_function
            && !self.programs[program as usize].functions[function as usize].generator
        {
            return self.invoke_async(id, this, args, destination, host);
        }
        if let Some(target) = new_target.as_ref()
            && matches!(
                self.get_object(id)?.kind,
                ObjectKind::Function {
                    constructible: true,
                    class_derived: None | Some(false),
                    ..
                }
            )
        {
            return self.prepare_guest_constructor(id, args, target.clone(), destination, host);
        }
        self.invoke_guest_prepared(id, this, args, destination, new_target, None, host)
    }

    #[allow(clippy::too_many_arguments)] // Constructor continuation preserves the original invocation fields.
    pub(super) fn invoke_guest_prepared(
        &mut self,
        id: u64,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        new_target: Option<JsValue>,
        prepared_this: Option<JsValue>,
        _host: &mut impl JsHost,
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
            let object = prepared_this.ok_or_else(|| {
                JsError::Verification("base constructor requires prepared this".into())
            })?;
            if !is_object(&object) {
                return Err(JsError::Verification(
                    "prepared constructor this is not an object".into(),
                )
                .into());
            }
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
            let initializer = self
                .get_object(id)?
                .class_data
                .as_ref()
                .is_some_and(|data| data.is_initializer());
            let Some(HeapEntry::FunctionContext {
                this,
                new_target: target,
                function,
                home_object: home,
                class_initializer,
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
            *class_initializer = initializer;
        }
        if !self.programs[program as usize].functions[function as usize].strict
            && self.programs[program as usize].functions[function as usize]
                .parameter_plan
                .is_none()
            && let Some(arguments) = self.frames.last().and_then(|frame| frame.arguments)
        {
            self.hidden(arguments, "callee", JsValue::Object(id))?;
        }
        if construct && class_derived == Some(false) {
            let frame = self.frames.last().expect("constructor frame");
            let context = frame.context;
            let receiver = self.current_this()?;
            self.mark_instance_initialization(context, &receiver)?;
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
        if let InvocationResult::Value(value) =
            self.receiver_get_property(base, receiver, name, Some(destination), host)?
        {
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
        let frame = self.frames.last().expect("frame");
        let strict =
            self.programs[frame.program as usize].functions[frame.function as usize].strict;
        self.receiver_set(base, receiver, name, value, strict, host)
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
                ObjectKind::Proxy(data) if data.constructor => return Ok(()),
                // Intrinsic construction preserves newTarget through the same
                // continuation used by Reflect.construct. Symbol and abstract
                // TypedArray have [[Construct]] methods that always throw.
                ObjectKind::Builtin(name) if builtin_metadata::is_constructor(name) => {
                    return Ok(());
                }
                ObjectKind::Builtin(_) => {
                    return Err(
                        JsException::type_error("class superclass is not a constructor").into(),
                    );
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
                self.mark_instance_initialization(context, &value)?;
                self.put(destination, value)?;
            }
        }
        Ok(())
    }
}
