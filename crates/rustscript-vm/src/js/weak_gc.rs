//! Ephemeron closure uses a sorted numeric incidence index. A key becoming live
//! visits only its entries; a collection becoming live visits only its entries.
//! Consequently chains do not require repeated whole-heap scans. Scratch is
//! reserved by weak storage admission, and contains no retained guest values.
use super::*;
use weak_collections::WeakKey;

pub(super) struct Edges {
    entries: Vec<(WeakKey, u64)>,
}

impl Edges {
    pub(super) fn requirements(heap: &gc_heap::Heap) -> (usize, u64) {
        let mut entries = 0usize;
        let mut scan = 0u64;
        let mut objects = 0u64;
        let mut weak = false;
        for (_, entry) in heap.iter() {
            objects += 1;
            if let HeapEntry::Object(Object {
                kind: ObjectKind::WeakCollection(state),
                ..
            }) = entry
            {
                weak = true;
                entries = entries.saturating_add(state.len());
                scan = scan.saturating_add(state.scan_work_bound() as u64);
            }
        }
        // Sorting, binary index lookups, weak storage lookups, activation and
        // pruning are all charged before allocation or changing any mark bit.
        let levels = usize::BITS - entries.leading_zeros();
        let work = (entries as u64)
            .saturating_mul(u64::from(levels) * 8 + 16)
            .saturating_add(scan)
            .saturating_add(if weak { objects.saturating_mul(4) } else { 0 });
        (entries, work)
    }

    pub(super) fn new(heap: &gc_heap::Heap, count: usize) -> Result<(Self, GcTrace), JsError> {
        let mut entries = Vec::new();
        if count == 0 {
            return Ok((Self { entries }, GcTrace::default()));
        }
        entries
            .try_reserve_exact(count)
            .map_err(|_| JsError::Resource("weak collection GC index exhausted".into()))?;
        for (id, entry) in heap.iter() {
            if let HeapEntry::Object(Object {
                kind: ObjectKind::WeakCollection(state),
                ..
            }) = entry
            {
                entries.extend(state.iter().map(|(key, _)| (key, id)));
            }
        }
        entries.sort_unstable();
        let symbols = entries.iter().filter_map(|(key, _)| match key {
            WeakKey::Symbol(id) => Some(*id),
            WeakKey::Object(_) => None,
        });
        let symbol_count = symbols.clone().count();
        let trace = GcTrace::with_symbols(symbols, symbol_count, entries.len())?;
        // The storage arena pre-admits 64 scratch bytes per slot. Check actual
        // Vec capacities too; reserve_exact is allowed to overallocate.
        if entries.capacity() * std::mem::size_of::<(WeakKey, u64)>() + trace.scratch_bytes()
            > count.saturating_mul(weak_collections::GC_SLOT_RESERVE)
        {
            return Err(JsError::Resource(
                "weak collection GC scratch admission exceeded".into(),
            ));
        }
        Ok((Self { entries }, trace))
    }

    pub(super) fn key_live(key: WeakKey, heap: &gc_heap::Heap, trace: &GcTrace) -> bool {
        match key {
            WeakKey::Object(id) => heap.is_marked(id),
            WeakKey::Symbol(id) => trace.symbol_is_marked(id),
        }
    }

    pub(super) fn activate(&self, key: WeakKey, heap: &gc_heap::Heap, trace: &mut GcTrace) {
        if self.entries.is_empty()
            || !trace.admit_work(u64::from(usize::BITS - self.entries.len().leading_zeros()) + 1)
        {
            return;
        }
        let start = self
            .entries
            .partition_point(|(candidate, _)| *candidate < key);
        for (_, map) in self.entries[start..]
            .iter()
            .take_while(|(candidate, _)| *candidate == key)
        {
            if !heap.is_marked(*map) {
                continue;
            }
            if let Some(HeapEntry::Object(Object {
                kind: ObjectKind::WeakCollection(state),
                ..
            })) = heap.get(map)
                && let Some(value) = state.get(key)
            {
                trace.weak_value(value);
            }
        }
    }

    pub(super) fn retain_live_keys(&mut self, heap: &gc_heap::Heap, trace: &GcTrace) {
        self.entries
            .retain(|(key, _)| Self::key_live(*key, heap, trace));
    }

    pub(super) fn contains_key(&self, key: WeakKey) -> bool {
        self.entries
            .binary_search_by_key(&key, |(key, _)| *key)
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &JsValue) -> u64 {
        let JsValue::Object(id) = value else {
            panic!("object required")
        };
        *id
    }
    fn map(vm: &mut JsRuntime) -> (JsValue, u64) {
        let value = vm
            .new_weak_collection(true, vm.weak_collection_intrinsics[1])
            .unwrap();
        let token = vm.retain(value.clone());
        (value, token)
    }
    fn collect(vm: &mut JsRuntime) {
        vm.collect();
        assert!(vm.deferred_fault.is_none(), "{:?}", vm.deferred_fault);
    }
    fn len(vm: &JsRuntime, map: &JsValue) -> usize {
        let ObjectKind::WeakCollection(state) = &vm.get_object(id(map)).unwrap().kind else {
            panic!()
        };
        state.len()
    }

    #[test]
    fn object_key_value_cycles_do_not_root_themselves() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let key = vm.ordinary().unwrap();
        let value = vm.ordinary().unwrap();
        vm.own_set(id(&value), pkey("back"), key.clone()).unwrap();
        vm.weak_insert(id(&map), WeakKey::Object(id(&key)), value.clone())
            .unwrap();
        collect(&mut vm);
        assert_eq!(len(&vm, &map), 0);
        assert!(vm.heap.get(&id(&key)).is_none());
        assert!(vm.heap.get(&id(&value)).is_none());
    }

    #[test]
    fn symbol_key_value_cycles_ignore_rust_arc_ownership() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let symbol = JsSymbol::new(Some(Arc::from([0x006b])));
        let value = vm.ordinary().unwrap();
        vm.own_set(id(&value), pkey("back"), JsValue::Symbol(symbol.clone()))
            .unwrap();
        vm.weak_insert(id(&map), WeakKey::Symbol(symbol.identity()), value.clone())
            .unwrap();
        collect(&mut vm);
        assert_eq!(len(&vm, &map), 0);
        assert!(vm.heap.get(&id(&value)).is_none());
        // This native local intentionally still owns the Symbol metadata.
        assert!(symbol.identity() != 0);
    }

    #[test]
    fn symbol_property_keys_are_strong_roots_and_removed_properties_are_not() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let symbol = JsSymbol::new(None);
        let holder = vm.ordinary().unwrap();
        let holder_token = vm.retain(holder.clone());
        vm.own_set(id(&holder), Key::Symbol(symbol.clone()), JsValue::Undefined)
            .unwrap();
        let value = vm.ordinary().unwrap();
        vm.weak_insert(id(&map), WeakKey::Symbol(symbol.identity()), value.clone())
            .unwrap();
        collect(&mut vm);
        assert_eq!(len(&vm, &map), 1);
        assert!(vm.heap.get(&id(&value)).is_some());
        vm.release(holder_token);
        collect(&mut vm);
        assert_eq!(len(&vm, &map), 0);
        assert!(vm.heap.get(&id(&value)).is_none());
    }

    #[test]
    fn cross_map_object_symbol_chains_reach_a_fixed_point_in_either_root_order() {
        for reverse in [false, true] {
            let mut vm = JsRuntime::new(JsLimits::default());
            let (first, _) = map(&mut vm);
            let (second, _) = map(&mut vm);
            let a = vm.ordinary().unwrap();
            let symbol = JsSymbol::new(None);
            let b = vm.ordinary().unwrap();
            let end = vm.ordinary().unwrap();
            vm.own_set(id(&b), pkey("symbol"), JsValue::Symbol(symbol.clone()))
                .unwrap();
            vm.weak_insert(id(&first), WeakKey::Object(id(&a)), b.clone())
                .unwrap();
            vm.weak_insert(id(&second), WeakKey::Symbol(symbol.identity()), end.clone())
                .unwrap();
            let token = vm.retain(a.clone());
            if reverse {
                vm.retain(first.clone());
                vm.retain(second.clone());
            }
            collect(&mut vm);
            assert!(vm.heap.get(&id(&end)).is_some());
            assert_eq!(len(&vm, &first), 1);
            assert_eq!(len(&vm, &second), 1);
            vm.release(token);
            collect(&mut vm);
            assert!(vm.heap.get(&id(&end)).is_none());
            assert_eq!(len(&vm, &first), 0);
            assert_eq!(len(&vm, &second), 0);
        }
    }

    #[test]
    fn a_live_key_does_not_keep_an_unreachable_map_or_its_value_alive() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, token) = map(&mut vm);
        let key = vm.ordinary().unwrap();
        vm.retain(key.clone());
        let value = vm.ordinary().unwrap();
        vm.weak_insert(id(&map), WeakKey::Object(id(&key)), value.clone())
            .unwrap();
        vm.release(token);
        collect(&mut vm);
        assert!(vm.heap.get(&id(&key)).is_some());
        assert!(vm.heap.get(&id(&map)).is_none());
        assert!(vm.heap.get(&id(&value)).is_none());
    }

    #[test]
    fn queued_symbol_arguments_root_values_until_the_job_is_cancelled() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let symbol = JsSymbol::new(None);
        let value = vm.ordinary().unwrap();
        vm.weak_insert(id(&map), WeakKey::Symbol(symbol.identity()), value.clone())
            .unwrap();
        vm.enqueue_call(
            JsValue::HostFunction("unused".into()),
            JsValue::Undefined,
            vec![JsValue::Symbol(symbol)],
        )
        .unwrap();
        collect(&mut vm);
        assert!(vm.heap.get(&id(&value)).is_some());
        vm.cancel();
        vm.retain(map.clone());
        collect(&mut vm);
        assert_eq!(len(&vm, &map), 0);
        assert!(vm.heap.get(&id(&value)).is_none());
    }

    #[test]
    fn rejected_gc_work_leaves_marks_and_storage_recoverable() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let key = vm.ordinary().unwrap();
        vm.weak_insert(
            id(&map),
            WeakKey::Object(id(&key)),
            JsValue::string("payload"),
        )
        .unwrap();
        let before = vm.stats.owned_heap_bytes;
        vm.job_active = true;
        vm.limits.fuel = vm.job_fuel;
        vm.collect();
        assert!(matches!(
            vm.deferred_fault.take(),
            Some(JsError::Resource(_))
        ));
        assert_eq!(vm.stats.owned_heap_bytes, before);
        assert!(vm.heap.iter().all(|(id, _)| !vm.heap.is_marked(id)));
        assert_eq!(len(&vm, &map), 1);
        vm.limits.fuel = JsLimits::default().fuel;
        collect(&mut vm);
        assert_eq!(len(&vm, &map), 0);
    }

    #[test]
    fn pruning_releases_payload_and_recomputes_owned_bytes_immediately() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let key = vm.ordinary().unwrap();
        let token = vm.retain(key.clone());
        let text: Arc<[u16]> = vec![0xd800; 4096].into();
        let payload = Arc::downgrade(&text);
        vm.weak_insert(id(&map), WeakKey::Object(id(&key)), JsValue::String(text))
            .unwrap();
        collect(&mut vm);
        let before = vm.stats.owned_heap_bytes;
        vm.release(token);
        collect(&mut vm);
        assert!(payload.upgrade().is_none());
        assert!(before - vm.stats.owned_heap_bytes >= 8192);
        let after = vm.stats.owned_heap_bytes;
        collect(&mut vm);
        assert_eq!(vm.stats.owned_heap_bytes, after);
    }

    #[test]
    fn dynamic_index_work_failure_resets_partial_marks_without_pruning() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let key = vm.ordinary().unwrap();
        vm.retain(key.clone());
        vm.weak_insert(id(&map), WeakKey::Object(id(&key)), JsValue::Number(1.0))
            .unwrap();
        let (_, setup) = Edges::requirements(&vm.heap);
        vm.job_active = true;
        vm.limits.fuel = vm.job_fuel + setup + 2;
        let owned = vm.stats.owned_heap_bytes;
        vm.collect();
        assert!(matches!(
            vm.deferred_fault.take(),
            Some(JsError::Resource(_))
        ));
        assert!(vm.heap.iter().all(|(id, _)| !vm.heap.is_marked(id)));
        assert_eq!(len(&vm, &map), 1);
        assert_eq!(vm.stats.owned_heap_bytes, owned);
        vm.limits.fuel = JsLimits::default().fuel;
        collect(&mut vm);
        assert_eq!(len(&vm, &map), 1);
    }

    #[test]
    fn sparse_arena_scans_are_charged_after_every_key_is_deleted() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        // Native storage keys suffice here: no matching guest objects are
        // needed because every entry is deleted before reachability is tested.
        for key in 1..=1024 {
            vm.weak_insert(id(&map), WeakKey::Object(key), JsValue::Undefined)
                .unwrap();
        }
        for key in 1..=1024 {
            vm.weak_delete(id(&map), WeakKey::Object(key)).unwrap();
        }
        let (entries, work) = Edges::requirements(&vm.heap);
        assert_eq!(entries, 0);
        assert!(work >= 6 * 1024);
        let before = vm.stats.charged_units;
        collect(&mut vm);
        assert!(vm.stats.charged_units - before >= 6 * 1024);
        assert_eq!(len(&vm, &map), 0);
    }

    #[test]
    fn weak_event_reserve_is_independent_of_the_strong_graph_stack() {
        let mut trace = GcTrace::with_symbols(std::iter::once(7), 1, 1).unwrap();
        let reserved = trace.scratch_bytes();
        for id in 1..=4096 {
            trace.push(id);
        }
        trace.weak_value(&JsValue::Object(5000));
        trace.weak_value(&JsValue::Object(5001));
        trace.value(&JsValue::Symbol(JsSymbol::new(None)));
        assert_eq!(trace.scratch_bytes(), reserved);
        assert!(!trace.storage_exhausted());
        // An impossible extra activation cannot grow the admitted queue.
        trace.weak_value(&JsValue::Object(5002));
        assert!(trace.storage_exhausted());
        assert_eq!(trace.scratch_bytes(), reserved);
    }

    #[test]
    fn cancelled_jobs_can_release_weak_payloads_without_reopening_their_budget() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let (map, _) = map(&mut vm);
        let key = vm.ordinary().unwrap();
        let text: Arc<[u16]> = vec![0x006b; 4096].into();
        let backing = Arc::downgrade(&text);
        vm.weak_insert(id(&map), WeakKey::Object(id(&key)), JsValue::String(text))
            .unwrap();
        vm.job_active = true;
        vm.job_fuel = vm.limits.fuel + 1;
        vm.cancel();
        vm.retain(map.clone());
        let ended_fuel = vm.job_fuel;
        let work = vm.stats.charged_units;
        collect(&mut vm);
        assert_eq!(vm.job_fuel, ended_fuel);
        assert!(vm.stats.charged_units > work);
        assert_eq!(len(&vm, &map), 0);
        assert!(backing.upgrade().is_none());
    }
}
