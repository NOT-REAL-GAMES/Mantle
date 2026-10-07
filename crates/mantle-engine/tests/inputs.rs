use mantle_engine::{Document, EngineErrorKind, classify_error};

fn document(html: &str) -> Document {
    Document::parse("https://example.test/", html).unwrap()
}
fn input(doc: &mut Document, kind: &str) -> u64 {
    let id = doc.web_create("input", "").unwrap();
    doc.web_set_attribute(id, "type", Some(kind)).unwrap();
    id
}
#[test]
fn text_like_types_sanitize_values_without_rewriting_default_attributes() {
    let mut doc = document("");
    for kind in ["text", "search", "tel", "url", "email"] {
        let id = input(&mut doc, &kind.to_ascii_uppercase());
        assert_eq!(doc.web_input_type(id).unwrap(), kind);
        doc.web_set_attribute(id, "value", Some(" \tA\r\nB \t"))
            .unwrap();
        let expected = if matches!(kind, "email" | "url") {
            "AB"
        } else {
            " \tAB \t"
        };
        assert_eq!(doc.web_input_value(id).unwrap(), expected);
        assert_eq!(
            doc.web_node(id).unwrap().attributes["value"],
            " \tA\r\nB \t"
        );
        doc.web_set_input_value(id, "\n live\r value \n").unwrap();
        doc.web_set_attribute(id, "value", Some("new default"))
            .unwrap();
        let expected = if matches!(kind, "email" | "url") {
            "live value"
        } else {
            " live value "
        };
        assert_eq!(doc.web_input_value(id).unwrap(), expected);
        assert_eq!(doc.web_node(id).unwrap().attributes["value"], "new default");
    }
}
#[test]
fn default_value_removal_and_live_empty_value_remain_distinct() {
    let mut doc = document("<input id=a value=default>");
    let id = doc.find("a").unwrap();
    doc.web_set_attribute(id, "value", None).unwrap();
    assert_eq!(doc.get_value(id).unwrap(), "");
    doc.set_value(id, "").unwrap();
    doc.web_set_attribute(id, "value", Some("changed")).unwrap();
    assert_eq!(doc.get_value(id).unwrap(), "");
}
#[test]
fn email_uses_html_address_grammar_and_multiple_lists() {
    let mut doc = document("");
    let id = input(&mut doc, "email");
    for value in ["", "foo@bar.org", "a+b@example", ".x..@a", "x@a-b.example"] {
        doc.web_set_input_value(id, value).unwrap();
        assert!(
            !doc.web_input_validity(id).unwrap().type_mismatch,
            "{value}"
        );
    }
    for value in [
        "foo", "@bar.org", "foo@", "x@-a", "x@a-", "x@a..b", "x y@a", "x@y,z@a", "é@a", "x@é",
    ] {
        doc.web_set_input_value(id, value).unwrap();
        assert!(doc.web_input_validity(id).unwrap().type_mismatch, "{value}");
    }
    doc.web_set_input_value(id, &format!("a@{}", "x".repeat(64)))
        .unwrap();
    assert!(doc.web_input_validity(id).unwrap().type_mismatch);
    doc.web_set_attribute(id, "multiple", Some("")).unwrap();
    doc.web_set_input_value(id, " \ta@b.co , \nc@d.co\r ")
        .unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), "a@b.co,c@d.co");
    assert!(doc.web_input_validity(id).unwrap().valid);
    for value in [",", "a@b,", ",a@b", "a@b,,c@d"] {
        doc.web_set_input_value(id, value).unwrap();
        assert!(doc.web_input_validity(id).unwrap().type_mismatch);
    }
    doc.web_set_input_value(id, "").unwrap();
    assert!(doc.web_input_validity(id).unwrap().valid);
    doc.web_set_attribute(id, "required", Some("")).unwrap();
    assert!(doc.web_input_validity(id).unwrap().value_missing);
}
#[test]
fn url_requires_absolute_url_but_tel_has_no_builtin_format_restriction() {
    let mut doc = document("");
    let url = input(&mut doc, "url");
    for value in [
        "",
        "http://foo.org",
        "https://example.test/a",
        "mailto:a@example.test",
        "custom:hello",
    ] {
        doc.web_set_input_value(url, value).unwrap();
        assert!(doc.web_input_validity(url).unwrap().valid, "{value}");
    }
    for value in ["foo", "/relative", "http://", "https://[bad]"] {
        doc.web_set_input_value(url, value).unwrap();
        assert!(
            doc.web_input_validity(url).unwrap().type_mismatch,
            "{value}"
        );
    }
    let tel = input(&mut doc, "tel");
    doc.web_set_input_value(tel, "+354 (555) 12 ext abc")
        .unwrap();
    assert!(doc.web_input_validity(tel).unwrap().valid);
}
#[test]
fn required_readonly_disabled_and_first_legend_rules_are_separate() {
    let mut doc = document(
        "<fieldset disabled><legend><input id=exempt required></legend><legend><input id=second required></legend><input id=disabled required></fieldset><input id=plain required><input id=check type=checkbox required readonly>",
    );
    let plain = doc.find("plain").unwrap();
    assert!(doc.web_input_validity(plain).unwrap().value_missing);
    doc.web_set_attribute(plain, "readonly", Some("false"))
        .unwrap();
    let validity = doc.web_input_validity(plain).unwrap();
    assert!(!validity.value_missing && !validity.will_validate);
    assert!(!doc.web_input_user_editable(plain).unwrap());
    doc.web_set_input_value(plain, "programmatic").unwrap();
    assert_eq!(doc.web_input_value(plain).unwrap(), "programmatic");
    for name in ["disabled", "second"] {
        let id = doc.find(name).unwrap();
        assert!(doc.web_input_disabled(id).unwrap());
        assert!(!doc.web_input_validity(id).unwrap().will_validate);
    }
    let exempt = doc.find("exempt").unwrap();
    assert!(!doc.web_input_disabled(exempt).unwrap());
    assert!(doc.web_input_validity(exempt).unwrap().value_missing);
    let checkbox = doc.find("check").unwrap();
    assert!(doc.web_input_validity(checkbox).unwrap().will_validate);
    assert!(doc.web_input_validity(checkbox).unwrap().value_missing);
    doc.web_set_checked(checkbox, true).unwrap();
    assert!(doc.web_input_validity(checkbox).unwrap().valid);
}
#[test]
fn custom_validity_is_bounded_accounted_and_retained_while_barred() {
    let mut doc = document("<input id=a>");
    let id = doc.find("a").unwrap();
    let baseline = doc.retained_dom_bytes();
    doc.web_set_custom_validity(id, "Nope").unwrap();
    assert_eq!(doc.retained_dom_bytes(), baseline + 4);
    let validity = doc.web_input_validity(id).unwrap();
    assert!(validity.custom_error && !validity.valid);
    assert_eq!(validity.validation_message, "Nope");
    let before = doc.retained_dom_bytes();
    let error = doc
        .web_set_custom_validity(id, &"x".repeat(4097))
        .unwrap_err();
    assert_eq!(classify_error(&error), EngineErrorKind::Resource);
    assert_eq!(doc.retained_dom_bytes(), before);
    assert!(doc.web_set_custom_validity(id, "x\0y").is_err());
    doc.web_set_attribute(id, "disabled", Some("")).unwrap();
    let validity = doc.web_input_validity(id).unwrap();
    assert!(validity.custom_error && !validity.valid && !validity.will_validate);
    assert!(validity.validation_message.is_empty());
    doc.web_set_custom_validity(id, "").unwrap();
    assert!(doc.web_input_validity(id).unwrap().valid);
}
#[test]
fn input_type_changes_preserve_value_modes_and_resanitize() {
    let mut doc = document("<input id=a value=default>");
    let id = doc.find("a").unwrap();
    doc.web_set_input_value(id, " live ").unwrap();
    doc.web_set_attribute(id, "type", Some("email")).unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), "live");
    doc.web_set_attribute(id, "type", Some("checkbox")).unwrap();
    assert_eq!(doc.web_node(id).unwrap().attributes["value"], "live");
    doc.web_set_attribute(id, "type", Some("text")).unwrap();
    doc.web_set_attribute(id, "value", Some("after")).unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), "after");
    let check = input(&mut doc, "checkbox");
    assert_eq!(doc.web_input_value(check).unwrap(), "on");
}
#[test]
fn clean_type_and_multiple_transitions_preserve_sanitized_value_and_clean_flag() {
    let mut doc = document(
        "<input id=a type=url value=' a '><input id=b type=email multiple value=' a@b, c@d '>",
    );
    let id = doc.find("a").unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), "a");
    doc.web_set_attribute(id, "type", Some("text")).unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), "a");
    assert_eq!(doc.web_node(id).unwrap().attributes["value"], " a ");
    doc.web_set_attribute(id, "value", Some(" next ")).unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), " next ");
    let id = doc.find("b").unwrap();
    doc.web_set_attribute(id, "multiple", None).unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), "a@b,c@d");
    doc.web_set_attribute(id, "value", Some(" x@y ")).unwrap();
    assert_eq!(doc.web_input_value(id).unwrap(), "x@y");
}

#[test]
fn cloning_copies_live_value_without_copying_custom_error_or_losing_quota() {
    let mut doc = document("<input id=a value=default>");
    let id = doc.find("a").unwrap();
    doc.web_set_input_value(id, "live").unwrap();
    doc.web_set_custom_validity(id, "message").unwrap();
    let before = doc.retained_dom_bytes();
    let clone = doc.web_clone(id, false).unwrap();
    assert_eq!(doc.web_input_value(clone).unwrap(), "live");
    assert!(!doc.web_input_validity(clone).unwrap().custom_error);
    assert_eq!(doc.retained_dom_bytes() - before, 3 + 12 + 4);
    doc.web_set_attribute(clone, "value", Some("changed default"))
        .unwrap();
    assert_eq!(doc.web_input_value(clone).unwrap(), "live");
}
#[test]
fn live_values_and_failed_mutations_keep_exact_quota() {
    let mut doc = document("<input id=a>");
    let id = doc.find("a").unwrap();
    let before = doc.retained_dom_bytes();
    doc.web_set_input_value(id, &"x".repeat(8192)).unwrap();
    assert_eq!(doc.retained_dom_bytes(), before + 8192);
    assert!(doc.web_set_input_value(id, &"x".repeat(8193)).is_err());
    assert!(
        doc.web_set_attribute(id, "type", Some(&"x".repeat(64 * 1024)))
            .is_err()
    );
    assert_eq!(doc.web_input_type(id).unwrap(), "text");
    assert_eq!(doc.retained_dom_bytes(), before + 8192);
    doc.web_set_input_value(id, "").unwrap();
    assert_eq!(doc.retained_dom_bytes(), before);
}
#[test]
fn layout_exposes_input_policies_and_never_paints_passwords() {
    let mut doc = document(
        "<input id=email type=email value=' x@y ' readonly required multiple placeholder='Hint'><input id=tel type=tel disabled><input id=password type=password value=secret><input id=date type=date value=2026-10-07>",
    );
    let scene = doc
        .layout(800.0, 600.0, &mut |text, size, _, width| {
            ((text.len() as f32 * size / 2.0).min(width), size * 1.2)
        })
        .unwrap();
    let email = scene
        .items
        .iter()
        .find(|item| item.id == doc.find("email").unwrap())
        .unwrap();
    assert_eq!(email.kind, "input");
    assert_eq!(email.input_type, "email");
    assert_eq!(email.text, "x@y");
    assert!(email.read_only && email.required && email.multiple);
    assert_eq!(email.placeholder, "Hint");
    assert!(
        scene
            .items
            .iter()
            .find(|item| item.id == doc.find("tel").unwrap())
            .unwrap()
            .disabled
    );
    assert!(!scene.items.iter().any(
        |item| item.id == doc.find("password").unwrap() || item.id == doc.find("date").unwrap()
    ));
    assert_eq!(
        doc.web_input_type(doc.find("date").unwrap()).unwrap(),
        "text"
    );
}
#[test]
fn unsupported_constraints_are_explicit_instead_of_silently_valid() {
    let mut doc = document("");
    let id = input(&mut doc, "email");
    for name in ["pattern", "minlength", "maxlength"] {
        doc.web_set_attribute(id, name, Some("5")).unwrap();
        assert!(
            doc.web_input_validity(id)
                .unwrap_err()
                .contains("not implemented")
        );
        doc.web_set_attribute(id, name, None).unwrap();
    }
}
