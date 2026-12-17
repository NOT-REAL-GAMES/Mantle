//! CreateDynamicFunction uses ordinary yielding ToString in argument order.
//! Only the host compiler admits syntax; wrapper bytecode is never executed.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DynamicFunctionKind {
    Ordinary,
    Generator,
    Async,
    AsyncGenerator,
}

#[derive(Clone, Debug)]
pub(super) struct DynamicFunctionState {
    arguments: Vec<JsValue>,
    strings: Vec<Arc<[u16]>>,
    compiled: Option<(u32, u32)>,
    kind: DynamicFunctionKind,
}
impl DynamicFunctionState {
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        for value in &self.arguments {
            pending.value(value);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.arguments.capacity() * std::mem::size_of::<JsValue>()
            + self.arguments.iter().map(value_bytes).sum::<usize>()
            + self.strings.capacity() * std::mem::size_of::<Arc<[u16]>>()
            + self
                .strings
                .iter()
                .map(|text| text.len() * 2)
                .sum::<usize>()
    }
}

impl JsRuntime {
    pub(super) fn construct_dynamic_function(
        &mut self,
        arguments: Vec<JsValue>,
        new_target: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.construct_dynamic_goal(
            arguments,
            new_target,
            destination,
            DynamicFunctionKind::Ordinary,
            host,
        )
    }

    pub(super) fn construct_dynamic_generator_function(
        &mut self,
        arguments: Vec<JsValue>,
        new_target: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.construct_dynamic_goal(
            arguments,
            new_target,
            destination,
            DynamicFunctionKind::Generator,
            host,
        )
    }

    pub(super) fn construct_dynamic_async_function(
        &mut self,
        arguments: Vec<JsValue>,
        new_target: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.construct_dynamic_goal(
            arguments,
            new_target,
            destination,
            DynamicFunctionKind::Async,
            host,
        )
    }

    pub(super) fn construct_dynamic_async_generator_function(
        &mut self,
        arguments: Vec<JsValue>,
        new_target: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.construct_dynamic_goal(
            arguments,
            new_target,
            destination,
            DynamicFunctionKind::AsyncGenerator,
            host,
        )
    }

    fn construct_dynamic_goal(
        &mut self,
        mut arguments: Vec<JsValue>,
        new_target: JsValue,
        destination: Option<u16>,
        kind: DynamicFunctionKind,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        // Reserve before retaining converted strings. These small transient
        // reservations are conservatively reclaimed by the next collection.
        let count = arguments.len().max(1);
        self.charge_bytes(count * std::mem::size_of::<Arc<[u16]>>())?;
        let mut strings = Vec::new();
        strings.try_reserve_exact(count).map_err(|_| {
            JsError::Resource("Function constructor argument allocation failed".into())
        })?;
        if arguments.is_empty() {
            self.charge_bytes(std::mem::size_of::<JsValue>())?;
            arguments.push(JsValue::string(""));
        }
        let state = self.object(
            ObjectKind::DynamicFunction(Box::new(DynamicFunctionState {
                arguments,
                strings,
                compiled: None,
                kind,
            })),
            None,
        )?;
        let helper = self.dynamic_function_helper()?;
        let next = self.builtin("[[function.next]]")?;
        let store = self.builtin("[[function.store]]")?;
        let compile = self.builtin("[[function.compile]]")?;
        let finish = self.builtin("[[function.finish]]")?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![state, new_target, next, store, compile, finish],
            destination,
            false,
            host,
        )
    }

    pub(super) fn is_dynamic_function_builtin(name: &str) -> bool {
        matches!(
            name,
            "[[function.next]]"
                | "[[function.store]]"
                | "[[function.compile]]"
                | "[[function.finish]]"
        )
    }

    pub(super) fn call_dynamic_function_builtin(
        &mut self,
        name: &str,
        args: Vec<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(JsValue::Object(id)) = args.first() else {
            return Err(JsError::Internal("Function constructor state missing".into()).into());
        };
        let id = *id;
        let value = match name {
            "[[function.next]]" => {
                let state = self.dynamic_function_state(id)?;
                state
                    .arguments
                    .get(state.strings.len())
                    .cloned()
                    .ok_or_else(|| {
                        JsError::Internal("Function constructor conversion exhausted".into())
                    })?
            }
            "[[function.store]]" => {
                let Some(JsValue::String(text)) = args.get(1) else {
                    return Err(
                        JsError::Internal("Function argument was not converted".into()).into(),
                    );
                };
                self.charge_category(text.len() as u64, ChargeKind::String)?;
                self.charge_bytes(text.len() * 2)?;
                let ObjectKind::DynamicFunction(state) = &mut self.get_object_mut(id)?.kind else {
                    return Err(
                        JsError::Internal("invalid Function constructor state".into()).into(),
                    );
                };
                let index = state.strings.len();
                if index >= state.arguments.len() || index == state.strings.capacity() {
                    return Err(
                        JsError::Internal("invalid Function conversion count".into()).into(),
                    );
                }
                state.strings.push(text.clone());
                // The conversion has completed; remaining arguments stay GC roots.
                state.arguments[index] = JsValue::Undefined;
                JsValue::Boolean(state.strings.len() == state.arguments.len())
            }
            "[[function.compile]]" => {
                // No guest code or collection runs during the compiler callback.
                // Move the private state out temporarily instead of cloning all
                // source buffers. The host borrows them only for this call.
                let kind =
                    std::mem::replace(&mut self.get_object_mut(id)?.kind, ObjectKind::Ordinary);
                let ObjectKind::DynamicFunction(mut state) = kind else {
                    return Err(
                        JsError::Internal("invalid Function constructor state".into()).into(),
                    );
                };
                let result = (|| {
                    if state.compiled.is_some() || state.strings.len() != state.arguments.len() {
                        return Err(
                            JsError::Internal("unfinished Function conversion".into()).into()
                        );
                    }
                    let (body, parameters) = state.strings.split_last().ok_or_else(|| {
                        JsError::Internal("Function constructor body missing".into())
                    })?;
                    let result = match state.kind {
                        DynamicFunctionKind::Ordinary => {
                            host.compile_function(parameters, body, "<Function>")
                        }
                        DynamicFunctionKind::Generator => {
                            host.compile_generator_function(parameters, body, "<GeneratorFunction>")
                        }
                        DynamicFunctionKind::Async => {
                            host.compile_async_function(parameters, body, "<AsyncFunction>")
                        }
                        DynamicFunctionKind::AsyncGenerator => host
                            .compile_async_generator_function(
                                parameters,
                                body,
                                "<AsyncGeneratorFunction>",
                            ),
                    };
                    let compiled = self.finish_host(host, result)?;
                    let function = compiled.function;
                    if compiled
                        .program
                        .functions
                        .get(function as usize)
                        .is_none_or(|f| {
                            f.arrow
                                || f.generator
                                    != matches!(
                                        state.kind,
                                        DynamicFunctionKind::Generator
                                            | DynamicFunctionKind::AsyncGenerator
                                    )
                                || f.async_function
                                    != matches!(
                                        state.kind,
                                        DynamicFunctionKind::Async
                                            | DynamicFunctionKind::AsyncGenerator
                                    )
                        })
                        || function == compiled.program.entry
                    {
                        return Err(
                            JsError::Internal("invalid dynamic function target".into()).into()
                        );
                    }
                    let program = self.add_program(compiled.program)?;
                    state.compiled = Some((program, function));
                    state.arguments.clear();
                    state.strings.clear();
                    Ok::<_, Fault>(())
                })();
                self.get_object_mut(id)?.kind = ObjectKind::DynamicFunction(state);
                result?;
                JsValue::Undefined
            }
            "[[function.finish]]" => {
                let (program, function) =
                    self.dynamic_function_state(id)?.compiled.ok_or_else(|| {
                        JsError::Internal("Function constructor was not compiled".into())
                    })?;
                let prototype = match args.get(1) {
                    Some(JsValue::Object(id)) => *id,
                    Some(JsValue::HostObject(_) | JsValue::HostFunction(_)) => {
                        return Err(JsException::unsupported(
                            "native Function prototype is unsupported",
                        )
                        .into());
                    }
                    _ => {
                        let fallback = match self.dynamic_function_state(id)?.kind {
                            DynamicFunctionKind::Ordinary => self.function_prototype,
                            DynamicFunctionKind::Generator => self.generator_function_prototype,
                            DynamicFunctionKind::Async => self.async_function_prototype,
                            DynamicFunctionKind::AsyncGenerator => {
                                self.async_generator_function_prototype
                            }
                        };
                        let target = args.get(2).cloned().unwrap_or(JsValue::Undefined);
                        self.fallback_prototype(&target, fallback)?
                    }
                };
                // The name is metadata, not a named-expression self binding.
                let value = self.closure(program, function, self.global_env)?;
                let JsValue::Object(function_id) = value else {
                    unreachable!()
                };
                let object = self.get_object_mut(function_id)?;
                object.prototype = Some(prototype);
                for property in &mut object.properties {
                    if property.key == key("name") || property.key == key("length") {
                        property.writable = false;
                        property.configurable = true;
                    } else if property.key == key("prototype") {
                        property.configurable = false;
                    }
                }
                value
            }
            _ => {
                return Err(JsError::Internal("unknown Function constructor helper".into()).into());
            }
        };
        Ok(InvocationResult::Value(value))
    }

    fn dynamic_function_state(&self, id: u64) -> Result<&DynamicFunctionState, JsError> {
        match &self.get_object(id)?.kind {
            ObjectKind::DynamicFunction(state) => Ok(state),
            _ => Err(JsError::Internal(
                "invalid Function constructor state".into(),
            )),
        }
    }

    fn dynamic_function_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[CreateDynamicFunction]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        use JsInstruction as I;
        let params = ["state", "newTarget", "next", "store", "compile", "finish"];
        let mut code: Vec<_> = params
            .iter()
            .enumerate()
            .map(|(index, name)| I::GetName {
                dst: index as u16,
                name: (*name).into(),
            })
            .collect();
        code.push(I::Constant {
            dst: 6,
            value: JsConstant::Undefined,
        });
        let next = code.len();
        code.extend([
            I::Call {
                dst: 7,
                callee: 2,
                this: 6,
                args: vec![0],
            },
            I::ToString { dst: 7, value: 7 },
            I::Call {
                dst: 8,
                callee: 3,
                this: 6,
                args: vec![0, 7],
            },
            I::JumpIfFalse {
                condition: 8,
                target: next,
            },
            I::Call {
                dst: 7,
                callee: 4,
                this: 6,
                args: vec![0],
            },
            I::Constant {
                dst: 9,
                value: JsConstant::String(key("prototype").into()),
            },
            // GetPrototypeFromConstructor follows all conversion and parsing.
            I::GetProperty {
                dst: 8,
                object: 1,
                key: 9,
            },
            I::Call {
                dst: 7,
                callee: 5,
                this: 6,
                args: vec![0, 8, 1],
            },
            I::Return { value: 7 },
        ]);
        self.save_helper(name.into(), params.map(str::to_owned).into(), code, 10)
    }
}
