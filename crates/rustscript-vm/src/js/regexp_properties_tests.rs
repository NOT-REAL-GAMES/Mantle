use super::*;

struct Host;
impl JsHost for Host {
    fn call(&mut self, _: &str, _: &JsValue, _: &[JsValue]) -> Result<JsValue, JsException> {
        panic!("slot access must not invoke guest/native callbacks")
    }
}
fn id(value: &JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        panic!("fixture object expected");
    };
    *id
}
fn get(vm: &mut JsRuntime, name: &str, receiver: JsValue) -> ResultValue {
    match vm.call_regexp_property(name, receiver, Vec::new(), None, &mut Host)? {
        InvocationResult::Value(value) => Ok(value),
        InvocationResult::Frame => panic!("slot getter should be synchronous"),
    }
}
fn displayed(source: &[u16]) -> Vec<u16> {
    let mut result = Vec::new();
    walk_display_source(source, |unit| result.push(unit));
    result
}

#[test]
fn regexp_instances_own_only_last_index_and_prototype_getter_metadata_is_exact() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let regex = vm.new_regex(key("x"), key("gimsy")).unwrap();
    let object = vm.get_object(id(&regex)).unwrap();
    assert_eq!(object.properties.len(), 1);
    let property = &object.properties[0];
    assert_eq!(property.key, pkey("lastIndex"));
    assert_eq!(property.value, JsValue::Number(0.0));
    assert!(!matches!(property.value, JsValue::Number(value) if value.is_sign_negative()));
    assert!(
        property.writable && !property.enumerable && !property.configurable && !property.accessor
    );
    assert!(matches!(
        vm.get_object(vm.regex_prototype).unwrap().kind,
        ObjectKind::Ordinary
    ));
    for (name, builtin) in ACCESSORS {
        let property = vm
            .own_descriptor(vm.regex_prototype, &pkey(name))
            .unwrap()
            .unwrap();
        assert!(property.accessor && !property.enumerable && property.configurable);
        assert!(property.setter.is_none());
        let getter = property.getter.unwrap();
        let object = vm.get_object(id(&getter)).unwrap();
        assert!(matches!(&object.kind, ObjectKind::Builtin(actual) if actual == builtin));
        assert!(!builtin_metadata::is_constructor(builtin));
        assert!(
            vm.own_descriptor(id(&getter), &pkey("prototype"))
                .unwrap()
                .is_none()
        );
        for (field, value) in [
            ("name", JsValue::string(format!("get {name}"))),
            ("length", JsValue::Number(0.0)),
        ] {
            let descriptor = vm
                .own_descriptor(id(&getter), &pkey(field))
                .unwrap()
                .unwrap();
            assert_eq!(descriptor.value, value);
            assert!(!descriptor.writable && !descriptor.enumerable && descriptor.configurable);
        }
    }
}

#[test]
fn slot_getters_borrow_matcher_ignore_shadows_and_only_special_case_exact_prototype() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let regex = vm.new_regex(key("x"), key("gimsy")).unwrap();
    vm.own_set(id(&regex), key("global"), JsValue::Boolean(false))
        .unwrap();
    vm.own_set(id(&regex), key("source"), JsValue::string("shadow"))
        .unwrap();
    for name in ["global", "ignoreCase", "multiline", "sticky", "dotAll"] {
        let before = vm.stats.owned_heap_bytes;
        assert_eq!(
            get(
                &mut vm,
                &format!("RegExp.prototype.get {name}"),
                regex.clone()
            )
            .unwrap(),
            JsValue::Boolean(true)
        );
        assert_eq!(
            vm.stats.owned_heap_bytes, before,
            "flag getter copied retained matcher storage"
        );
    }
    for name in ["hasIndices", "unicode", "unicodeSets"] {
        assert_eq!(
            get(
                &mut vm,
                &format!("RegExp.prototype.get {name}"),
                regex.clone()
            )
            .unwrap(),
            JsValue::Boolean(false)
        );
    }
    assert_eq!(
        get(&mut vm, "RegExp.prototype.get source", regex).unwrap(),
        JsValue::string("x")
    );
    let prototype = JsValue::Object(vm.regex_prototype);
    let derived = vm
        .object(ObjectKind::Ordinary, Some(vm.regex_prototype))
        .unwrap();
    for (name, builtin) in ACCESSORS.into_iter().filter(|(name, _)| *name != "flags") {
        assert_eq!(
            get(&mut vm, builtin, prototype.clone()).unwrap(),
            if name == "source" {
                JsValue::string("(?:)")
            } else {
                JsValue::Undefined
            }
        );
        for value in [
            derived.clone(),
            JsValue::Null,
            JsValue::Undefined,
            JsValue::Number(1.0),
            JsValue::string("x"),
            JsValue::HostObject(1),
            JsValue::HostFunction("native".into()),
        ] {
            assert!(
                matches!(get(&mut vm, builtin, value), Err(Fault::Native(error)) if error.name == "TypeError")
            );
        }
    }
}

#[test]
fn display_source_handles_delimiters_line_terminators_escapes_and_lone_surrogates() {
    for (source, expected) in [
        (vec![], key("(?:)")),
        (key("/"), key(r"\/")),
        (key("[/]"), key("[/]")),
        (key(r"\/"), key(r"\/")),
        (vec![10, 13, 0x2028, 0x2029], key(r"\n\r\u2028\u2029")),
        (vec![92, 10, 92, 13], key(r"\n\r")),
        (vec![92, 92, 10], key(r"\\\n")),
        (vec![91, 10, 47, 93, 47], key(r"[\n/]\/")),
        (vec![0xd800, 47, 0xdc00], vec![0xd800, 92, 47, 0xdc00]),
        (key(r"\[/\]"), key(r"\[\/\]")),
    ] {
        assert_eq!(displayed(&source), expected, "source units {source:?}");
        assert_eq!(displayed(&source), displayed(&source));
    }
}

#[test]
fn escaped_source_preserves_admitted_matcher_semantics() {
    for source in [
        vec![],
        key("/"),
        key("[/]"),
        vec![10],
        vec![92, 10],
        vec![0x2028],
        vec![0xd800],
        key(r"a\/b"),
        key(r"[\]/]"),
        vec![92, 92, 10],
    ] {
        let original = Regex::new(source.clone(), &[]).unwrap();
        let escaped = Regex::new(displayed(&source), &[]).unwrap();
        for text in [
            vec![],
            key("/"),
            key("a/b"),
            vec![10],
            vec![92, 10],
            vec![0x2028],
            vec![0xd800],
            key("]"),
        ] {
            let actual = original
                .execute(&text, 0, 100_000)
                .unwrap()
                .0
                .map(|m| (m.start, m.end, m.captures));
            let expected = escaped
                .execute(&text, 0, 100_000)
                .unwrap()
                .0
                .map(|m| (m.start, m.end, m.captures));
            assert_eq!(actual, expected, "source={source:?}, text={text:?}");
        }
    }
}

#[test]
fn source_and_join_pre_admit_storage_and_meter_scanned_output() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let regex = vm.new_regex(vec![0x2028; 64], Vec::new()).unwrap();
    let before = vm.job_fuel;
    let source = get(&mut vm, "RegExp.prototype.get source", regex.clone()).unwrap();
    assert!(matches!(&source, JsValue::String(text) if text.len() == 384));
    assert!(vm.job_fuel - before >= 64 * 2 + 384);
    let ObjectKind::RegExp(matcher) = &vm.get_object(id(&regex)).unwrap().kind else {
        panic!("regex expected");
    };
    assert_eq!(matcher.source, vec![0x2028; 64]);
    vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 64;
    assert!(matches!(
        get(&mut vm, "RegExp.prototype.get source", regex),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.limits.fuel = vm.job_fuel + 8;
    assert!(matches!(
        vm.call_regexp_property(
            "[[regexp.toStringJoin]]",
            JsValue::Undefined,
            vec![JsValue::string("a long pattern"), JsValue::string("flags")],
            None,
            &mut Host
        ),
        Err(Fault::Fatal(JsError::Resource(_)))
    ));
    assert!(matches!(
        vm.call_regexp_property(
            "[[regexp.toStringJoin]]",
            JsValue::Undefined,
            vec![JsValue::Null],
            None,
            &mut Host
        ),
        Err(Fault::Fatal(JsError::Verification(_)))
    ));
}

#[test]
fn compile_mutates_only_slots_and_commits_before_readonly_last_index_failure() {
    let mut vm = JsRuntime::new(JsLimits::default());
    let regex = vm.new_regex(key("old"), Vec::new()).unwrap();
    vm.own_set(id(&regex), key("source"), JsValue::string("own source"))
        .unwrap();
    vm.define_accessor(
        id(&regex),
        key("flags"),
        Some(JsValue::HostFunction("never read".into())),
        None,
    )
    .unwrap();
    vm.get_object_mut(id(&regex)).unwrap().properties[0].writable = false;
    let before: Vec<_> = vm
        .get_object(id(&regex))
        .unwrap()
        .properties
        .iter()
        .map(|p| p.key.clone())
        .collect();
    assert!(
        matches!(vm.call_regexp_compile_builtin("[[regexp.compileApply]]", JsValue::Undefined,
        vec![regex.clone(), JsValue::string("new"), JsValue::string("is")], None, &mut Host), Err(Fault::Native(error)) if error.name == "TypeError")
    );
    assert_eq!(
        get(&mut vm, "RegExp.prototype.get source", regex.clone()).unwrap(),
        JsValue::string("new")
    );
    assert_eq!(
        get(&mut vm, "RegExp.prototype.get dotAll", regex.clone()).unwrap(),
        JsValue::Boolean(true)
    );
    let object = vm.get_object(id(&regex)).unwrap();
    assert_eq!(
        object
            .properties
            .iter()
            .map(|p| p.key.clone())
            .collect::<Vec<_>>(),
        before
    );
    assert_eq!(object.properties[1].value, JsValue::string("own source"));
    assert!(object.properties[2].accessor);
    assert!(
        matches!(vm.call_regexp_compile_builtin("[[regexp.compileApply]]", JsValue::Undefined,
        vec![regex.clone(), JsValue::string("["), JsValue::string("")], None, &mut Host), Err(Fault::Native(error)) if error.name == "SyntaxError")
    );
    assert_eq!(
        get(&mut vm, "RegExp.prototype.get source", regex).unwrap(),
        JsValue::string("new")
    );
}

#[test]
fn generic_helpers_are_verified_and_formatter_cache_remains_gc_rooted() {
    let mut vm = JsRuntime::new(JsLimits::default());
    for helper in [
        vm.regexp_flags_helper().unwrap(),
        vm.regexp_to_string_helper().unwrap(),
    ] {
        let ObjectKind::Function { program, .. } = vm.get_object(id(&helper)).unwrap().kind else {
            panic!("trusted helper function expected");
        };
        assert!(verify_js(&vm.programs[program as usize]).is_ok());
    }
    let formatter = vm.regexp_to_string_intrinsic().unwrap();
    vm.collect();
    assert!(vm.get_object(id(&formatter)).is_ok());
    assert_eq!(vm.regexp_to_string_intrinsic().unwrap(), formatter);
}
