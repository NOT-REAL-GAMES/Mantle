use super::*;

fn constant_program(units: usize) -> JsProgram {
    let mut code = Vec::with_capacity(8);
    code.extend([
        JsInstruction::Constant {
            dst: 0,
            value: JsConstant::String(vec![65; units].into()),
        },
        JsInstruction::Return { value: 0 },
    ]);
    let mut functions = Vec::with_capacity(4);
    functions.push(JsFunction {
        name: "<script>".into(),
        params: Vec::new(),
        parameter_plan: None,
        locals: Vec::new(),
        lexicals: Vec::new(),
        arrow: false,
        generator: false,
        async_function: false,
        code,
        register_count: 1,
        strict: false,
        locations: Vec::new(),
    });
    JsProgram {
        module: None,
        source: None,
        source_url: "fixture:accounting.js".into(),
        entry: 0,
        functions,
    }
}

#[test]
fn collections_retain_exact_installed_bytecode_bytes() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let initial_bytes = runtime.stats.owned_heap_bytes;
    let initial_programs = runtime.program_owned_bytes;
    let mut added = 0;
    for units in [0, 123, 40_000, 70_000] {
        let program = constant_program(units);
        added += program_bytes(&program);
        runtime.add_program(program).unwrap();
        assert_eq!(runtime.program_owned_bytes, initial_programs + added);
        // Recount independently in the test: production collection must retain
        // the same capacity-sensitive total even for never-executed programs.
        assert_eq!(
            runtime.program_owned_bytes,
            runtime.programs.iter().map(program_bytes).sum::<usize>()
        );
        for _ in 0..3 {
            runtime.ordinary().unwrap(); // Unreachable temporary must be swept.
            runtime.collect();
            assert_eq!(runtime.stats.owned_heap_bytes, initial_bytes + added);
        }
    }
    assert!(runtime.stats.gc_entries_visited > 0);
}

#[test]
fn cached_program_accounting_preserves_exact_heap_admission_boundary() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let first = constant_program(20_000);
    let first_bytes = program_bytes(&first);
    let baseline = runtime.stats.owned_heap_bytes;
    runtime.limits.heap_bytes = baseline + first_bytes;
    runtime.add_program(first).unwrap();
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, baseline + first_bytes);

    let second = constant_program(10_000);
    let second_bytes = program_bytes(&second);
    runtime.limits.heap_bytes = runtime.stats.owned_heap_bytes + second_bytes - 1;
    let count = runtime.programs.len();
    let cached = runtime.program_owned_bytes;
    assert!(matches!(
        runtime.add_program(second),
        Err(JsError::Resource(_))
    ));
    assert_eq!(runtime.programs.len(), count);
    assert_eq!(runtime.program_owned_bytes, cached);
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, baseline + first_bytes);
}

#[test]
fn invalid_and_over_count_programs_never_enter_cached_storage() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let mut invalid = constant_program(0);
    invalid.functions[0].code[1] = JsInstruction::Return { value: 1 };
    let before = runtime.program_owned_bytes;
    assert!(matches!(
        runtime.add_program(invalid),
        Err(JsError::Verification(_))
    ));
    assert_eq!(runtime.program_owned_bytes, before);

    while runtime.programs.len() < 256 {
        runtime.add_program(constant_program(0)).unwrap();
    }
    runtime.collect();
    let cached = runtime.program_owned_bytes;
    let retained = runtime.stats.owned_heap_bytes;
    assert!(matches!(
        runtime.add_program(constant_program(100)),
        Err(JsError::Resource(_))
    ));
    assert_eq!(runtime.program_owned_bytes, cached);
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, retained);
}

#[test]
fn helper_provenance_is_private_bounded_and_survives_collection() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    assert_eq!(std::mem::size_of_val(&*runtime.helper_programs), 32);
    let initial = runtime.stats.owned_heap_bytes;
    let mut admitted = 0;
    while runtime.programs.len() < runtime.limits.programs {
        let index = runtime.programs.len();
        let mut program = constant_program(0);
        // An ordinary admitted program can choose this URL but cannot set bits.
        program.source_url = "rustscript:builtin".into();
        admitted += program_bytes(&program);
        let id = if index.is_multiple_of(2) {
            runtime.add_helper_program(program).unwrap()
        } else {
            runtime.add_program(program).unwrap()
        };
        assert_eq!(id as usize, index);
        assert_eq!(
            runtime.helper_programs[index / 64] & (1 << (index % 64)) != 0,
            index.is_multiple_of(2)
        );
    }
    let provenance = runtime.helper_programs.clone();
    runtime.collect();
    assert_eq!(runtime.helper_programs, provenance);
    assert_eq!(runtime.stats.owned_heap_bytes, initial + admitted);
    assert!(matches!(
        runtime.add_helper_program(constant_program(0)),
        Err(JsError::Resource(_))
    ));
    assert_eq!(runtime.helper_programs, provenance);
}

#[test]
fn the_program_count_and_helper_provenance_follow_the_limits() {
    let mut runtime = JsRuntime::new(JsLimits {
        programs: 300,
        ..JsLimits::default()
    });
    assert_eq!(std::mem::size_of_val(&*runtime.helper_programs), 40);
    while runtime.programs.len() < 300 {
        let helper = runtime.programs.len() >= 256;
        let id = if helper {
            runtime.add_helper_program(constant_program(0)).unwrap()
        } else {
            runtime.add_program(constant_program(0)).unwrap()
        };
        assert_eq!(
            runtime.helper_programs[id as usize / 64] & (1 << (id % 64)) != 0,
            helper
        );
    }
    assert_eq!(runtime.program_count(), 300);
    assert!(matches!(
        runtime.add_program(constant_program(0)),
        Err(JsError::Resource(_))
    ));
    // One provenance bit for each program the conformance profile admits.
    let conformance = JsRuntime::new(JsLimits::conformance());
    assert_eq!(
        std::mem::size_of_val(&*conformance.helper_programs),
        16 * 1024
    );
}

#[test]
fn marking_preserves_shared_cycles_and_collects_them_after_last_root_is_released() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let baseline_ids = runtime.heap.keys().copied().collect::<BTreeSet<_>>();
    let baseline_bytes = runtime.stats.owned_heap_bytes;
    // Leave holes in the monotonically allocated handles. Mark membership must
    // depend on the actual handles, not a dense heap index or allocation order.
    for _ in 0..100 {
        runtime.ordinary().unwrap();
    }
    runtime.collect();
    let mut reachable = Vec::new();
    for _ in 0..3 {
        let JsValue::Object(id) = runtime.ordinary().unwrap() else {
            unreachable!()
        };
        reachable.push(id);
    }
    for (owner, target) in [(0, 1), (1, 2), (2, 0)] {
        runtime
            .own_set(
                reachable[owner],
                key("next"),
                JsValue::Object(reachable[target]),
            )
            .unwrap();
    }
    runtime
        .own_set(reachable[0], key("shared"), JsValue::Object(reachable[2]))
        .unwrap();
    let JsValue::Object(unreachable) = runtime.ordinary().unwrap() else {
        unreachable!()
    };
    runtime
        .own_set(unreachable, key("self"), JsValue::Object(unreachable))
        .unwrap();
    let first = runtime.retain(JsValue::Object(reachable[0]));
    let second = runtime.retain(JsValue::Object(reachable[0]));
    let mut expected = baseline_ids.clone();
    expected.extend(reachable);
    runtime.collect();
    assert_eq!(
        runtime.heap.keys().copied().collect::<BTreeSet<_>>(),
        expected
    );
    let retained_bytes = runtime.stats.owned_heap_bytes;
    runtime.release(first);
    runtime.collect();
    assert_eq!(
        runtime.heap.keys().copied().collect::<BTreeSet<_>>(),
        expected
    );
    assert_eq!(
        runtime.stats.owned_heap_bytes,
        retained_bytes - value_bytes(&JsValue::Object(0))
    );
    runtime.release(second);
    runtime.collect();
    assert_eq!(
        runtime.heap.keys().copied().collect::<BTreeSet<_>>(),
        baseline_ids
    );
    assert_eq!(runtime.stats.owned_heap_bytes, baseline_bytes);
}

#[test]
fn mark_metadata_is_charged_at_admission_and_released_by_sweep() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let baseline_bytes = runtime.stats.owned_heap_bytes;
    let baseline_marks = runtime.stats.gc_mark_metadata_bytes;
    let baseline_entries = runtime.heap.keys().count();
    assert_eq!(baseline_marks, baseline_entries * gc_heap::MARK_BYTES);
    let object = runtime.ordinary().unwrap();
    assert_eq!(
        runtime.stats.gc_mark_metadata_bytes,
        baseline_marks + gc_heap::MARK_BYTES
    );
    let JsValue::Object(id) = object else {
        unreachable!()
    };
    let admitted = entry_bytes(runtime.heap.get(&id).unwrap());
    assert_eq!(runtime.stats.owned_heap_bytes, baseline_bytes + admitted);
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, baseline_bytes);
    assert_eq!(runtime.stats.gc_mark_metadata_bytes, baseline_marks);
    // The admission limit includes all per-entry mark storage, even though it
    // replaces a larger temporary set that was never retained between GCs.
    runtime.limits.heap_bytes = baseline_bytes + admitted - 1;
    assert!(matches!(runtime.ordinary(), Err(JsError::Resource(_))));
    assert_eq!(runtime.heap.keys().count(), baseline_entries);
    assert_eq!(runtime.stats.gc_mark_metadata_bytes, baseline_marks);
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, baseline_bytes);
}

#[test]
fn stale_and_foreign_root_handles_do_not_mark_or_retain_other_entries() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let baseline_ids = runtime.heap.keys().copied().collect::<BTreeSet<_>>();
    let baseline_bytes = runtime.stats.owned_heap_bytes;
    let JsValue::Object(stale) = runtime.ordinary().unwrap() else {
        unreachable!()
    };
    runtime.collect();
    let foreign = stale ^ (1u64 << 32);
    runtime.host_roots = vec![
        JsValue::Object(stale),
        JsValue::Object(stale),
        JsValue::Object(foreign),
    ];
    runtime.ordinary().unwrap();
    for _ in 0..3 {
        let visited = runtime.stats.gc_entries_visited;
        runtime.collect();
        assert_eq!(
            runtime.heap.keys().copied().collect::<BTreeSet<_>>(),
            baseline_ids
        );
        assert_eq!(
            runtime.stats.gc_entries_visited - visited,
            baseline_ids.len() as u64
        );
    }
    runtime.host_roots.clear();
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, baseline_bytes);
}

struct SymbolBoundaryHost;
impl JsHost for SymbolBoundaryHost {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        Ok(JsValue::Undefined)
    }
    fn get(&mut self, _: u64, name: &[u16]) -> Result<JsValue, JsException> {
        Ok(JsValue::utf16(name.to_vec()))
    }
}

#[test]
fn symbol_keys_retain_identity_and_do_not_change_array_length_or_string_enumeration() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let array = runtime.array(Vec::new()).unwrap();
    let id = as_id(array.clone());
    let first = Key::Symbol(JsSymbol::new(Some(key("0").into())));
    let second = Key::Symbol(JsSymbol::new(Some(key("length").into())));
    let duplicate = Key::Symbol(JsSymbol::new(Some(key("0").into())));
    runtime
        .own_set(id, first.clone(), JsValue::Number(10.0))
        .unwrap();
    runtime
        .own_set(id, pkey("tail"), JsValue::Number(20.0))
        .unwrap();
    runtime
        .own_set(id, second.clone(), JsValue::Number(30.0))
        .unwrap();
    runtime
        .own_set(id, pkey("2"), JsValue::Number(40.0))
        .unwrap();
    runtime
        .own_set(id, pkey("0"), JsValue::Number(50.0))
        .unwrap();
    runtime
        .own_set(id, duplicate.clone(), JsValue::Number(60.0))
        .unwrap();
    let mut host = SymbolBoundaryHost;
    assert_eq!(
        runtime.get(&array, &pkey("length"), &mut host).unwrap(),
        JsValue::Number(3.0)
    );
    assert_eq!(
        runtime.get(&array, &first, &mut host).unwrap(),
        JsValue::Number(10.0)
    );
    assert_eq!(
        runtime.get(&array, &duplicate, &mut host).unwrap(),
        JsValue::Number(60.0)
    );
    assert_eq!(
        runtime
            .own_keys(id)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        vec![
            pkey("0"),
            pkey("2"),
            pkey("length"),
            pkey("tail"),
            first.clone(),
            second,
            duplicate
        ]
    );
    assert_eq!(
        runtime.keys(&array, true, &mut host).unwrap(),
        vec![key("0"), key("2"), key("tail")]
    );
    assert!(runtime.delete(&array, &first, &mut host).unwrap());
    assert_eq!(
        runtime.get(&array, &pkey("0"), &mut host).unwrap(),
        JsValue::Number(50.0)
    );
    assert!(!runtime.has(&array, &first, &mut host).unwrap());
}

#[test]
fn string_exotic_virtual_properties_never_alias_symbol_descriptions() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let string = runtime.box_value(JsValue::string("ab")).unwrap();
    let id = as_id(string.clone());
    let symbol = Key::Symbol(JsSymbol::new(Some(key("0").into())));
    assert!(runtime.own_descriptor(id, &symbol).unwrap().is_none());
    runtime
        .own_set(id, symbol.clone(), JsValue::Number(7.0))
        .unwrap();
    assert_eq!(runtime.string_index(id, &symbol).unwrap(), None);
    assert_eq!(
        runtime
            .own_descriptor(id, &pkey("0"))
            .unwrap()
            .unwrap()
            .value,
        JsValue::string("a")
    );
    assert_eq!(
        runtime
            .own_keys(id)
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        vec![pkey("0"), pkey("1"), pkey("length"), symbol.clone()]
    );
    assert!(
        runtime
            .delete(&string, &symbol, &mut SymbolBoundaryHost)
            .unwrap()
    );
    assert!(
        !runtime
            .delete(&string, &pkey("0"), &mut SymbolBoundaryHost)
            .unwrap()
    );
}

#[test]
fn symbol_key_metadata_is_charged_and_survives_collection_until_owner_dies() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    runtime.collect();
    let baseline = runtime.stats.owned_heap_bytes;
    let owner = runtime.ordinary().unwrap();
    let id = as_id(owner.clone());
    let root = runtime.retain(owner);
    let symbol = JsSymbol::new(Some(vec![0xd800; 4096].into()));
    let property = Key::Symbol(symbol.clone());
    runtime
        .own_set(id, property.clone(), JsValue::Symbol(symbol.clone()))
        .unwrap();
    runtime.collect();
    assert!(runtime.stats.owned_heap_bytes >= baseline + 2 * symbol.owned_bytes());
    assert_eq!(
        runtime
            .own_descriptor(id, &property)
            .unwrap()
            .unwrap()
            .value,
        JsValue::Symbol(symbol)
    );
    runtime.release(root);
    runtime.collect();
    assert_eq!(runtime.stats.owned_heap_bytes, baseline);
    let mut spare = Vec::with_capacity(256);
    spare.push(65);
    let expected = spare.capacity() * 2;
    assert_eq!(Key::String(spare).owned_bytes(), expected);
}

#[test]
fn symbol_primitive_conversions_and_legacy_host_boundary_are_explicit() {
    let mut runtime = JsRuntime::new(JsLimits::default());
    let symbol = JsValue::Symbol(JsSymbol::new(Some(key("same").into())));
    assert!(
        matches!(runtime.coerce_string_key(&symbol), Err(Fault::Native(error)) if error.name == "TypeError")
    );
    assert!(
        matches!(runtime.number_value(&symbol), Err(Fault::Native(error)) if error.name == "TypeError")
    );
    assert!(
        !runtime
            .loose_equal(&symbol, &JsValue::Boolean(true))
            .unwrap()
    );
    let property = runtime.coerce_property_key(&symbol).unwrap();
    assert_eq!(property.to_value(), symbol);
    let mut host = SymbolBoundaryHost;
    assert_eq!(
        host.get_key(0, &pkey("same")).unwrap(),
        JsValue::string("same")
    );
    assert!(host.get_key(0, &property).unwrap_err().unsupported);
    assert!(
        host.set_key(0, &property, JsValue::Undefined)
            .unwrap_err()
            .unsupported
    );
    assert!(host.delete_key(0, &property).unwrap_err().unsupported);
}

fn as_id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("object required");
    };
    id
}

#[test]
fn oversized_bigint_payload_rejects_before_digit_verification_or_program_retention() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let before = vm.program_owned_bytes;
    let mut program = constant_program(0);
    let units = vm.limits.heap_bytes / 2;
    program.functions[0].code[0] = JsInstruction::BigIntLiteral {
        dst: 0,
        // Deliberately malformed as well as too large: storage wins before scan.
        value: vec![0; units].into(),
    };
    assert!(matches!(vm.add_program(program), Err(JsError::Resource(_))));
    assert_eq!(vm.program_owned_bytes, before);
}
