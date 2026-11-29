use super::*;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}
fn regex(pattern: &str, flags: &str) -> Regex {
    Regex::new(units(pattern), &units(flags))
        .unwrap_or_else(|error| panic!("/{pattern}/{flags} did not compile: {error:?}"))
}
/// The captures of the first match as strings, `-` for a group that did not
/// take part, joined by commas; `None` when nothing matches.
fn exec(pattern: &str, flags: &str, text: &str) -> Option<String> {
    let text = units(text);
    let (matched, _) = regex(pattern, flags).execute(&text, 0, 1_000_000).unwrap();
    matched.map(|matched| {
        matched
            .captures
            .iter()
            .map(|capture| {
                capture.map_or("-".to_owned(), |(a, b)| {
                    String::from_utf16_lossy(&text[a..b])
                })
            })
            .collect::<Vec<_>>()
            .join(",")
    })
}
fn matches(pattern: &str, flags: &str, text: &str) -> bool {
    exec(pattern, flags, text).is_some()
}
fn rejected(pattern: &str, flags: &str) -> &'static str {
    match Regex::new(units(pattern), &units(flags)) {
        Ok(_) => "accepted",
        Err(error) if error.resource => "resource",
        Err(error) if error.unsupported => "unsupported",
        Err(_) => "syntax",
    }
}

#[test]
fn unicode_mode_reads_code_points_and_strict_syntax() {
    assert_eq!(exec("^.$", "u", "\u{1f600}").as_deref(), Some("\u{1f600}"));
    assert!(!matches("^.$", "", "\u{1f600}"));
    assert!(matches("^..$", "", "\u{1f600}"));
    assert!(matches("\\u{1F600}", "u", "\u{1f600}"));
    assert!(matches("\\uD83D\\uDE00", "u", "\u{1f600}"));
    assert!(matches("^[\u{1f600}-\u{1f64f}]$", "u", "\u{1f603}"));
    // A lone surrogate never matches half of a pair in Unicode mode.
    assert!(!matches("\\uD83D", "u", "\u{1f600}"));
    assert!(matches("\\uD83D", "", "\u{1f600}"));
    assert!(matches("\\u{2}", "", "uu"));
    for pattern in [
        "{",
        "}",
        "]",
        "a{",
        "a{1",
        "\\a",
        "\\-",
        "\\c",
        "\\1",
        "\\00",
        "\\u{110000}",
        "\\u{}",
        "[\\d-a]",
        "(?=a)*",
        "\\p{Lu",
        "\\p{Latin}",
        "\\p{sc=latin}",
        "\\P{RGI_Emoji}",
        "\\k<a>",
        "(?<a>)(?<a>)",
    ] {
        assert_eq!(rejected(pattern, "u"), "syntax", "/{pattern}/u");
    }
    assert_eq!(rejected("a", "uv"), "syntax");
    assert_eq!(rejected("a", "gg"), "syntax");
    assert_eq!(rejected("a", "x"), "syntax");
    assert_eq!(regex("a", "ydvsmig").flags(), "dgimsvy");
}

#[test]
fn annex_b_grammar_applies_without_unicode_flags() {
    assert_eq!(exec("a{", "", "a{").as_deref(), Some("a{"));
    assert_eq!(exec("x{1", "", "x{1").as_deref(), Some("x{1"));
    assert_eq!(exec("a{,2}", "", "a{,2}").as_deref(), Some("a{,2}"));
    assert_eq!(exec("]}", "", "]}").as_deref(), Some("]}"));
    assert_eq!(exec("\\c1", "", "\\c1").as_deref(), Some("\\c1"));
    assert!(matches("^[\\c1]$", "", "\u{11}"));
    assert!(matches("^[\\c_]$", "", "\u{1f}"));
    assert!(matches("^[\\c]+$", "", "\\c"));
    assert!(matches("^\\8\\9$", "", "89"));
    assert!(matches("^\\07$", "", "\u{7}"));
    assert!(matches("^\\377$", "", "\u{ff}"));
    assert!(matches("^\\400$", "", "\u{20}0"));
    assert!(matches("^\\1(a)$", "", "a"));
    assert!(matches("^(a)\\2$", "", "a\u{2}"));
    assert!(matches("^[\\1]$", "", "\u{1}"));
    assert!(matches("^\\k<a>$", "", "k<a>"));
    assert!(matches("^\\xg\\u12$", "", "xgu12"));
    assert!(matches("^\\p{Lu}$", "", "p{Lu}"));
    assert!(matches("^[\\d-a]+$", "", "1-a"));
    assert!(matches("^(?=a)*a$", "", "a"));
    assert!(matches("^\\-\\a$", "", "-a"));
    for pattern in [
        "{1}",
        "a**",
        "?",
        "(",
        ")",
        "[",
        "a{2,1}",
        "(?<=a)*",
        "(?<a>.)\\k<b>",
        "[b-a]",
        "\\",
    ] {
        assert_eq!(rejected(pattern, ""), "syntax", "/{pattern}/");
    }
    // With a named group present `\k` must be a complete named reference.
    assert_eq!(rejected("(?<a>.)\\k", ""), "syntax");
    assert_eq!(rejected("(?<a>.)[\\k]", ""), "syntax");
}

#[test]
fn property_escapes_and_case_folding_use_unicode_data() {
    assert_eq!(exec("\\p{Lu}+", "u", "abcDEFg").as_deref(), Some("DEF"));
    assert_eq!(exec("\\P{Lu}+", "u", "ABcdE").as_deref(), Some("cd"));
    assert!(matches("^\\p{Script=Greek}+$", "u", "αβγ"));
    assert!(matches("^\\p{scx=Hira}+$", "u", "あ\u{30fc}"));
    assert!(!matches("^\\p{sc=Hira}+$", "u", "あ\u{30fc}"));
    assert!(matches(
        "^\\p{General_Category=Decimal_Number}+$",
        "u",
        "1٣"
    ));
    assert!(matches("^[\\p{L}\\p{Nd}_]+$", "u", "añ9_"));
    assert!(matches(
        "^\\p{Any}\\p{ASCII}\\P{Assigned}$",
        "u",
        "\u{1f600}a\u{378}"
    ));
    // Without u or v, ignoreCase uses the one-unit uppercase mapping; with
    // them it uses simple case folding.
    assert!(matches("^\\u017f$", "iu", "S"));
    assert!(!matches("^\\u017f$", "i", "S"));
    assert!(matches("^\\u212a$", "iu", "k"));
    assert!(matches("^[a-z]+$", "iu", "\u{212a}\u{17f}"));
    assert!(!matches("^[a-z]+$", "i", "\u{212a}"));
    assert!(matches("^\\w\\w$", "iu", "\u{212a}\u{17f}"));
    assert!(!matches("\\w", "u", "\u{212a}"));
    assert!(matches("^σ+$", "i", "Σςσ"));
    assert!(matches("^ß$", "i", "ß"));
    assert!(!matches("^ß$", "i", "SS"));
    assert!(matches("^\\u{10400}$", "iu", "\u{10428}"));
    assert!(matches("^[^x]$", "i", "y"));
    assert!(!matches("^[^x]$", "i", "X"));
    assert!(matches("^(é)\\1$", "i", "éÉ"));
    assert!(!matches("\\bK\\b", "iu", "\u{17f}\u{212a}\u{17f}"));
}

#[test]
fn class_sets_support_operators_strings_and_folding() {
    assert_eq!(
        exec("[\\p{L}--[a-z]]+", "v", "abcDEFg").as_deref(),
        Some("DEF")
    );
    assert_eq!(
        exec("[\\p{L}&&\\p{ASCII}]+", "v", "éabcé").as_deref(),
        Some("abc")
    );
    assert_eq!(
        exec("[[a-f]--[c-d]--e]+", "v", "cdeabf").as_deref(),
        Some("abf")
    );
    assert_eq!(exec("[\\q{abc|d|}x]", "v", "abcd").as_deref(), Some("abc"));
    assert_eq!(
        exec("^[\\q{ab|abc}]c?$", "v", "abc").as_deref(),
        Some("abc")
    );
    assert_eq!(exec("[\\q{}]", "v", "z").as_deref(), Some(""));
    assert!(matches(
        "^\\p{RGI_Emoji}$",
        "v",
        "\u{1f468}\u{200d}\u{2764}\u{fe0f}\u{200d}\u{1f468}"
    ));
    assert!(matches(
        "^\\p{Emoji_Keycap_Sequence}$",
        "v",
        "#\u{fe0f}\u{20e3}"
    ));
    assert!(matches(
        "^[\\p{RGI_Emoji_Flag_Sequence}--\\q{\u{1f1e9}\u{1f1ea}}]$",
        "v",
        "\u{1f1eb}\u{1f1f7}"
    ));
    assert!(!matches(
        "^[\\p{RGI_Emoji_Flag_Sequence}--\\q{\u{1f1e9}\u{1f1ea}}]$",
        "v",
        "\u{1f1e9}\u{1f1ea}"
    ));
    assert!(matches("^[^\\p{Lu}]$", "v", "a"));
    assert!(matches("^[\\q{KM}]$", "vi", "km"));
    assert!(matches("^[\\p{Lu}&&[^k]]$", "vi", "q"));
    assert!(!matches("^[^\\P{Lu}]$", "vi", "1"));
    assert!(matches("^[\\-\\&\\!]+$", "v", "-&!"));
    for pattern in [
        "[a&&&b]",
        "[a--b&&c]",
        "[ab--c]",
        "[a-z--b]",
        "[^\\q{ab}]",
        "[^\\p{RGI_Emoji}]",
        "[a||b]",
        "[(]",
        "[a-]",
        "[&&]",
        "[[^\\q{ab}]]",
        "\\P{Basic_Emoji}",
        "[z-a]",
        "[a!!b]",
    ] {
        assert_eq!(rejected(pattern, "v"), "syntax", "/{pattern}/v");
    }
}

#[test]
fn named_groups_lookbehind_backreferences_and_modifiers() {
    assert_eq!(
        exec("(?<y>\\d{4})-(?<m>\\d\\d)", "", "on 2024-05").as_deref(),
        Some("2024-05,2024,05")
    );
    let names = regex("(?<y>.)(.)(?<\\u{1d4d1}>.)", "")
        .group_names()
        .to_vec();
    assert_eq!(names[1].as_deref(), Some(&units("y")[..]));
    assert_eq!(names[2], None);
    assert_eq!(names[3].as_deref(), Some(&units("\u{1d4d1}")[..]));
    assert_eq!(exec("(?<a>x)|(?<a>y)", "", "y").as_deref(), Some("y,-,y"));
    assert_eq!(
        exec("(?:(?<a>x)|(?<a>y))\\k<a>", "", "xyy").as_deref(),
        Some("yy,-,y")
    );
    assert!(matches("^\\k<a>(?<a>x)$", "", "x"));
    assert_eq!(rejected("(?<a>.)(?<a>.)", ""), "syntax");
    assert_eq!(rejected("(?<a>.)|(?:(?<a>.)(?<a>.))", ""), "syntax");
    assert_eq!(rejected("(?<1a>.)", ""), "syntax");
    assert_eq!(rejected("(?<>.)", ""), "syntax");
    assert_eq!(
        exec("(?<=\\$)\\d+(\\.\\d*)?", "", "cost $10.50").as_deref(),
        Some("10.50,.50")
    );
    assert_eq!(
        exec("(?<!\\$)\\b\\d+", "", "$10 or 20").as_deref(),
        Some("20")
    );
    // Lookbehind matches right to left: the last group is greedy first.
    assert_eq!(
        exec("(?<=(\\d+)(\\d+))$", "", "1053").as_deref(),
        Some(",1,053")
    );
    assert_eq!(exec("(?<=\\1(a))b", "", "aab").as_deref(), Some("b,a"));
    assert_eq!(
        exec("(?<=(?<a>\\w){3})f", "", "abcdef").as_deref(),
        Some("f,c")
    );
    assert_eq!(exec("(?<=^\\p{Lu}+)x", "u", "ABx").as_deref(), Some("x"));
    assert_eq!(
        exec("(?<=\u{1f600})a", "u", "\u{1f600}a").as_deref(),
        Some("a")
    );
    assert_eq!(exec("(?<!(a))b(?!(c))", "", "bd").as_deref(), Some("b,-,-"));
    assert_eq!(exec("(?=(a))a", "", "a").as_deref(), Some("a,a"));
    assert!(matches("^(?i:a)b$", "", "Ab"));
    assert!(!matches("^(?i:a)b$", "", "AB"));
    assert!(matches("^(?-i:a)b$", "i", "aB"));
    assert!(!matches("^(?-i:a)b$", "i", "AB"));
    assert!(matches("^a(?s:.)b.$", "", "a\nbc"));
    assert!(!matches("^a(?s:.)b.$", "", "a\nb\n"));
    assert!(matches("(?m:^b$)", "", "a\nb\nc"));
    assert!(!matches("^(?i:(a))\\1$", "", "Aa"));
    assert!(matches("^(a)(?i:\\1)$", "", "aA"));
    for pattern in [
        "(?ii:a)",
        "(?i-i:a)",
        "(?-:a)",
        "(?x:a)",
        "(?i-s-m:a)",
        "(?i",
    ] {
        assert_eq!(rejected(pattern, ""), "syntax", "/{pattern}/");
    }
}

#[test]
fn repetition_follows_the_specified_capture_and_empty_match_rules() {
    assert_eq!(
        exec("(z)((a+)?(b+)?(c))*", "", "zaacbbbcac").as_deref(),
        Some("zaacbbbcac,z,ac,a,-,c")
    );
    assert_eq!(exec("(?:(a)|b)+", "", "ab").as_deref(), Some("ab,-"));
    assert_eq!(exec("(a*)*", "", "b").as_deref(), Some(",-"));
    assert_eq!(exec("(a*)+", "", "b").as_deref(), Some(","));
    assert_eq!(exec("(?:a?)*?b", "", "aab").as_deref(), Some("aab"));
    assert_eq!(exec("a{2,3}?", "", "aaaa").as_deref(), Some("aa"));
    assert_eq!(
        exec("(a|ab)(c|bcd)(d*)", "", "abcd").as_deref(),
        Some("abcd,a,bcd,")
    );
    assert_eq!(exec("a{0}b", "", "ab").as_deref(), Some("b"));
    assert_eq!(exec("(a){0}b\\1", "", "ab").as_deref(), Some("b,-"));
    assert_eq!(exec("(?:){3}x", "", "x").as_deref(), Some("x"));
    assert_eq!(
        exec("(\\d+?)(\\d*)$", "", "1234").as_deref(),
        Some("1234,1,234")
    );
    assert_eq!(
        exec("^(?:\u{1f600}|a)+?$", "u", "a\u{1f600}a").as_deref(),
        Some("a\u{1f600}a")
    );
    assert_eq!(
        exec(".*?\u{1f600}{2}", "u", "x\u{1f600}\u{1f600}\u{1f600}").as_deref(),
        Some("x\u{1f600}\u{1f600}")
    );
    assert_eq!(
        exec("\u{1f600}*\u{1f600}x", "u", "\u{1f600}\u{1f600}x").as_deref(),
        Some("\u{1f600}\u{1f600}x")
    );
}

#[test]
fn last_index_inside_a_surrogate_pair_matches_the_whole_character() {
    let text = units("\u{1f600}a");
    let sticky = regex(".", "uy");
    let (matched, _) = sticky.execute(&text, 1, 1000).unwrap();
    let matched = matched.unwrap();
    assert_eq!((matched.start, matched.end), (1, 2));
    let (matched, _) = regex("\\uDE00", "y").execute(&text, 1, 1000).unwrap();
    assert_eq!(matched.map(|m| (m.start, m.end)), Some((1, 2)));
    assert!(
        regex("\\uDE00", "uy")
            .execute(&text, 1, 1000)
            .unwrap()
            .0
            .is_none()
    );
    let (matched, _) = regex("a", "u").execute(&text, 1, 1000).unwrap();
    assert_eq!(matched.map(|m| (m.start, m.end)), Some((2, 3)));
}

#[test]
fn long_runs_need_one_state_and_general_loops_stay_bounded() {
    let text = vec![97u16; 200_000];
    let (matched, used) = regex("^a+$", "").execute(&text, 0, 1_000_000).unwrap();
    assert_eq!(matched.map(|m| m.end), Some(200_000));
    assert!(used < 250_000);
    let (matched, _) = regex("^[^b]*?$", "").execute(&text, 0, 1_000_000).unwrap();
    assert_eq!(matched.map(|m| m.end), Some(200_000));
    // A run gives characters back one at a time without extra states.
    let (matched, _) = regex("^a*aaa$", "").execute(&text, 0, 2_000_000).unwrap();
    assert!(matched.is_some());
    // Single-character alternatives are one set, so they run the same way.
    let (matched, _) = regex("^(?:a|b|[c-d])+$", "")
        .execute(&text, 0, 1_000_000)
        .unwrap();
    assert_eq!(matched.map(|m| m.end), Some(200_000));
    // A repeated group keeps live states per iteration and is refused at the
    // state bound rather than growing without limit.
    let pairs = units(&"ab".repeat(50_000));
    let error = regex("^(?:ab|c)+$", "")
        .execute(&pairs, 0, 1_000_000)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("regular expression state limit exceeded"),
        "{error}"
    );
    let (matched, _) = regex("^(?:ab|c)+$", "")
        .execute(&pairs[..2000], 0, 1_000_000)
        .unwrap();
    assert_eq!(matched.map(|m| m.end), Some(2000));
    let error = regex("(a*)*b", "")
        .execute(&[97; 40], 0, 50_000)
        .unwrap_err()
        .to_string();
    assert!(error.contains("fuel exhausted"), "{error}");
    assert_eq!(rejected(&"(a)".repeat(33), ""), "resource");
    assert_eq!(rejected(&"a?".repeat(129), ""), "resource");
    assert_eq!(
        rejected(&format!("{}a{}", "(?:".repeat(40), ")".repeat(40)), ""),
        "resource"
    );
    assert_eq!(rejected(&"a".repeat(16_385), ""), "resource");
}

#[test]
fn wider_bounds_admit_what_the_defaults_refuse_and_report_the_shape() {
    let (page, wide) = (JsRegExpLimits::default(), JsRegExpLimits::conformance());
    assert_eq!(
        (page.groups, page.terms, page.nesting, page.states),
        (32, 128, 32, 4096)
    );
    assert_eq!(
        (wide.groups, wide.terms, wide.nesting, wide.states),
        (256, 256, 256, 8192)
    );
    let build = |pattern: &str, flags: &str, limits| {
        Regex::with_limits(units(pattern), &units(flags), limits)
            .map(|regex| regex.structure())
            .map_err(|error| {
                assert!(error.resource, "{}", error.message);
                error.message
            })
    };
    let nested = |open: &str, close: &str, depth: usize| {
        format!("{}a{}", open.repeat(depth), close.repeat(depth))
    };
    // The Test262 shape: 200 capture groups, each inside the one before.
    let groups = nested("(", ")", 200);
    assert_eq!(
        build(&groups, "", page).unwrap_err(),
        "regular expression capture limit exceeded"
    );
    assert_eq!(build(&groups, "", wide), Ok([200, 201, 200]));
    // Each bound is exact under the wider profile too.
    assert_eq!(build(&"()".repeat(256), "", wide), Ok([256, 256, 1]));
    assert_eq!(
        build(&"()".repeat(257), "", wide).unwrap_err(),
        "regular expression capture limit exceeded"
    );
    assert_eq!(build(&"a?".repeat(256), "", wide), Ok([0, 256, 0]));
    assert_eq!(
        build(&"a?".repeat(257), "", wide).unwrap_err(),
        "regular expression term limit exceeded"
    );
    assert_eq!(build(&nested("[", "]", 256), "v", wide), Ok([0, 1, 256]));
    assert_eq!(
        build(&nested("[", "]", 257), "v", wide).unwrap_err(),
        "regular expression parse nesting exceeded"
    );
    assert_eq!(
        build(&nested("[", "]", 33), "v", page).unwrap_err(),
        "regular expression parse nesting exceeded"
    );
    // Groups, lookarounds and class sets at the deepest nesting the wider
    // profile admits parse and compile on an ordinary thread's stack.
    assert_eq!(build(&nested("(?:", ")", 255), "", wide), Ok([0, 256, 255]));
    assert_eq!(
        build(&nested("(?<=", ")", 255), "", wide),
        Ok([0, 256, 255])
    );
    assert_eq!(build(&nested("(", ")", 255), "", wide), Ok([255, 256, 255]));
    // `Regex::new`, which validates a literal in source text, keeps the
    // defaults.
    assert_eq!(rejected(&groups, ""), "resource");
}

#[test]
fn a_search_holds_the_states_its_pattern_was_built_with_and_reports_the_peak() {
    // `^(?:ab|c)+$` keeps two live states for each repetition, and one more.
    let search = |limits, pairs: usize| {
        Regex::with_limits(units("^(?:ab|c)+$"), &[], limits)
            .unwrap()
            .execute_observed(&units(&"ab".repeat(pairs)), 0, 10_000_000)
            .map(|(matched, _, states)| (matched.is_some(), states))
            .map_err(|error| error.to_string())
    };
    let (page, wide) = (JsRegExpLimits::default(), JsRegExpLimits::conformance());
    assert_eq!(search(page, 2047), Ok((true, 4095)));
    assert!(search(page, 2048).unwrap_err().contains("state limit"));
    assert_eq!(search(wide, 2048), Ok((true, 4097)));
    assert_eq!(search(wide, 4095), Ok((true, 8191)));
    assert!(search(wide, 4096).unwrap_err().contains("state limit"));
    // The deepest pattern the wider profile admits also runs.
    let deep = format!("{}a{}", "(".repeat(255), ")".repeat(255));
    let regex = Regex::with_limits(units(&deep), &[], wide).unwrap();
    let (matched, _, _) = regex.execute_observed(&units("xa"), 0, 1_000_000).unwrap();
    assert_eq!(matched.map(|m| (m.start, m.captures.len())), Some((1, 256)));
    // So do lookarounds at that depth, each of which runs a nested match.
    for open in ["(?=", "(?!", "(?<=", "(?<!"] {
        let deep = format!("{}a{}", open.repeat(255), ")".repeat(255));
        let regex = Regex::with_limits(units(&deep), &[], wide).unwrap();
        regex.execute_observed(&units("aaa"), 0, 1_000_000).unwrap();
    }
}
