//! ES2025 WeakRef and FinalizationRegistry. Object targets and unregister
//! tokens are identities the collector never traces; a target read through
//! `deref` or a fresh WeakRef stays alive until the running job ends
//! (KeptObjects). Symbol targets keep their Symbol alive, which the liveness
//! rules permit. After the job in which a collection found dead targets, one
//! cleanup job per registry calls its callback for each held value.
use super::*;
use JsConstant as C;
use JsInstruction as I;
use array_like::Code;

const PRIVATE: &str = "[[weakRef]]";
/// Conservative retained size of one identity in a runtime-owned index.
const INDEX_ENTRY_BYTES: usize = 48;

#[derive(Clone, Debug)]
pub(super) enum WeakTarget {
    Object(u64),
    Symbol(JsSymbol),
}
impl WeakTarget {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(a), Self::Object(b)) => a == b,
            (Self::Symbol(a), Self::Symbol(b)) => a.identity() == b.identity(),
            _ => false,
        }
    }
    fn value(&self) -> JsValue {
        match self {
            Self::Object(id) => JsValue::Object(*id),
            Self::Symbol(symbol) => JsValue::Symbol(symbol.clone()),
        }
    }
}

#[derive(Clone, Debug)]
struct Cell {
    target: WeakTarget,
    held: JsValue,
    token: Option<WeakTarget>,
}

#[derive(Clone, Debug)]
pub(super) struct FinalizationRegistry {
    callback: JsValue,
    cells: Vec<Cell>,
    /// Held values whose target died. Capacity for every live cell is
    /// reserved at registration, so collection never allocates here.
    ready: Vec<JsValue>,
}
impl FinalizationRegistry {
    pub(super) fn trace(&self, trace: &mut GcTrace) {
        trace.value(&self.callback);
        for value in self.cells.iter().map(|cell| &cell.held).chain(&self.ready) {
            trace.value(value);
        }
    }
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + value_bytes(&self.callback)
            + self.cells.capacity() * std::mem::size_of::<Cell>()
            + self.ready.capacity() * std::mem::size_of::<JsValue>()
            + self
                .cells
                .iter()
                .map(|cell| &cell.held)
                .chain(&self.ready)
                .map(value_bytes)
                .sum::<usize>()
    }
}

fn invalid() -> JsError {
    JsError::Verification("invalid weak reference continuation".into())
}
fn storage() -> JsError {
    JsError::Resource("finalization registry storage exhausted".into())
}
fn native_id(value: JsValue) -> u64 {
    if let JsValue::Object(id) = value {
        id
    } else {
        unreachable!("fresh weak reference intrinsic")
    }
}

impl JsRuntime {
    pub(super) fn initialize_weak_refs(&mut self) -> Result<(), JsError> {
        self.charge_bytes(std::mem::size_of::<[u64; 5]>())?;
        for (base, name, methods) in [
            (0, "WeakRef", &["deref"][..]),
            (2, "FinalizationRegistry", &["register", "unregister"][..]),
        ] {
            let prototype =
                native_id(self.object(ObjectKind::Ordinary, Some(self.object_prototype))?);
            let constructor = native_id(self.builtin(name)?);
            self.weak_ref_intrinsics[base] = constructor;
            self.weak_ref_intrinsics[base + 1] = prototype;
            self.intrinsic_property(
                constructor,
                "prototype",
                JsValue::Object(prototype),
                false,
                false,
            )?;
            self.intrinsic_property(
                prototype,
                "constructor",
                JsValue::Object(constructor),
                true,
                true,
            )?;
            self.intrinsic_property(
                self.global_object,
                name,
                JsValue::Object(constructor),
                true,
                true,
            )?;
            for method in methods {
                self.method(prototype, method, &format!("{name}.prototype.{method}"))?;
            }
            self.symbol_intrinsic_property(
                prototype,
                JsPropertyKey::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
                JsValue::string(name),
                false,
                true,
            )?;
        }
        self.weak_ref_intrinsics[4] = native_id(self.builtin(PRIVATE)?);
        Ok(())
    }

    pub(super) fn is_weak_ref_builtin(name: &str) -> bool {
        matches!(
            name,
            PRIVATE
                | "WeakRef.prototype.deref"
                | "FinalizationRegistry.prototype.register"
                | "FinalizationRegistry.prototype.unregister"
        )
    }

    /// CanBeHeldWeakly, as an identity the collector can follow.
    fn weak_target(&self, value: &JsValue) -> Result<Option<WeakTarget>, Fault> {
        match value {
            JsValue::Object(id) => {
                self.get_object(*id)?;
                Ok(Some(WeakTarget::Object(*id)))
            }
            JsValue::Symbol(symbol) if !symbol.is_registered() => {
                Ok(Some(WeakTarget::Symbol(symbol.clone())))
            }
            JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsException::unsupported(
                "native host weak-target lifetime is unavailable",
            )
            .into()),
            _ => Ok(None),
        }
    }

    /// AddToKeptObjects: the target survives collections until the job ends.
    fn keep_until_job_end(&mut self, target: &WeakTarget) -> Result<(), JsError> {
        if let WeakTarget::Object(id) = target
            && !self.kept_objects.contains(id)
        {
            self.charge_bytes(INDEX_ENTRY_BYTES)?;
            self.kept_objects.insert(*id);
        }
        Ok(())
    }

    pub(super) fn construct_weak_ref(
        &mut self,
        registry: bool,
        args: Vec<JsValue>,
        new_target: Option<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(target) = new_target else {
            return Err(JsException::type_error(if registry {
                "FinalizationRegistry constructor requires new"
            } else {
                "WeakRef constructor requires new"
            })
            .into());
        };
        let argument = args.into_iter().next().unwrap_or(JsValue::Undefined);
        if registry {
            if !self.is_callable(&argument) {
                return Err(JsException::type_error("cleanup callback is not callable").into());
            }
        } else if self.weak_target(&argument)?.is_none() {
            return Err(JsException::type_error("WeakRef target cannot be held weakly").into());
        }
        let helper = self.weak_ref_helper()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                target,
                argument,
                JsValue::Object(self.weak_ref_intrinsics[4]),
                JsValue::Boolean(registry),
            ],
            destination,
            false,
            host,
        )
    }

    fn registry_mut(&mut self, value: &JsValue) -> Result<&mut FinalizationRegistry, Fault> {
        if let JsValue::Object(id) = value
            && let ObjectKind::FinalizationRegistry(state) = &mut self.get_object_mut(*id)?.kind
        {
            return Ok(state);
        }
        Err(JsException::type_error("incompatible FinalizationRegistry receiver").into())
    }

    pub(super) fn call_weak_ref_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
    ) -> Result<InvocationResult, Fault> {
        if name == PRIVATE {
            return self.weak_ref_operation(args).map(InvocationResult::Value);
        }
        let mut args = args.into_iter();
        let first = args.next().unwrap_or(JsValue::Undefined);
        let value = match name {
            "WeakRef.prototype.deref" => {
                let target = match &this {
                    JsValue::Object(id) => match &self.get_object(*id)?.kind {
                        ObjectKind::WeakRef(target) => Some(target.clone()),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(target) = target else {
                    return Err(JsException::type_error("incompatible WeakRef receiver").into());
                };
                match target {
                    Some(target) => {
                        self.keep_until_job_end(&target)?;
                        target.value()
                    }
                    None => JsValue::Undefined,
                }
            }
            "FinalizationRegistry.prototype.register" => {
                let held = args.next().unwrap_or(JsValue::Undefined);
                let token = args.next().unwrap_or(JsValue::Undefined);
                self.registry_mut(&this)?;
                let Some(target) = self.weak_target(&first)? else {
                    return Err(JsException::type_error(
                        "FinalizationRegistry target cannot be held weakly",
                    )
                    .into());
                };
                if first == held {
                    return Err(JsException::type_error(
                        "FinalizationRegistry target and held value must differ",
                    )
                    .into());
                }
                let token = match self.weak_target(&token)? {
                    Some(token) => Some(token),
                    None if matches!(token, JsValue::Undefined) => None,
                    None => {
                        return Err(JsException::type_error(
                            "unregister token cannot be held weakly",
                        )
                        .into());
                    }
                };
                self.charge_bytes(
                    std::mem::size_of::<Cell>()
                        + std::mem::size_of::<JsValue>()
                        + value_bytes(&held),
                )?;
                let state = self.registry_mut(&this)?;
                state.cells.try_reserve(1).map_err(|_| storage())?;
                let live = state.cells.len() + 1;
                state.ready.try_reserve(live).map_err(|_| storage())?;
                state.cells.push(Cell {
                    target,
                    held,
                    token,
                });
                JsValue::Undefined
            }
            "FinalizationRegistry.prototype.unregister" => {
                self.registry_mut(&this)?;
                let Some(token) = self.weak_target(&first)? else {
                    return Err(
                        JsException::type_error("unregister token cannot be held weakly").into(),
                    );
                };
                let count = self.registry_mut(&this)?.cells.len();
                self.charge(count as u64 + 1)?;
                let state = self.registry_mut(&this)?;
                state
                    .cells
                    .retain(|cell| !cell.token.as_ref().is_some_and(|held| held.same(&token)));
                JsValue::Boolean(state.cells.len() != count)
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }

    fn weak_ref_operation(&mut self, args: Vec<JsValue>) -> ResultValue {
        let mut args = args.into_iter();
        let Some(JsValue::String(operation)) = args.next() else {
            return Err(invalid().into());
        };
        let a = args.next().unwrap_or(JsValue::Undefined);
        let b = args.next().unwrap_or(JsValue::Undefined);
        let c = args.next().unwrap_or(JsValue::Undefined);
        let is = |name: &str| operation.iter().copied().eq(name.encode_utf16());
        if is("prototype") {
            return match a {
                JsValue::Object(id) => {
                    self.get_object(id)?;
                    Ok(JsValue::Object(id))
                }
                JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsException::unsupported(
                    "native weak reference prototype is unavailable",
                )
                .into()),
                _ => Ok(JsValue::Object(self.fallback_prototype(
                    &c,
                    self.weak_ref_intrinsics[if b.is_truthy() { 3 } else { 1 }],
                )?)),
            };
        }
        if is("callback") {
            return Ok(self
                .registry_mut(&a)
                .map_err(|_| invalid())?
                .callback
                .clone());
        }
        if is("pending") {
            let state = self.registry_mut(&a).map_err(|_| invalid())?;
            return Ok(JsValue::Boolean(!state.ready.is_empty()));
        }
        if is("take") {
            let state = self.registry_mut(&a).map_err(|_| invalid())?;
            return state.ready.pop().ok_or_else(|| invalid().into());
        }
        if !is("new") {
            return Err(invalid().into());
        }
        let JsValue::Object(prototype) = b else {
            return Err(invalid().into());
        };
        let kind = if a.is_truthy() {
            self.charge_bytes(std::mem::size_of::<FinalizationRegistry>() + value_bytes(&c))?;
            ObjectKind::FinalizationRegistry(Box::new(FinalizationRegistry {
                callback: c,
                cells: Vec::new(),
                ready: Vec::new(),
            }))
        } else {
            let target = self.weak_target(&c)?.ok_or_else(invalid)?;
            self.keep_until_job_end(&target)?;
            ObjectKind::WeakRef(Some(target))
        };
        self.charge_bytes(INDEX_ENTRY_BYTES)?;
        let object = self.object(kind, Some(prototype))?;
        self.weak_cells.insert(native_id(object.clone()));
        Ok(object)
    }

    // OrdinaryCreateFromConstructor: the newTarget `prototype` Get is observable.
    fn weak_ref_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[weakRef.construct]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let parameters = [
            (0, "newTarget"),
            (1, "argument"),
            (2, "intrinsic"),
            (11, "registry"),
        ];
        let mut c = Code(Vec::new());
        for (dst, name) in parameters {
            c.emit(I::GetName {
                dst,
                name: name.into(),
            });
        }
        c.constant(3, C::Undefined);
        c.constant(41, C::String(key("prototype").into()));
        c.get(7, 0, 41);
        c.native(7, "prototype", &[7, 11, 0]);
        c.native(0, "new", &[11, 7, 1]);
        c.ret(0);
        self.save_helper(
            name.into(),
            parameters.iter().map(|(_, name)| (*name).into()).collect(),
            c.0,
            46,
        )
    }

    /// Bytes owned by the runtime-level weak indexes, recomputed by collection.
    pub(super) fn weak_ref_root_bytes(&self) -> usize {
        std::mem::size_of_val(&self.weak_ref_intrinsics)
            + (self.weak_cells.len() + self.kept_objects.len()) * INDEX_ENTRY_BYTES
    }

    /// After marking and before sweeping: clear WeakRefs whose target is
    /// unreachable and move the held values of dead registry cells to their
    /// ready queues. Nothing here allocates.
    pub(super) fn prune_weak_refs(&mut self) {
        let cells = std::mem::take(&mut self.weak_cells);
        for id in &cells {
            if !self.heap.is_marked(*id) {
                continue;
            }
            let (dead_ref, count) = match self.heap.get(id) {
                Some(HeapEntry::Object(Object {
                    kind: ObjectKind::WeakRef(Some(WeakTarget::Object(target))),
                    ..
                })) => (!self.heap.is_marked(*target), 0),
                Some(HeapEntry::Object(Object {
                    kind: ObjectKind::FinalizationRegistry(state),
                    ..
                })) => (false, state.cells.len()),
                _ => (false, 0),
            };
            if dead_ref
                && let Some(HeapEntry::Object(Object {
                    kind: ObjectKind::WeakRef(target),
                    ..
                })) = self.heap.get_mut(id)
            {
                *target = None;
            }
            // Walk backwards so swap_remove never skips an unvisited cell.
            for index in (0..count).rev() {
                let Some(HeapEntry::Object(Object {
                    kind: ObjectKind::FinalizationRegistry(state),
                    ..
                })) = self.heap.get(id)
                else {
                    break;
                };
                let cell = &state.cells[index];
                let dead = |target: &WeakTarget| matches!(target, WeakTarget::Object(id) if !self.heap.is_marked(*id));
                let target_dead = dead(&cell.target);
                let token_dead = cell.token.as_ref().is_some_and(dead);
                if !target_dead && !token_dead {
                    continue;
                }
                let Some(HeapEntry::Object(Object {
                    kind: ObjectKind::FinalizationRegistry(state),
                    ..
                })) = self.heap.get_mut(id)
                else {
                    break;
                };
                if target_dead {
                    let cell = state.cells.swap_remove(index);
                    if state.ready.len() < state.ready.capacity() {
                        state.ready.push(cell.held);
                        self.finalization_pending = true;
                    }
                } else {
                    // A dead token can never be presented to unregister again.
                    state.cells[index].token = None;
                }
            }
        }
        self.weak_cells = cells;
    }

    /// After sweeping: forget indexes of objects that no longer exist.
    pub(super) fn sweep_weak_refs(&mut self) {
        let heap = &self.heap;
        self.weak_cells.retain(|id| heap.get(id).is_some());
        self.kept_objects.retain(|id| heap.get(id).is_some());
    }

    /// ClearKeptObjects, then queue one CleanupFinalizationRegistry job for
    /// every registry holding values whose target a collection found dead.
    pub(super) fn finish_weak_job(&mut self) -> Result<(), JsError> {
        self.kept_objects.clear();
        if !std::mem::take(&mut self.finalization_pending) {
            return Ok(());
        }
        self.charge_collection_work(self.weak_cells.len() as u64)?;
        let helper = self.weak_cleanup_helper()?;
        let intrinsic = JsValue::Object(self.weak_ref_intrinsics[4]);
        let cells = std::mem::take(&mut self.weak_cells);
        let mut result = Ok(());
        for id in &cells {
            let ready = matches!(
                self.heap.get(id),
                Some(HeapEntry::Object(Object {
                    kind: ObjectKind::FinalizationRegistry(state),
                    ..
                })) if !state.ready.is_empty()
            );
            if !ready {
                continue;
            }
            if self.jobs.len() + self.microtasks.len() >= self.limits.pending_jobs {
                // The queue is full of other work; try again after the next job.
                self.finalization_pending = true;
                break;
            }
            result = self.enqueue_call(
                helper.clone(),
                JsValue::Undefined,
                vec![JsValue::Object(*id), intrinsic.clone()],
            );
            if result.is_err() {
                break;
            }
        }
        self.weak_cells = cells;
        result
    }

    // https://262.ecma-international.org/16.0/#sec-cleanup-finalization-registry
    // A throwing callback ends the job; the remaining held values stay queued.
    fn weak_cleanup_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[weakRef.cleanup]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let parameters = [(0, "registry"), (2, "intrinsic")];
        let mut c = Code(Vec::new());
        for (dst, name) in parameters {
            c.emit(I::GetName {
                dst,
                name: name.into(),
            });
        }
        c.constant(3, C::Undefined);
        c.native(7, "callback", &[0]);
        let start = c.at();
        c.native(8, "pending", &[0]);
        let done = c.unless(8);
        c.native(9, "take", &[0]);
        c.call(44, 7, 3, &[9]);
        c.back(start);
        c.patch(done, c.at());
        c.ret(3);
        self.save_helper(
            name.into(),
            parameters.iter().map(|(_, name)| (*name).into()).collect(),
            c.0,
            46,
        )
    }

    pub(super) fn cancel_weak_job(&mut self) {
        self.kept_objects.clear();
    }
}

#[cfg(test)]
#[path = "weak_refs_tests.rs"]
mod tests;
