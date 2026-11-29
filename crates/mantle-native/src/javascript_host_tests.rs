//! Direct host contract tests; VM integration is covered by javascript_tests.
use super::*;

fn host() -> WebHost {
    Javascript::new(
        Rc::new(RefCell::new(
            Document::parse(
                "https://example.test/events",
                "<div id=outer><button id=inner>Test</button></div>",
            )
            .unwrap(),
        )),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new([0.0, 0.0, 640.0, 480.0])),
        SourceTrust::TrustedFixture,
    )
    .unwrap()
    .host
}
fn named(host: &mut WebHost, name: &str) -> JsValue {
    let node = host.document.borrow().find(name).unwrap();
    host.node_value(node).unwrap()
}
fn listen(host: &mut WebHost, target: &JsValue, name: &str, capture: bool) {
    host.call(
        "addEventListener",
        target,
        &[
            JsValue::string("click"),
            JsValue::HostFunction(name.into()),
            JsValue::Boolean(capture),
        ],
    )
    .unwrap();
}
fn property(host: &mut WebHost, object: &JsValue, key: &str) -> JsValue {
    let JsValue::HostObject(id) = object else {
        panic!("native object required")
    };
    host.get(*id, &key.encode_utf16().collect::<Vec<_>>())
        .unwrap()
}
fn set_native(host: &mut WebHost, object: &JsValue, key: &str, value: JsValue) {
    let JsValue::HostObject(id) = object else {
        panic!("native object required")
    };
    host.set(*id, &key.encode_utf16().collect::<Vec<_>>(), value)
        .unwrap();
}
fn input(host: &mut WebHost, kind: &str) -> JsValue {
    let input = host
        .call(
            "createElement",
            &JsValue::Undefined,
            &[JsValue::string("input")],
        )
        .unwrap();
    set_native(host, &input, "type", JsValue::string(kind));
    input
}
fn run_native(source: &str) -> JsValue {
    let mut js = Javascript::new(
        Rc::new(RefCell::new(
            Document::parse("https://example.test/input", "<p>Inputs</p>").unwrap(),
        )),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new([0.0, 0.0, 640.0, 480.0])),
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    js.runtime
        .install(
            compile(
                "https://example.test/input.js",
                source,
                SourceTrust::TrustedFixture,
            )
            .unwrap(),
        )
        .unwrap();
    for _ in 0..1000 {
        if js.runtime.is_idle() {
            return js.runtime.get_global("result");
        }
        js.runtime.run(&mut js.host).unwrap();
    }
    panic!("input test failed to finish within bounded VM slice count");
}

#[test]
fn native_optional_language_probes_distinguish_unsupported_from_syntax() {
    assert_eq!(
        run_native(
            "var names=[];try{eval('var probe = @decorator class {};');}catch(e){names.push(e.name);}try{eval('var = ;');}catch(e){names.push(e.name);}try{eval('var s=\"'+String.fromCharCode(55296)+String.fromCodePoint(0xFD800)+'\";');}catch(e){names.push(e.name);}var result=names.join(',');",
        ),
        JsValue::string("UnsupportedError,SyntaxError,UnsupportedError")
    );
}

#[test]
fn native_eval_source_keeps_unpaired_surrogates() {
    assert_eq!(
        run_native(
            "var lone=String.fromCharCode(55296);var names=[];try{eval('var probe='+lone+';');}catch(e){names.push(e.name);}var f=eval('(function(){return \"a'+lone+'\";})');var s=f();var result=names.join()==='SyntaxError'&&s.length===2&&s.charCodeAt(1)===55296&&f.toString()==='function(){return \"a'+lone+'\";}';",
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn native_function_compiler_preserves_fragments_and_argument_conversion_order() {
    assert_eq!(
        run_native(
            r#"
        var log='',marker={},count=0,touched=0;
        try{Function({toString:function(){log+='p';return ')';}},{toString:function(){log+='b';throw marker;}});}catch(e){if(e===marker&&log==='pb')count++;}
        try{Function('}); touched=1; (function anonymous(){');}catch(e){if(e instanceof SyntaxError&&touched===0)count++;}
        var f=Function('a // trailing','return a+1;');
        var result=count===2&&f(41)===42;
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn native_function_compiler_distinguishes_missing_translation_from_syntax() {
    assert_eq!(
        run_native(
            "var names=[];try{Function('return @decorator class {};');}catch(e){names.push(e.name);}try{Function(')');}catch(e){names.push(e.name);}var result=names.join(',');"
        ),
        JsValue::string("UnsupportedError,SyntaxError")
    );
}

#[test]
fn native_dynamic_compiler_preserves_strict_eval_context() {
    assert_eq!(
        run_native(
            "var result=(function(){'use strict';var outer=40;var answer=eval('var local=2;outer+local');var rejected=false;try{eval('with({}){}');}catch(e){rejected=e instanceof SyntaxError;}return answer===42&&typeof local==='undefined'&&rejected&&Function('return this')()===globalThis;})();",
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn query_collections_are_static_but_nodes_keep_live_identity() {
    assert_eq!(
        run_native(
            r#"
        var parent = document.createElement('section');
        parent.innerHTML = '<p id="a" class="pick">A</p><p id="b">B</p>';
        document.body.append(parent);
        var a = parent.querySelector('.pick');
        var list = parent.querySelectorAll('p');
        var live = parent.children;
        a.remove();
        var result = list.length === 2 && list[0] === a && list.item(0) === a
            && list.item(10) === null && list[10] === undefined && live.length === 1
            && !a.isConnected && a.ownerDocument === document
            && parent.querySelector('#a') === null && parent.querySelectorAll('.pick').length === 0;
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn generated_content_uses_live_classes_and_variadic_text_nodes() {
    assert_eq!(
        run_native(
            r#"
        var parent = document.createElement('main');
        var child = document.createElement('button');
        var classes = child.classList;
        child.className = 'first   second first';
        classes.add('third', 'fourth');
        var unique = classes.length === 4 && classes.contains('first');
        classes.replace('first', 'third');
        var ordered = classes.value === 'third second fourth';
        classes.toggle('fourth', false); classes.toggle('active', true);
        parent.append('before', child, 42);
        child.append('Click'); document.body.prepend(parent);
        var built = parent.firstElementChild === child && parent.childElementCount === 1
            && parent.textContent === 'beforeClick42' && child.closest('main') === parent
            && child.matches('button.active') && parent.contains(child);
        child.replaceWith('replacement');
        var removed = !child.isConnected && parent.textContent === 'beforereplacement42';
        parent.replaceChildren(child, 'last');
        var result = unique && ordered && built && removed && classes === child.classList
            && parent.textContent === 'Clicklast' && parent.hasChildNodes();
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn class_list_noop_toggle_and_missing_replace_preserve_raw_attribute_and_layout() {
    let mut host = host();
    let element = named(&mut host, "inner");
    let classes = property(&mut host, &element, "classList");
    host.dirty.set(false);
    for (method, args, expected) in [
        (
            "classList.toggle",
            vec![JsValue::string("absent"), JsValue::Boolean(false)],
            false,
        ),
        (
            "classList.replace",
            vec![JsValue::string("absent"), JsValue::string("replacement")],
            false,
        ),
    ] {
        assert_eq!(
            host.call(method, &classes, &args).unwrap(),
            JsValue::Boolean(expected)
        );
        assert_eq!(
            host.call("getAttribute", &element, &[JsValue::string("class")])
                .unwrap(),
            JsValue::Null
        );
        assert!(!host.dirty.get());
    }
    set_native(
        &mut host,
        &element,
        "className",
        JsValue::string("  first   second first  "),
    );
    host.dirty.set(false);
    assert_eq!(
        host.call(
            "classList.toggle",
            &classes,
            &[JsValue::string("first"), JsValue::Boolean(true)]
        )
        .unwrap(),
        JsValue::Boolean(true)
    );
    assert_eq!(
        host.call(
            "classList.replace",
            &classes,
            &[JsValue::string("missing"), JsValue::string("third")]
        )
        .unwrap(),
        JsValue::Boolean(false)
    );
    assert_eq!(
        property(&mut host, &element, "className"),
        JsValue::string("  first   second first  ")
    );
    assert!(!host.dirty.get());
}

#[test]
fn adding_many_unique_class_tokens_charges_work_and_preserves_insertion_order() {
    let mut host = host();
    let element = named(&mut host, "inner");
    let classes = property(&mut host, &element, "classList");
    let tokens = (0..1000)
        .map(|i| JsValue::string(format!("token{i}")))
        .collect::<Vec<_>>();
    host.take_charged_units();
    host.call("classList.add", &classes, &tokens).unwrap();
    let charged = host.take_charged_units();
    assert!(
        charged >= 1000 * 7,
        "unique insertions must charge their token work: {charged}"
    );
    assert_eq!(
        property(&mut host, &classes, "length"),
        JsValue::Number(1000.0)
    );
    assert_eq!(
        host.call("classList.item", &classes, &[JsValue::Number(999.0)])
            .unwrap(),
        JsValue::string("token999")
    );
    host.call("classList.add", &classes, &tokens).unwrap();
    assert_eq!(
        property(&mut host, &classes, "length"),
        JsValue::Number(1000.0)
    );
}

#[test]
fn class_list_argument_bytes_are_bounded_before_mutation() {
    let mut host = host();
    let element = named(&mut host, "inner");
    let classes = property(&mut host, &element, "classList");
    let repeated = JsValue::string("a".repeat(32_768));
    host.dirty.set(false);
    let failure = host
        .call(
            "classList.add",
            &classes,
            &[repeated.clone(), repeated.clone(), repeated],
        )
        .unwrap_err();
    assert!(failure.resource);
    assert_eq!(
        host.call("getAttribute", &element, &[JsValue::string("class")])
            .unwrap(),
        JsValue::Null
    );
    assert!(!host.dirty.get());
}

#[test]
fn dom_collection_numeric_properties_are_enumerable_own_properties() {
    assert_eq!(
        run_native(
            r#"
        var root=document.createElement('div'); root.innerHTML='<p></p><p></p>';
        root.className='a b';
        var nodes=root.querySelectorAll('p');
        var result=Object.keys(nodes).join(',')==='0,1'
            && Object.prototype.hasOwnProperty.call(nodes,'0')
            && Object.keys(root.children).join(',')==='0,1'
            && Object.keys(root.classList).join(',')==='0,1'
            && Object.prototype.hasOwnProperty.call(root.classList,'1');
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn dom_token_whitespace_and_index_keys_follow_dom_rules() {
    assert_eq!(
        run_native(
            r#"
        var root=document.createElement('div'); root.innerHTML='<p></p><p></p>';
        root.className='one\u000btwo third';
        var classes=root.classList; classes.add('four\u000bfive');
        var nodes=root.querySelectorAll('p');
        var valid=classes.length===3 && classes.contains('one\u000btwo')
            && classes.contains('four\u000bfive') && classes['01']===undefined
            && classes['+1']===undefined && nodes['01']===undefined;
        classes['01']='custom';nodes['01']='custom';
        var result=valid && classes['01']==='custom' && nodes['01']==='custom';
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn generated_content_rejects_oversized_strings_before_mutation() {
    let mut host = host();
    let element = named(&mut host, "inner");
    let oversized = JsValue::string("x".repeat(131_072));
    for method in [
        "querySelector",
        "querySelectorAll",
        "matches",
        "closest",
        "append",
        "prepend",
        "replaceChildren",
    ] {
        let failure = host
            .call(method, &element, std::slice::from_ref(&oversized))
            .unwrap_err();
        assert!(failure.resource, "{method}");
    }
    let classes = property(&mut host, &element, "classList");
    assert!(
        host.call("classList.add", &classes, &[oversized])
            .unwrap_err()
            .resource
    );
    assert_eq!(
        property(&mut host, &element, "textContent"),
        JsValue::string("Test")
    );
}

#[test]
fn selector_and_token_errors_do_not_silently_change_the_tree() {
    assert_eq!(
        run_native(
            r#"
        var parent=document.createElement('div');parent.innerHTML='<p class="keep"></p>';
        var child=parent.firstChild;var errors=0;
        try { parent.querySelectorAll('p, :unknown'); } catch(e) { if(e.name==='SyntaxError') errors++; }
        try { child.classList.add('valid','bad token'); } catch(e) { if(e.name==='InvalidCharacterError') errors++; }
        try { child.append('temporary',parent); } catch(e) { errors++; }
        var result=errors===3 && child.className==='keep' && parent.firstChild===child && child.textContent==='';
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn native_queries_charge_owned_snapshots_and_reject_unsupported_namespaces() {
    let mut host = host();
    let root = host.document.borrow().web_root();
    let document = host.node_value(root).unwrap();
    let before = host.retained_bytes();
    let nodes = host
        .call("querySelectorAll", &document, &[JsValue::string("*")])
        .unwrap();
    assert!(host.retained_bytes() > before);
    assert!(host.take_charged_units() > 0);
    assert!(property(&mut host, &nodes, "length").as_number().unwrap() > 0.0);
    let error = host
        .call(
            "querySelector",
            &document,
            &[JsValue::string("x".repeat(1025))],
        )
        .unwrap_err();
    assert!(error.resource);
    let error = host
        .call(
            "createElementNS",
            &document,
            &[
                JsValue::string("http://www.w3.org/2000/svg"),
                JsValue::string("svg"),
            ],
        )
        .unwrap_err();
    assert_eq!(error.name, "NotSupportedError");
    let html = host
        .call(
            "createElementNS",
            &document,
            &[
                JsValue::string("http://www.w3.org/1999/xhtml"),
                JsValue::string("article"),
            ],
        )
        .unwrap();
    assert_eq!(
        property(&mut host, &html, "localName"),
        JsValue::string("article")
    );
}

#[test]
fn script_nomodule_and_type_are_reflected_without_claiming_other_elements() {
    assert_eq!(
        run_native(
            r#"
        var script=document.createElement('script');
        var initial=script.noModule===false && script.type==='';
        script.noModule='false';script.type='module';
        var enabled=script.hasAttribute('nomodule') && script.noModule===true && script.type==='module';
        script.noModule=false;
        var result=initial && enabled && !script.hasAttribute('nomodule')
            && !('noModule' in document.createElement('div'));
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn numeric_dom_strings_use_javascript_zero_and_infinity_spellings() {
    let mut host = host();
    let target = named(&mut host, "inner");
    let JsValue::HostObject(id) = target else {
        panic!("native object required")
    };
    let key = "textContent".encode_utf16().collect::<Vec<_>>();
    for (value, expected) in [
        (-0.0, "0"),
        (0.0, "0"),
        (f64::INFINITY, "Infinity"),
        (f64::NEG_INFINITY, "-Infinity"),
        (f64::NAN, "NaN"),
    ] {
        host.set(id, &key, JsValue::Number(value)).unwrap();
        assert_eq!(host.get(id, &key).unwrap(), JsValue::string(expected));
    }
}

#[test]
fn capture_target_and_bubble_have_shared_event_and_precise_receivers() {
    let mut host = host();
    let outer = named(&mut host, "outer");
    let inner = named(&mut host, "inner");
    listen(&mut host, &outer, "outer-capture", true);
    listen(&mut host, &outer, "outer-bubble", false);
    listen(&mut host, &inner, "inner-bubble", false);
    listen(&mut host, &inner, "inner-capture", true);
    let node = host.node_id(&inner).unwrap();
    host.dispatch(node, "click", "").unwrap();
    let mut event = None;
    for (function, receiver, phase) in [
        ("outer-capture", outer.clone(), 1.0),
        ("inner-capture", inner.clone(), 2.0),
        ("inner-bubble", inner.clone(), 2.0),
        ("outer-bubble", outer.clone(), 3.0),
    ] {
        let callback = host.next_callback().unwrap();
        assert_eq!(callback.function, JsValue::HostFunction(function.into()));
        assert_eq!(callback.this, receiver);
        let current = callback.args[0].clone();
        if let Some(previous) = &event {
            assert_eq!(previous, &current);
        }
        event = Some(current.clone());
        assert_eq!(property(&mut host, &current, "target"), inner);
        assert_eq!(property(&mut host, &current, "currentTarget"), receiver);
        assert_eq!(
            property(&mut host, &current, "eventPhase"),
            JsValue::Number(phase)
        );
        host.finish_callback();
        assert_eq!(
            property(&mut host, &current, "currentTarget"),
            JsValue::Null
        );
        assert_eq!(
            property(&mut host, &current, "eventPhase"),
            JsValue::Number(0.0)
        );
    }
    assert!(host.next_callback().is_none());
}

#[test]
fn stop_propagation_finishes_current_target_without_revisiting_it_during_bubble() {
    let mut host = host();
    let outer = named(&mut host, "outer");
    let inner = named(&mut host, "inner");
    listen(&mut host, &outer, "stopper", true);
    listen(&mut host, &outer, "same-target", true);
    listen(&mut host, &outer, "must-not-bubble", false);
    listen(&mut host, &inner, "must-not-reach-target", false);
    let node = host.node_id(&inner).unwrap();
    host.dispatch(node, "click", "").unwrap();
    let callback = host.next_callback().unwrap();
    host.call("stopPropagation", &callback.args[0], &[])
        .unwrap();
    host.finish_callback();
    assert_eq!(
        host.next_callback().unwrap().function,
        JsValue::HostFunction("same-target".into())
    );
    host.finish_callback();
    assert!(host.next_callback().is_none());
}

#[test]
fn immediate_propagation_and_default_prevention_are_visible_on_same_event() {
    let mut host = host();
    let inner = named(&mut host, "inner");
    listen(&mut host, &inner, "first", false);
    listen(&mut host, &inner, "second", false);
    let node = host.node_id(&inner).unwrap();
    host.dispatch(node, "click", "").unwrap();
    let callback = host.next_callback().unwrap();
    let event = &callback.args[0];
    host.call("preventDefault", event, &[]).unwrap();
    assert_eq!(
        property(&mut host, event, "defaultPrevented"),
        JsValue::Boolean(true)
    );
    host.call("stopImmediatePropagation", event, &[]).unwrap();
    host.finish_callback();
    assert!(host.next_callback().is_none());
}

#[test]
fn listener_identity_includes_capture_and_option_objects_fail_explicitly() {
    let mut host = host();
    let inner = named(&mut host, "inner");
    listen(&mut host, &inner, "same", false);
    listen(&mut host, &inner, "same", true);
    listen(&mut host, &inner, "same", false);
    host.call(
        "removeEventListener",
        &inner,
        &[
            JsValue::string("click"),
            JsValue::HostFunction("same".into()),
            JsValue::Boolean(true),
        ],
    )
    .unwrap();
    assert!(
        host.call(
            "addEventListener",
            &inner,
            &[
                JsValue::string("click"),
                JsValue::HostFunction("options".into()),
                JsValue::Object(1)
            ]
        )
        .unwrap_err()
        .message
        .contains("unsupported")
    );
    let node = host.node_id(&inner).unwrap();
    host.dispatch(node, "click", "").unwrap();
    assert_eq!(
        host.next_callback().unwrap().function,
        JsValue::HostFunction("same".into())
    );
    host.finish_callback();
    assert!(host.next_callback().is_none());
}

#[test]
fn host_retained_bytes_and_utf16_property_names_have_fatal_limits() {
    let mut host = host();
    let JsValue::HostObject(inner) = named(&mut host, "inner") else {
        unreachable!()
    };
    let too_long = vec![65; 4097];
    assert!(
        host.set(inner, &too_long, JsValue::Null)
            .unwrap_err()
            .resource
    );
    assert!(host.get(inner, &too_long).unwrap_err().resource);
    assert!(host.delete(inner, &too_long).unwrap_err().resource);
    for key in ["first", "second", "third"] {
        host.set(
            inner,
            &key.encode_utf16().collect::<Vec<_>>(),
            JsValue::String(vec![65; 1024 * 1024].into()),
        )
        .unwrap();
    }
    let fourth = "fourth".encode_utf16().collect::<Vec<_>>();
    assert!(
        host.set(
            inner,
            &fourth,
            JsValue::String(vec![65; 1024 * 1024].into())
        )
        .unwrap_err()
        .resource
    );
    assert_eq!(host.get(inner, &fourth).unwrap(), JsValue::Undefined);
    host.delete(inner, &"first".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    host.set(
        inner,
        &fourth,
        JsValue::String(vec![65; 1024 * 1024].into()),
    )
    .unwrap();
}

#[test]
fn native_quota_reservations_amortize_scans_without_discounting_live_state() {
    let mut host = host();
    host.take_charged_units();
    let initial_reconciliations = host.quota_reconciliations.get();
    for _ in 0..3000 {
        host.allocate(NativeObject::Navigator).unwrap();
    }
    let work = host.take_charged_units();
    let reconciliations = host.quota_reconciliations.get() - initial_reconciliations;
    assert!(reconciliations > 0 && reconciliations < 20);
    assert!(work < 100_000, "full scans must be amortized: {work}");
    assert!(host.retained_upper_bound() >= host.retained_bytes());
    assert!(host.retained_bytes() < HOST_BYTES);
    // Failed prospective replacements never discount the value they intended
    // to release. A later unrelated allocation remains safely admitted.
    let before = host.retained_upper_bound();
    host.reserve_replacing(128, 256).unwrap();
    assert!(host.retained_upper_bound() >= before);
    assert!(host.retained_upper_bound() >= host.retained_bytes());
}

#[test]
fn native_quota_cache_includes_every_growing_container_and_external_sources() {
    let mut host = host();
    let target = named(&mut host, "inner");
    let JsValue::HostObject(id) = target else {
        unreachable!()
    };
    host.set(
        id,
        &"property".encode_utf16().collect::<Vec<_>>(),
        JsValue::string("value"),
    )
    .unwrap();
    listen(&mut host, &target, "listener", false);
    host.queue_event(host.node_id(&target).unwrap(), "click", "Enter")
        .unwrap();
    host.call(
        "setTimeout",
        &JsValue::Undefined,
        &[
            JsValue::HostFunction("callback".into()),
            JsValue::Number(0.0),
            JsValue::string("argument"),
        ],
    )
    .unwrap();
    host.call(
        "console.log",
        &JsValue::Undefined,
        &[JsValue::string("message")],
    )
    .unwrap();
    host.get(id, &"style".encode_utf16().collect::<Vec<_>>())
        .unwrap();
    assert!(host.retained_upper_bound() >= host.retained_bytes());
    host.poll_timers().unwrap();
    host.dispatch(host.node_id(&target).unwrap(), "click", "Enter")
        .unwrap();
    assert!(host.retained_upper_bound() >= host.retained_bytes());
    host.set_external_bytes(8192);
    host.reserve(0).unwrap();
    assert_eq!(host.retained_upper_bound(), host.retained_bytes());
    host.set_external_bytes(HOST_BYTES);
    assert!(host.reserve(0).unwrap_err().resource);
}

#[test]
fn queued_callback_receivers_remain_gc_roots() {
    let mut host = host();
    host.callbacks.push_back(Callback {
        function: JsValue::Object(123),
        this: JsValue::Object(456),
        args: vec![JsValue::Object(789)],
        event: None,
    });
    let roots = host.roots();
    for id in [123, 456, 789] {
        assert!(roots.contains(&JsValue::Object(id)));
    }
}

#[test]
fn window_document_and_node_listeners_have_distinct_receivers() {
    let mut host = host();
    let window = host.window.clone();
    let root = host.document.borrow().web_root();
    let document = host.node_value(root).unwrap();
    let inner = named(&mut host, "inner");
    listen(&mut host, &window, "window-capture", true);
    listen(&mut host, &document, "document-capture", true);
    listen(&mut host, &inner, "target", false);
    listen(&mut host, &document, "document-bubble", false);
    listen(&mut host, &window, "window-bubble", false);
    let node = host.node_id(&inner).unwrap();
    host.dispatch(node, "click", "").unwrap();
    for (name, receiver) in [
        ("window-capture", window.clone()),
        ("document-capture", document.clone()),
        ("target", inner.clone()),
        ("document-bubble", document.clone()),
        ("window-bubble", window),
    ] {
        let callback = host.next_callback().unwrap();
        assert_eq!(callback.function, JsValue::HostFunction(name.into()));
        assert_eq!(callback.this, receiver);
        assert_eq!(
            property(&mut host, &callback.args[0], "currentTarget"),
            receiver
        );
        assert_eq!(property(&mut host, &callback.args[0], "target"), inner);
        host.finish_callback();
    }
    assert!(host.next_callback().is_none());
}

#[test]
fn window_load_uses_window_receiver_and_document_legacy_target() {
    let mut host = host();
    let window = host.window.clone();
    let root = host.document.borrow().web_root();
    let document = host.node_value(root).unwrap();
    for (target, name) in [(&window, "window-load"), (&document, "document-load")] {
        host.call(
            "addEventListener",
            target,
            &[JsValue::string("load"), JsValue::HostFunction(name.into())],
        )
        .unwrap();
    }
    host.dispatch(root, "load", "").unwrap();
    let callback = host.next_callback().unwrap();
    assert_eq!(
        callback.function,
        JsValue::HostFunction("window-load".into())
    );
    assert_eq!(callback.this, window);
    assert_eq!(property(&mut host, &callback.args[0], "target"), document);
    assert_eq!(
        property(&mut host, &callback.args[0], "currentTarget"),
        window
    );
    assert_eq!(
        property(&mut host, &callback.args[0], "eventPhase"),
        JsValue::Number(2.0)
    );
    host.finish_callback();
    assert!(host.next_callback().is_none());
}

#[test]
fn lone_surrogate_dom_keys_and_strings_fail_without_replacement_or_mutation() {
    let mut host = host();
    let inner = named(&mut host, "inner");
    let JsValue::HostObject(id) = inner else {
        unreachable!()
    };
    host.set(id, &[0xfffd], JsValue::Number(7.0)).unwrap();
    for key in [[0xd800], [0xd801], [0xdc00]] {
        let error = host.set(id, &key, JsValue::Number(9.0)).unwrap_err();
        assert_eq!(error.name, "TypeError");
        assert!(error.message.contains("lone surrogates"));
        assert!(host.get(id, &key).is_err());
        assert!(host.delete(id, &key).is_err());
    }
    assert_eq!(host.get(id, &[0xfffd]).unwrap(), JsValue::Number(7.0));
    let invalid = JsValue::String(vec![0xd800].into());
    assert!(
        host.set(
            id,
            &"textContent".encode_utf16().collect::<Vec<_>>(),
            invalid.clone()
        )
        .is_err()
    );
    assert!(
        host.call("setAttribute", &inner, &[JsValue::string("title"), invalid])
            .is_err()
    );
    assert_eq!(
        property(&mut host, &inner, "textContent"),
        JsValue::string("Test")
    );
    assert_eq!(property(&mut host, &inner, "title"), JsValue::string(""));
    host.set(
        id,
        &"title".encode_utf16().collect::<Vec<_>>(),
        JsValue::String(vec![0xd83d, 0xde00].into()),
    )
    .unwrap();
    assert_eq!(property(&mut host, &inner, "title"), JsValue::string("😀"));
}

fn flush_events(host: &mut WebHost) {
    host.poll_image_events().unwrap();
    while let Some((node, kind, key)) = host.pending_events.pop_front() {
        host.dispatch(node, &kind, &key).unwrap();
    }
}
fn image(host: &mut WebHost) -> JsValue {
    host.call("Image", &JsValue::Undefined, &[]).unwrap()
}
fn set_src(host: &mut WebHost, image: &JsValue, source: &str) {
    let JsValue::HostObject(id) = image else {
        unreachable!()
    };
    host.set(
        *id,
        &"src".encode_utf16().collect::<Vec<_>>(),
        JsValue::string(source),
    )
    .unwrap();
}
fn set_image_handler(host: &mut WebHost, image: &JsValue, event: &str) {
    let JsValue::HostObject(id) = image else {
        unreachable!()
    };
    host.set(
        *id,
        &format!("on{event}").encode_utf16().collect::<Vec<_>>(),
        JsValue::HostFunction(event.into()),
    )
    .unwrap();
}

#[test]
fn detached_png_requests_publish_real_dimensions_and_defer_completion() {
    let mut host = host();
    let image = image(&mut host);
    let node = host.node_id(&image).unwrap();
    assert_eq!(
        property(&mut host, &image, "complete"),
        JsValue::Boolean(true)
    );
    set_src(&mut host, &image, "data:image/png;base64,AA==");
    assert!(!host.document.borrow().web_is_connected(node));
    assert_eq!(
        property(&mut host, &image, "complete"),
        JsValue::Boolean(false)
    );
    assert_eq!(
        property(&mut host, &image, "naturalWidth"),
        JsValue::Number(0.0)
    );
    let resource = host.requests.pop().unwrap();
    assert_eq!(resource.kind, "image");
    assert_eq!(resource.node, node);
    assert!(resource.request > 0);
    set_image_handler(&mut host, &image, "load");
    host.provide_image(node, resource.request, 2, 3, None)
        .unwrap();
    assert!(host.callbacks.is_empty());
    assert_eq!(
        property(&mut host, &image, "complete"),
        JsValue::Boolean(true)
    );
    assert_eq!(
        property(&mut host, &image, "naturalWidth"),
        JsValue::Number(2.0)
    );
    assert_eq!(
        property(&mut host, &image, "naturalHeight"),
        JsValue::Number(3.0)
    );
    flush_events(&mut host);
    let callback = host.next_callback().unwrap();
    assert_eq!(callback.function, JsValue::HostFunction("load".into()));
    assert_eq!(callback.this, image);
}

#[test]
fn image_source_revisions_cancel_queued_events_and_ignore_late_completions() {
    let mut host = host();
    let image = image(&mut host);
    let node = host.node_id(&image).unwrap();
    set_image_handler(&mut host, &image, "load");
    set_src(&mut host, &image, "a.png");
    let first = host.requests.pop().unwrap().request;
    host.provide_image(node, first, 1, 1, None).unwrap();
    flush_events(&mut host);
    assert!(!host.callbacks.is_empty());
    set_src(&mut host, &image, "b.png");
    let second = host.requests.pop().unwrap().request;
    assert_ne!(first, second);
    assert!(host.callbacks.is_empty());
    host.provide_image(node, first, 100, 100, None).unwrap();
    assert_eq!(
        property(&mut host, &image, "naturalWidth"),
        JsValue::Number(0.0)
    );
    assert_eq!(
        property(&mut host, &image, "complete"),
        JsValue::Boolean(false)
    );
    assert!(host.provide_image(node, second, 4000, 4000, None).is_err());
    assert_eq!(
        property(&mut host, &image, "complete"),
        JsValue::Boolean(false)
    );
    host.provide_image(node, second, 9, 10, None).unwrap();
    host.provide_image(node, second, 99, 99, None).unwrap();
    assert_eq!(
        property(&mut host, &image, "naturalWidth"),
        JsValue::Number(9.0)
    );
    assert_eq!(
        property(&mut host, &image, "naturalHeight"),
        JsValue::Number(10.0)
    );
}

#[test]
fn unsupported_image_format_errors_wait_for_handler_assignment() {
    let mut host = host();
    let image = image(&mut host);
    set_src(&mut host, &image, "data:image/webp;base64,AAAA");
    assert!(host.requests.is_empty());
    assert!(host.callbacks.is_empty());
    set_image_handler(&mut host, &image, "error");
    flush_events(&mut host);
    assert_eq!(
        host.next_callback().unwrap().function,
        JsValue::HostFunction("error".into())
    );
    assert_eq!(
        property(&mut host, &image, "naturalWidth"),
        JsValue::Number(0.0)
    );
    assert_eq!(
        property(&mut host, &image, "complete"),
        JsValue::Boolean(true)
    );
}

#[test]
fn parser_future_image_completions_wait_for_dom_exposure() {
    let document = Rc::new(RefCell::new(
        Document::parse(
            "https://example.test/page",
            "<script>var x=1;</script><img id=png src=image.png>",
        )
        .unwrap(),
    ));
    let node = document.borrow().find("png").unwrap();
    let mut js = Javascript::new(
        document.clone(),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new([0.0, 0.0, 640.0, 480.0])),
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    js.provide_image(node, 0, 3, 4, None).unwrap();
    js.host.poll_image_events().unwrap();
    assert!(js.host.pending_events.is_empty());
    document.borrow_mut().finish_parser().unwrap();
    js.host.poll_image_events().unwrap();
    assert_eq!(
        js.host.pending_events.pop_front(),
        Some((node, "load".into(), String::new()))
    );
}

#[test]
fn unsupported_input_types_reflect_text_without_advertising_native_controls() {
    let mut host = host();
    let element = host
        .call(
            "createElement",
            &JsValue::Undefined,
            &[JsValue::string("input")],
        )
        .unwrap();
    let JsValue::HostObject(id) = element else {
        unreachable!()
    };
    for kind in ["range", "date", "color", "hidden", "number", "password"] {
        host.set(
            id,
            &"type".encode_utf16().collect::<Vec<_>>(),
            JsValue::string(kind),
        )
        .unwrap();
        assert_eq!(
            property(&mut host, &element, "type"),
            JsValue::string("text")
        );
        assert_eq!(
            host.call("getAttribute", &element, &[JsValue::string("type")])
                .unwrap(),
            JsValue::string(kind)
        );
    }
    host.set(
        id,
        &"type".encode_utf16().collect::<Vec<_>>(),
        JsValue::string("CHECKBOX"),
    )
    .unwrap();
    assert_eq!(
        property(&mut host, &element, "type"),
        JsValue::string("checkbox")
    );
}

#[test]
fn common_input_types_have_sanitized_live_values_and_independent_defaults() {
    let mut host = host();
    for kind in ["text", "SEARCH", "tel", "url", "email"] {
        let input = input(&mut host, kind);
        assert_eq!(
            property(&mut host, &input, "type"),
            JsValue::string(kind.to_ascii_lowercase())
        );
        set_native(
            &mut host,
            &input,
            "defaultValue",
            JsValue::string("initial"),
        );
        assert_eq!(
            property(&mut host, &input, "value"),
            JsValue::string("initial")
        );
        set_native(
            &mut host,
            &input,
            "value",
            JsValue::string(" \tfirst\r\nlast \t"),
        );
        assert_eq!(
            property(&mut host, &input, "value"),
            JsValue::string(if matches!(kind, "url" | "email") {
                "firstlast"
            } else {
                " \tfirstlast \t"
            })
        );
        set_native(
            &mut host,
            &input,
            "defaultValue",
            JsValue::string("changed"),
        );
        assert_eq!(
            property(&mut host, &input, "defaultValue"),
            JsValue::string("changed")
        );
        assert_ne!(
            property(&mut host, &input, "value"),
            JsValue::string("changed")
        );
        set_native(&mut host, &input, "value", JsValue::Null);
        assert_eq!(property(&mut host, &input, "value"), JsValue::string(""));
    }
    let unsupported = input(&mut host, "color");
    set_native(&mut host, &unsupported, "value", JsValue::string("foobar"));
    assert_eq!(
        property(&mut host, &unsupported, "value"),
        JsValue::string("foobar")
    );
}

#[test]
fn input_boolean_properties_reflect_attribute_presence_without_leaking_to_other_nodes() {
    let mut host = host();
    let input = input(&mut host, "text");
    let button = named(&mut host, "inner");
    for (key, attribute) in [
        ("required", "required"),
        ("multiple", "multiple"),
        ("readOnly", "readonly"),
        ("disabled", "disabled"),
    ] {
        assert_eq!(property(&mut host, &input, key), JsValue::Boolean(false));
        // The string "false" remains truthy, as WebIDL boolean conversion requires.
        set_native(&mut host, &input, key, JsValue::string("false"));
        assert_eq!(property(&mut host, &input, key), JsValue::Boolean(true));
        assert_eq!(
            host.call("getAttribute", &input, &[JsValue::string(attribute)])
                .unwrap(),
            JsValue::string("")
        );
        set_native(&mut host, &input, key, JsValue::Boolean(false));
        assert_eq!(
            host.call("getAttribute", &input, &[JsValue::string(attribute)])
                .unwrap(),
            JsValue::Null
        );
        assert_eq!(property(&mut host, &button, key), JsValue::Undefined);
    }
    set_native(
        &mut host,
        &input,
        "placeholder",
        JsValue::string("Your address"),
    );
    assert_eq!(
        property(&mut host, &input, "placeholder"),
        JsValue::string("Your address")
    );
}

#[test]
fn input_validity_is_live_stable_and_cannot_be_replaced_by_expandos() {
    let mut host = host();
    let input = input(&mut host, "email");
    let validity = property(&mut host, &input, "validity");
    assert_eq!(property(&mut host, &input, "validity"), validity);
    assert_eq!(
        property(&mut host, &validity, "valid"),
        JsValue::Boolean(true)
    );
    set_native(&mut host, &input, "required", JsValue::Boolean(true));
    assert_eq!(
        property(&mut host, &validity, "valueMissing"),
        JsValue::Boolean(true)
    );
    set_native(&mut host, &input, "value", JsValue::string("bad"));
    assert_eq!(
        property(&mut host, &validity, "typeMismatch"),
        JsValue::Boolean(true)
    );
    set_native(&mut host, &input, "multiple", JsValue::Boolean(true));
    set_native(
        &mut host,
        &input,
        "value",
        JsValue::string(" a@example.test , b@example.test "),
    );
    assert_eq!(
        property(&mut host, &input, "value"),
        JsValue::string("a@example.test,b@example.test")
    );
    assert_eq!(
        property(&mut host, &validity, "valid"),
        JsValue::Boolean(true)
    );
    host.call(
        "setCustomValidity",
        &input,
        &[JsValue::string("Try another address")],
    )
    .unwrap();
    assert_eq!(
        property(&mut host, &validity, "customError"),
        JsValue::Boolean(true)
    );
    assert_eq!(
        property(&mut host, &input, "validationMessage"),
        JsValue::string("Try another address")
    );
    let too_large = host
        .call(
            "setCustomValidity",
            &input,
            &[JsValue::string("x".repeat(4097))],
        )
        .unwrap_err();
    assert!(too_large.resource);
    assert_eq!(
        property(&mut host, &input, "validationMessage"),
        JsValue::string("Try another address")
    );
    host.call("setCustomValidity", &input, &[JsValue::string("")])
        .unwrap();
    assert_eq!(
        property(&mut host, &validity, "valid"),
        JsValue::Boolean(true)
    );
    for (object, key) in [
        (&input, "validity"),
        (&input, "willValidate"),
        (&input, "validationMessage"),
        (&validity, "valid"),
    ] {
        let JsValue::HostObject(id) = object else {
            unreachable!()
        };
        assert!(
            host.set(
                *id,
                &key.encode_utf16().collect::<Vec<_>>(),
                JsValue::Boolean(true)
            )
            .is_err()
        );
    }
    assert_eq!(property(&mut host, &input, "validity"), validity);
}

#[test]
fn disabled_and_readonly_inputs_are_barred_from_constraint_validation() {
    let mut host = host();
    let input = input(&mut host, "url");
    set_native(&mut host, &input, "value", JsValue::string("bad"));
    for flag in ["disabled", "readOnly"] {
        set_native(&mut host, &input, flag, JsValue::Boolean(true));
        assert_eq!(
            property(&mut host, &input, "willValidate"),
            JsValue::Boolean(false)
        );
        assert_eq!(
            property(&mut host, &input, "validationMessage"),
            JsValue::string("")
        );
        set_native(&mut host, &input, flag, JsValue::Boolean(false));
        assert_eq!(
            property(&mut host, &input, "willValidate"),
            JsValue::Boolean(true)
        );
    }
}

#[test]
fn unimplemented_input_apis_remain_absent_and_unhandled_constraints_fail_explicitly() {
    assert_eq!(
        run_native(
            r#"
        var field = document.createElement('input');
        var div = document.createElement('div');
        var result = ('validity' in field) && ('setCustomValidity' in field)
            && !('validity' in div) && !('setCustomValidity' in div)
            && !('checkValidity' in field) && !('reportValidity' in field)
            && !('pattern' in field) && !('minLength' in field) && !('maxLength' in field)
            && !('min' in field) && !('max' in field) && !('step' in field)
            && !('selectionDirection' in field) && !('valueAsNumber' in field);
    "#
        ),
        JsValue::Boolean(true)
    );
    let mut host = host();
    for attr in ["pattern", "minlength", "maxlength"] {
        let input = input(&mut host, "text");
        host.call(
            "setAttribute",
            &input,
            &[JsValue::string(attr), JsValue::string("1")],
        )
        .unwrap();
        let validity = property(&mut host, &input, "validity");
        let JsValue::HostObject(id) = validity else {
            unreachable!()
        };
        assert!(
            host.get(id, &"valid".encode_utf16().collect::<Vec<_>>())
                .is_err()
        );
    }
    let button = named(&mut host, "inner");
    assert!(
        host.call(
            "setCustomValidity",
            &button,
            &[JsValue::string("bad receiver")]
        )
        .is_err()
    );
}

#[test]
fn unchanged_upstream_text_search_tel_url_email_checks_use_real_input_behavior() {
    let upstream = include_str!("../../../tests/corpus/html5test/scripts/9/engine.js");
    let checks = upstream
        .split_once("/* input type=text */")
        .unwrap()
        .1
        .split_once("/* input type=date, month, week, time, datetime and datetime-local */")
        .unwrap()
        .0;
    let create_input = upstream
        .split_once("    var createInput = function (type) {")
        .unwrap()
        .1
        .split_once("    var canPlayType = function")
        .unwrap()
        .0;
    // Preserve the pinned site's functions unchanged, supplying only its result collector.
    let source = format!(
        "var createInput = function (type) {{{create_input}\nvar checks=[{checks}];\nvar outcomes=[];var results={{addItem:function(item){{outcomes.push(item.key+':'+Boolean(item.passed));}}}};for(var i=0;i<checks.length;i++){{checks[i](results);}}var result=outcomes.join('|');"
    );
    assert_eq!(
        run_native(&source),
        JsValue::string(
            "form.text.element:true|form.text.selection:false|form.search.element:true|form.tel.element:true|form.url.element:true|form.url.validation:true|form.email.element:true|form.email.validation:true"
        )
    );
}

#[test]
fn dom_work_is_drained_and_quota_failures_are_fatal_without_mutation() {
    let mut host = host();
    let inner = named(&mut host, "inner");
    host.take_charged_units();
    host.call(
        "getElementById",
        &JsValue::Undefined,
        &[JsValue::string("not-present")],
    )
    .unwrap();
    assert!(host.take_charged_units() > 5);
    assert_eq!(host.take_charged_units(), 0);
    let JsValue::HostObject(id) = inner else {
        unreachable!()
    };
    let failure = host
        .set(
            id,
            &"textContent".encode_utf16().collect::<Vec<_>>(),
            JsValue::string("x".repeat(65 * 1024)),
        )
        .unwrap_err();
    assert!(failure.resource);
    assert!(host.take_charged_units() > 4000);
    assert_eq!(
        property(&mut host, &inner, "textContent"),
        JsValue::string("Test")
    );
}

#[test]
fn valid_script_response_native_quota_failure_is_terminal() {
    let mut browser = Browser::new();
    let opened=browser.open("https://example.test/", "<!doctype html><head><script src='/pending.js'></script></head><body><p>After quota</p></body>").unwrap();
    let node = opened["resources"][0]["node"].as_u64().unwrap();
    browser
        .javascript
        .as_mut()
        .unwrap()
        .host
        .set_property(
            0,
            "retained".into(),
            JsValue::string("x".repeat((HOST_BYTES - 131_072) / 2)),
        )
        .unwrap();
    let source = CString::new(" ".repeat(200_000)).unwrap();
    let generation = browser.generation;
    let handle = (&mut browser as *mut Browser).cast();
    assert_eq!(
        unsafe {
            mantle_script_response(handle, generation, node, source.as_ptr(), std::ptr::null())
        },
        0
    );
    assert_eq!(browser.state, "error");
    assert!(browser.javascript.is_none());
    assert!(
        browser
            .diagnostics
            .iter()
            .any(|d| d.contains("native JavaScript state exceeds 8 MiB"))
    );
    assert!(!browser.last_javascript_statistics.is_null());
    let document = browser.document.as_ref().unwrap().borrow();
    assert_eq!(
        document
            .web_query_selector(document.web_root(), "p", false)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn executing_module_url_is_included_in_native_source_accounting() {
    let mut js = Javascript::new(
        Rc::new(RefCell::new(
            Document::parse(
                "https://example.test/",
                "<!doctype html><script type=module src='/entry.js'></script>",
            )
            .unwrap(),
        )),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new([0.0, 0.0, 640.0, 480.0])),
        SourceTrust::TrustedFixture,
    )
    .unwrap();
    let before = js.source_bytes();
    let url = "https://example.test/entry.js".to_owned();
    js.executing = Some((js.scripts[0].node, Some(url.clone()), true));
    assert_eq!(js.source_bytes(), before + 64 + url.len());
    let (_, executing_url, _) = js.executing.take().unwrap();
    js.evaluated_modules.insert(executing_url.unwrap());
    assert_eq!(js.source_bytes(), before + 64 + url.len());
}

#[test]
fn symbol_expandos_keep_identity_order_values_and_dom_names_separate() {
    assert_eq!(
        run_native(
            r#"
        var node=document.createElement('div'), a=Symbol('textContent'), b=Symbol('textContent');
        node.textContent='native'; node[a]={value:17}; node[b]=23;
        for(var i=0;i<1000;i++){var garbage={text:'x'.repeat(1000)};}
        var keys=Object.getOwnPropertySymbols(node);
        var result=node.textContent==='native' && keys.length===2 && keys[0]===a && keys[1]===b &&
            node[a].value===17 && node[b]===23 && Object.keys(node).indexOf('Symbol(textContent)')===-1;
        delete node[a]; node[a]=42;
        keys=Object.getOwnPropertySymbols(node);
        result=result && keys[0]===b && keys[1]===a && node[a]===42;
        var threw=false;try{node.setAttribute('title',a);}catch(e){threw=e instanceof TypeError;}
        result=result && threw;
    "#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn native_symbol_expandos_obey_retained_heap_and_property_limits() {
    let mut native = host();
    let JsValue::HostObject(node) = named(&mut native, "inner") else {
        unreachable!()
    };
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(
        compile(
            "fixture:host-symbols",
            "var symbol=Symbol('only a key');",
            SourceTrust::TrustedFixture,
        )
        .unwrap(),
    )
    .unwrap();
    while !vm.is_idle() {
        vm.run(&mut rustscript_vm::js::JsEmptyHost).unwrap();
    }
    let JsValue::Symbol(symbol) = vm.get_global("symbol") else {
        unreachable!()
    };
    let key = JsPropertyKey::Symbol(symbol);
    native.set_key(node, &key, JsValue::Number(17.0)).unwrap();
    let before = native.retained_bytes();
    let error = native
        .set_key(node, &key, JsValue::string("x".repeat(HOST_BYTES)))
        .unwrap_err();
    assert!(error.resource);
    assert_eq!(native.get_key(node, &key).unwrap(), JsValue::Number(17.0));
    assert_eq!(native.retained_bytes(), before);
    assert!(native.own_keys(node).unwrap().contains(&key));
    native.delete_key(node, &key).unwrap();
    assert!(!native.own_keys(node).unwrap().contains(&key));
    assert!(native.retained_bytes() < before);
}

#[test]
fn undefined_symbol_expando_shadows_inherited_data() {
    assert_eq!(
        run_native(
            r#"var s=Symbol('shadow'),node=document.createElement('div');
        Object.prototype[s]=42;node[s]=undefined;var result=node[s]===undefined;
        delete node[s];result=result && node[s]===42;"#
        ),
        JsValue::Boolean(true)
    );
}

#[test]
fn native_symbol_inherited_accessors_keep_receiver_and_readonly_rules() {
    assert_eq!(
        run_native(
            r#"var s=Symbol(),r=Symbol(),node=document.createElement('div'),seen=0,receiver=false;
        Object.defineProperty(Object.prototype,s,{get:function(){receiver=this===node;return seen;},set:function(v){receiver=this===node;seen=v;},configurable:true});
        node[s]=42;var result=receiver && seen===42 && node[s]===42 && Object.getOwnPropertySymbols(node).length===0;
        Object.defineProperty(Object.prototype,r,{value:17,writable:false,configurable:true});
        node[r]=99;result=result && node[r]===17 && Object.getOwnPropertySymbols(node).length===0;
        var threw=false;try{(function(){'use strict';node[r]=23;})();}catch(e){threw=e instanceof TypeError;}
        result=result && threw && (s in node) && (r in node);
        var presence=Symbol();Object.defineProperty(Object.prototype,presence,{get:function(){throw 'must not run';},configurable:true});
        result=result && (presence in node) && !(Symbol() in node);"#
        ),
        JsValue::Boolean(true)
    );
}
