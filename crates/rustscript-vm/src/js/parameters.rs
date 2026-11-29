//! Non-simple parameter initialization owns its original argument List until
//! the body transition. Guest defaults/destructuring run in authored bytecode.
use super::*;

const REST_CHUNK: usize = 256;

#[derive(Clone, Debug)]
struct RestState {
    start: usize,
    next: usize,
    target: u64,
    destination: u16,
    admission: usize,
    debt: usize,
    collection: u64,
}
#[derive(Clone, Debug)]
pub(super) struct ParameterState {
    pub(super) environment: u64,
    pub(super) list: u64,
    rest: Option<RestState>,
}
impl ParameterState {
    pub(super) fn new(environment: u64, list: u64) -> Self {
        Self {
            environment,
            list,
            rest: None,
        }
    }
    pub(super) fn trace(&self, pending: &mut GcTrace) {
        pending.extend([self.environment, self.list]);
        if let Some(rest) = &self.rest {
            pending.push(rest.target);
        }
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid parameter initialization state".into())
}
fn exhausted() -> JsError {
    JsError::Resource("parameter storage exhausted".into())
}
impl JsRuntime {
    fn release_parameter_admission(&mut self, bytes: usize) -> Result<(), JsError> {
        self.stats.owned_heap_bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(bytes)
            .ok_or_else(invalid)?;
        self.bytes_since_collection = self
            .bytes_since_collection
            .checked_sub(bytes)
            .ok_or_else(invalid)?;
        Ok(())
    }
    pub(super) fn new_parameter_state(
        &mut self,
        environment: u64,
        args: Vec<JsValue>,
    ) -> Result<Box<ParameterState>, JsError> {
        let bytes = std::mem::size_of::<ParameterState>();
        self.stats
            .owned_heap_bytes
            .checked_add(bytes)
            .ok_or_else(exhausted)?;
        self.bytes_since_collection
            .checked_add(bytes)
            .ok_or_else(exhausted)?;
        if let Err(error) = self.charge_bytes(bytes) {
            self.release_parameter_admission(bytes)?;
            return Err(error);
        }
        let result = self.parameter_arguments_adopt(args);
        match result {
            Ok(JsValue::Object(list)) => Ok(Box::new(ParameterState::new(environment, list))),
            Ok(_) => {
                self.release_parameter_admission(bytes)?;
                Err(invalid())
            }
            Err(error) => {
                self.release_parameter_admission(bytes)?;
                Err(error)
            }
        }
    }
    pub(super) fn declare_parameters(
        &mut self,
        environment: u64,
        names: &[String],
    ) -> Result<(), Fault> {
        for name in names {
            let count = match self.heap.get(&environment) {
                Some(HeapEntry::Environment { bindings, .. }) => bindings.len(),
                _ => return Err(invalid().into()),
            };
            // Account bounded BTreeMap comparisons for lookup plus insertion.
            self.charge(
                (1 + name.len() as u64)
                    .saturating_mul(24 * (1 + u64::from(count.checked_ilog2().unwrap_or(0)))),
            )?;
            self.charge_bytes(name.len() + 96)?;
            let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get_mut(&environment)
            else {
                return Err(invalid().into());
            };
            if bindings.contains_key(name) {
                return Err(invalid().into());
            }
            // Parameters are mutable TDZ cells, not lexical declarations. An
            // intervening parameter environment still blocks eval var names.
            bindings.insert(
                name.clone(),
                Binding {
                    value: None,
                    mutable: true,
                    lexical: false,
                    deletable: false,
                    alias: None,
                },
            );
        }
        Ok(())
    }
    fn parameter_state(&self) -> Result<&ParameterState, JsError> {
        self.frames
            .last()
            .and_then(|frame| frame.parameters.as_deref())
            .ok_or_else(invalid)
    }
    pub(super) fn parameter_argument(&mut self, dst: u16, index: u32) -> Result<(), JsError> {
        let list = JsValue::Object(self.parameter_state()?.list);
        let index = usize::try_from(index).map_err(|_| invalid())?;
        let length = self.arguments_length(&list)?;
        if index >= length {
            return self.put(dst, JsValue::Undefined);
        }
        let value = self.arguments_value_ref(&list, index)?;
        let work = match value {
            JsValue::HostFunction(name) => name.len() as u64 + 1,
            _ => 1,
        };
        let bytes = value_bytes(value).saturating_sub(std::mem::size_of::<JsValue>());
        self.charge(work)?;
        self.charge_bytes(bytes)?;
        let value = self.arguments_value_ref(&list, index)?.clone();
        self.frames.last_mut().ok_or_else(invalid)?.registers[usize::from(dst)] = value;
        Ok(())
    }
    pub(super) fn parameter_rest(&mut self, dst: u16, start: u32) -> Result<(), JsError> {
        let start = usize::try_from(start).map_err(|_| invalid())?;
        let list = JsValue::Object(self.parameter_state()?.list);
        let length = self.arguments_length(&list)?;
        if self.parameter_state()?.rest.is_none() {
            let before = self.stats.owned_heap_bytes;
            let allocation = self.object(ObjectKind::Array(0), Some(self.array_prototype));
            let target = match allocation {
                Ok(JsValue::Object(target)) => target,
                Ok(_) => return Err(invalid()),
                Err(error) => {
                    self.release_parameter_admission(
                        self.stats
                            .owned_heap_bytes
                            .checked_sub(before)
                            .ok_or_else(invalid)?,
                    )?;
                    return Err(error);
                }
            };
            let admission = self
                .stats
                .owned_heap_bytes
                .checked_sub(before)
                .ok_or_else(invalid)?;
            let collection = self.stats.collections;
            // Claim the unpublished Array before any subsequent admission.
            self.frames
                .last_mut()
                .ok_or_else(invalid)?
                .parameters
                .as_deref_mut()
                .ok_or_else(invalid)?
                .rest = Some(RestState {
                start,
                next: start.min(length),
                target,
                destination: dst,
                admission,
                debt: admission,
                collection,
            });
        }
        let rest = self.parameter_state()?.rest.as_ref().ok_or_else(invalid)?;
        if rest.collection != self.stats.collections {
            let bytes = entry_bytes(self.heap.get(&rest.target).ok_or_else(invalid)?);
            let collection = self.stats.collections;
            let rest = self
                .frames
                .last_mut()
                .ok_or_else(invalid)?
                .parameters
                .as_deref_mut()
                .ok_or_else(invalid)?
                .rest
                .as_mut()
                .ok_or_else(invalid)?;
            rest.admission = bytes;
            // Recounted ownership predates this collection epoch: it creates
            // no new allocation debt. Only subsequent chunk admissions do.
            rest.debt = 0;
            rest.collection = collection;
        }
        let before = self.stats.owned_heap_bytes;
        let result = self.parameter_rest_chunk(dst, start, list, length);
        let bytes = self
            .stats
            .owned_heap_bytes
            .checked_sub(before)
            .ok_or_else(invalid)?;
        if let Some(rest) = self
            .frames
            .last_mut()
            .ok_or_else(invalid)?
            .parameters
            .as_deref_mut()
            .ok_or_else(invalid)?
            .rest
            .as_mut()
        {
            rest.admission = rest.admission.checked_add(bytes).ok_or_else(exhausted)?;
            rest.debt = rest.debt.checked_add(bytes).ok_or_else(exhausted)?;
        }
        result
    }
    fn parameter_rest_chunk(
        &mut self,
        dst: u16,
        start: usize,
        list: JsValue,
        length: usize,
    ) -> Result<(), JsError> {
        let rest = self
            .parameter_state()?
            .rest
            .as_ref()
            .ok_or_else(invalid)?
            .clone();
        if rest.start != start || rest.destination != dst {
            return Err(invalid());
        }
        let end = rest.next.saturating_add(REST_CHUNK).min(length);
        let added = end - rest.next;
        let target = self.get_object(rest.target)?;
        let needed = target
            .properties
            .len()
            .checked_add(added)
            .ok_or_else(exhausted)?;
        if needed > target.properties.capacity() {
            let old = target.properties.capacity();
            let capacity = needed.max(old.checked_mul(2).ok_or_else(exhausted)?);
            self.charge_bytes(
                capacity
                    .checked_mul(std::mem::size_of::<Property>())
                    .ok_or_else(exhausted)?,
            )?;
            let properties = &mut self.get_object_mut(rest.target)?.properties;
            properties
                .try_reserve_exact(capacity - properties.len())
                .map_err(|_| exhausted())?;
            let extra = properties.capacity().saturating_sub(capacity);
            self.charge_bytes(
                extra
                    .checked_mul(std::mem::size_of::<Property>())
                    .ok_or_else(exhausted)?,
            )?;
        }
        for index in rest.next..end {
            let value = self.arguments_value_ref(&list, index)?;
            let work = match value {
                JsValue::HostFunction(name) => name.len() as u64 + 24,
                _ => 24,
            };
            self.charge(work)?;
            let value = self.arguments_value_ref(&list, index)?;
            self.charge_bytes(value_bytes(value))?;
            let key = self.fresh_index_key(index - start)?;
            let value = self.arguments_value_ref(&list, index)?.clone();
            self.literal_data(rest.target, key, value, true)?;
        }
        if end < length {
            let frame = self.frames.last_mut().ok_or_else(invalid)?;
            frame
                .parameters
                .as_deref_mut()
                .ok_or_else(invalid)?
                .rest
                .as_mut()
                .ok_or_else(invalid)?
                .next = end;
            // Resume this bounded native slice at an ordinary VM safepoint.
            frame.pc = frame.pc.checked_sub(1).ok_or_else(invalid)?;
        } else {
            self.put(dst, JsValue::Object(rest.target))?;
            self.frames
                .last_mut()
                .ok_or_else(invalid)?
                .parameters
                .as_deref_mut()
                .ok_or_else(invalid)?
                .rest = None;
        }
        Ok(())
    }
    pub(super) fn enter_function_body(&mut self) -> Result<(), Fault> {
        let state = self.parameter_state()?;
        if state.rest.is_some() {
            return Err(invalid().into());
        }
        let environment = state.environment;
        let frame = self.frames.last().ok_or_else(invalid)?;
        if frame.environment != environment
            || !frame.scopes.is_empty()
            || !frame.handlers.is_empty()
        {
            return Err(invalid().into());
        }
        let program = frame.program as usize;
        let function = frame.function as usize;
        let definition = &self.programs[program].functions[function];
        let plan = definition.parameter_plan.as_ref().ok_or_else(invalid)?;
        let has_expressions = plan.has_expressions;
        let strict = definition.strict;
        let local_count = definition.locals.len();
        // Metadata lengths are inspected once under a proportional admission.
        // Keep immutable program vectors in place instead of cloning them.
        self.charge(
            (definition.params.len()
                + local_count
                + plan.body_functions.len()
                + definition.lexicals.len()) as u64
                + 1,
        )?;
        let definition = &self.programs[program].functions[function];
        let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&environment) else {
            return Err(invalid().into());
        };
        let name_work = definition.params.iter().fold(0u64, |work, name| {
            work.saturating_add(name.len() as u64 + 1)
        });
        self.charge(
            name_work
                .saturating_mul(12 * (1 + u64::from(bindings.len().checked_ilog2().unwrap_or(0)))),
        )?;
        let definition = &self.programs[program].functions[function];
        let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&environment) else {
            return Err(invalid().into());
        };
        if definition.params.iter().any(|name| {
            bindings
                .get(name)
                .is_none_or(|binding| binding.value.is_none())
        }) {
            return Err(invalid().into());
        }
        let variable = if has_expressions {
            self.allocate(HeapEntry::Environment {
                private_names: None,
                parent: Some(environment),
                bindings: BTreeMap::new(),
            })?
        } else {
            environment
        };
        for index in 0..local_count {
            let definition = &self.programs[program].functions[function];
            let name = &definition.locals[index];
            let functions = &definition
                .parameter_plan
                .as_ref()
                .ok_or_else(invalid)?
                .body_functions;
            // The contains comparison is bounded by the candidate name length,
            // including the mismatching/length check of every function name.
            let binding_count = match self.heap.get(&environment) {
                Some(HeapEntry::Environment { bindings, .. }) => bindings.len(),
                _ => return Err(invalid().into()),
            };
            let comparisons = (functions.len() as u64).saturating_add(
                (1 + u64::from(binding_count.checked_ilog2().unwrap_or(0))).saturating_mul(24),
            );
            let work = comparisons.saturating_mul(name.len() as u64 + 1);
            let name_bytes = name.len();
            self.charge(work)?;
            self.charge_bytes(name_bytes.checked_mul(2).ok_or_else(exhausted)?)?;
            let definition = &self.programs[program].functions[function];
            let name = definition.locals[index].clone();
            let is_function = definition
                .parameter_plan
                .as_ref()
                .ok_or_else(invalid)?
                .body_functions
                .contains(&name);
            // Copy only an actual parameter/arguments cell, never an outer
            // default-eval var or a body function that will initialize itself.
            let initial = if has_expressions && !is_function {
                let Some(HeapEntry::Environment { bindings, .. }) = self.heap.get(&environment)
                else {
                    return Err(invalid().into());
                };
                let value = bindings
                    .get(&name)
                    .and_then(|binding| binding.value.as_ref());
                let bytes = value.map_or(0, value_bytes);
                let work = value.map_or(1, |value| match value {
                    JsValue::HostFunction(name) => name.len() as u64 + 1,
                    _ => 1,
                });
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                match self.heap.get(&environment) {
                    Some(HeapEntry::Environment { bindings, .. }) => bindings
                        .get(&name)
                        .and_then(|binding| binding.value.clone()),
                    _ => return Err(invalid().into()),
                }
            } else {
                None
            };
            self.declare(variable, name.clone(), false)?;
            if let Some(value) = initial {
                self.set_name(variable, name, value)?;
            }
        }
        let lexical = if strict {
            variable
        } else {
            self.allocate(HeapEntry::Environment {
                private_names: None,
                parent: Some(variable),
                bindings: BTreeMap::new(),
            })?
        };
        // Declare each body lexical from immutable bytecode without copying its
        // entire declaration vector. The compiler/verifier already checked
        // duplicates; existing runtime declaration checks remain authoritative.
        let count = self.programs[program].functions[function].lexicals.len();
        for index in 0..count {
            let binding = &self.programs[program].functions[function].lexicals[index];
            self.charge(binding.name.len() as u64 + 1)?;
            let binding = &self.programs[program].functions[function].lexicals[index];
            self.charge_bytes(binding.name.len())?;
            let binding = self.programs[program].functions[function].lexicals[index].clone();
            self.declare_lexicals(lexical, std::slice::from_ref(&binding))?;
        }
        let frame = self.frames.last_mut().ok_or_else(invalid)?;
        frame.environment = lexical;
        frame.variable_environment = variable;
        let state = frame.parameters.take().ok_or_else(invalid)?;
        self.release_parameters(*state);
        Ok(())
    }
    pub(super) fn release_parameters(&mut self, state: ParameterState) {
        self.release_typed_list(state.list);
        if let Some(rest) = state.rest {
            // The unfinished rest Array has never been returned or bound.
            // Drop its actual property buffer/payload before the next GC.
            let release = (|| {
                let entry = self.heap.get(&rest.target).ok_or_else(invalid)?;
                let same_collection = rest.collection == self.stats.collections;
                let before = if same_collection {
                    rest.admission
                } else {
                    entry_bytes(entry)
                };
                self.get_object_mut(rest.target)?.properties = Vec::new();
                let after = entry_bytes(self.heap.get(&rest.target).ok_or_else(invalid)?);
                let released = before.checked_sub(after).ok_or_else(invalid)?;
                self.stats.owned_heap_bytes = self
                    .stats
                    .owned_heap_bytes
                    .checked_sub(released)
                    .ok_or_else(invalid)?;
                if same_collection {
                    // The empty heap entry remains until collection. When it
                    // too was allocated this epoch, keep that header's debt.
                    // An epoch refresh instead has debt only for new chunks.
                    self.bytes_since_collection = self
                        .bytes_since_collection
                        .checked_sub(rest.debt.min(released))
                        .ok_or_else(invalid)?;
                }
                Ok::<_, JsError>(())
            })();
            if let Err(error) = release {
                self.deferred_fault = Some(error);
            }
        }
        if let Some(bytes) = self
            .stats
            .owned_heap_bytes
            .checked_sub(std::mem::size_of::<ParameterState>())
        {
            self.stats.owned_heap_bytes = bytes;
        } else {
            self.deferred_fault = Some(invalid());
        }
    }
}
