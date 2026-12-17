use rustscript_js::{SourceTrust, compile};
use rustscript_vm::js::{JsEmptyHost, JsError, JsLimits, JsRunResult, JsRuntime, JsValue};

fn finish(vm: &mut JsRuntime) -> Result<(), JsError> {
    loop {
        if vm.run(&mut JsEmptyHost)? == JsRunResult::Idle {
            return Ok(());
        }
    }
}
fn check(source: &str) {
    let program = compile("fixture:regexp.js", source, SourceTrust::TrustedFixture)
        .unwrap_or_else(|error| panic!("compile failed: {error:?}\n{source}"));
    let mut vm = JsRuntime::new(JsLimits::default());
    vm.install(program).unwrap();
    finish(&mut vm).unwrap_or_else(|error| panic!("{}\n{source}", vm.describe_error(&error)));
    assert_eq!(vm.get_global("result"), JsValue::Boolean(true), "{source}");
    assert_eq!(vm.unsupported_operations(), 0, "{source}");
}

#[test]
fn match_results_expose_groups_indices_and_flag_accessors() {
    check(
        r#"
var m=/(?<year>\d{4})-(?<month>\d{2})(?<day>-\d\d)?/u.exec('on 2024-05');
var result=m.groups.year==='2024' && m.groups.month==='05' && m.groups.day===undefined &&
 Object.getPrototypeOf(m.groups)===null && Object.keys(m.groups).join()==='year,month,day' &&
 m.index===3 && m.input==='on 2024-05' &&
 Object.getOwnPropertyNames(m).join()==='0,1,2,3,length,index,input,groups';
var plain=/a(b)?/.exec('a');
result=result && 'groups' in plain && plain.groups===undefined && !('indices' in plain);
var d=/a(?<b>b)?(?<c>c)/d.exec('xac');
result=result && d.indices.length===3 && d.indices[0].join()==='1,3' && d.indices[1]===undefined &&
 d.indices[2].join()==='2,3' && d.indices.groups.b===undefined && d.indices.groups.c===d.indices[2] &&
 Object.getPrototypeOf(d.indices.groups)===null && /a/d.exec('a').indices.groups===undefined;
var dup=/(?:(?<n>a)|(?<n>b))\k<n>/.exec('bb');
result=result && dup.groups.n==='b' && Object.keys(dup.groups).join()==='n' && dup[1]===undefined;
var all=new RegExp('a','dgimsvy');
result=result && all.flags==='dgimsvy' && all.hasIndices && all.global && all.ignoreCase &&
 all.multiline && all.dotAll && all.unicodeSets && all.sticky && !all.unicode &&
 /a/u.unicode && !/a/u.unicodeSets && /a/u.flags==='u';
"#,
    );
}

#[test]
fn replacement_and_iteration_use_names_and_code_points() {
    check(
        r#"
var result='2024-05'.replace(/(?<y>\d+)-(?<m>\d+)/, '$<m>/$<y>|$<none>|$<y')==='05/2024||$<y' &&
 'ab'.replace(/(a)/, '$<a>')==='$<a>b' &&
 'a-b'.replaceAll(/(?<l>\w)/g, '[$<l>]')==='[a]-[b]' &&
 'x1'.replace(/(?<d>\d)/, function(match, d, index, input, groups) {
   return typeof groups==='object' && groups.d==='1' && index===1 && input==='x1' ? 'ok' : 'bad';
 })==='xok' &&
 'x1'.replaceAll(/(?<d>\d)/g, function() {
   var groups=arguments[arguments.length-1];
   return arguments.length===5 && groups.d==='1' ? 'ok' : 'bad';
 })==='xok' &&
 'x1'.replace(/(\d)/, function() { return arguments.length; })==='x4';
var smile='\u{1F600}';
result=result && (smile+smile).replace(/(?:)/gu, '-')==='-'+smile+'-'+smile+'-' &&
 (smile+smile).replace(/(?:)/g, '-').length===9 &&
 (smile+'a').split(/(?:)/u).length===2 && (smile+'a').split(/(?:)/).length===3 &&
 (smile+smile).match(/./gu).length===2 && (smile+smile).match(/./g).length===4;
var sticky=/./uy;
sticky.lastIndex=1;
var inside=sticky.exec(smile+'a');
result=result && inside.index===1 && inside[0]==='\uDE00' && sticky.lastIndex===2;
"#,
    );
}

#[test]
fn unicode_sets_properties_lookbehind_and_modifiers_match() {
    check(
        r#"
var result=/^\p{Lu}\p{Script=Greek}\P{L}$/u.test('Aα1') &&
 /^[\p{L}--[a-z]]+$/v.test('ABCé') && !/^[\p{L}--[a-z]]+$/v.test('ABc') &&
 /^[\p{L}&&\p{ASCII}]+$/v.test('abc') && /^[\q{abc|d}]$/v.exec('abc')[0]==='abc' &&
 /^\p{RGI_Emoji}$/v.test('\u{1F468}‍❤️‍\u{1F468}') &&
 /^\p{Emoji_Keycap_Sequence}$/v.test('#️⃣') &&
 /(?<=\$)\d+/.exec('cost $42')[0]==='42' && /(?<!\$)\b\d+/.exec('$10 or 20')[0]==='20' &&
 /(?<=(\d+)(\d+))$/.exec('1053').slice(1).join()==='1,053' &&
 /^(?i:a)b$/.test('Ab') && !/^(?i:a)b$/.test('AB') && /^(?-i:a)b$/i.test('aB') &&
 /^a(?s:.)b$/.test('a\nb') && /(?m:^b$)/.test('a\nb\nc') &&
 /^ſ$/iu.test('S') && !/^ſ$/i.test('S') && /^[\w-a]+$/.test('a-1') &&
 /^\u{1F600}$/u.test('\u{1F600}') && /^\u{3}$/.test('uuu');
function syntax(source, flags) {
  try { new RegExp(source, flags); return false; } catch (e) { return e instanceof SyntaxError; }
}
result=result && syntax('\\p{Foo}', 'u') && syntax('\\p{RGI_Emoji}', 'u') && syntax('[^\\q{ab}]', 'v') &&
 syntax('(?<a>.)(?<a>.)', '') && syntax('(?<=a)+', '') && syntax('a', 'uv') && syntax('{', 'u') &&
 syntax('(?ii:a)', '') && syntax('\\k<x>', 'u') && !syntax('\\k<x>', '') && !syntax('{', '');
"#,
    );
}

#[test]
fn invalid_literals_are_early_syntax_errors() {
    for source in [
        "var result = true; if (false) { /\\p{Foo}/u; }",
        "var result = true; function unused() { return /(?<a>.)(?<a>.)/; }",
        "var result = true; if (false) { /a/uv; }",
        "var result = true; if (false) { /[z-a]/; }",
    ] {
        let error = compile("fixture:regexp.js", source, SourceTrust::TrustedFixture)
            .expect_err("an invalid regular expression literal must not compile");
        assert_eq!(
            error.kind,
            rustscript_js::DiagnosticKind::Syntax,
            "{source}"
        );
        assert!(
            error
                .message
                .to_ascii_lowercase()
                .contains("regular expression"),
            "{error:?}"
        );
    }
}

#[test]
fn normalize_and_locale_compare_follow_unicode_normalization() {
    check(
        r#"
var s='ẛ̣';
var result=String.prototype.normalize.length===0 && s.normalize()==='ẛ̣' &&
 s.normalize(undefined)===s.normalize('NFC') && s.normalize('NFD')==='ẛ̣' &&
 s.normalize('NFKC')==='ṩ' && s.normalize('NFKD')==='ṩ' &&
 '퓛'.normalize('NFD')==='퓛' && '퓛'.normalize()==='퓛' &&
 'a\uD800'.normalize()==='a\uD800' &&
 s.normalize({ toString: function() { return 'NFKC'; } })==='ṩ' &&
 String.prototype.normalize.call(1)==='1';
function throws(kind, f) { try { f(); return false; } catch (e) { return e instanceof kind; } }
result=result && throws(RangeError, function() { s.normalize('nfc'); }) &&
 throws(RangeError, function() { s.normalize(null); }) &&
 throws(TypeError, function() { String.prototype.normalize.call(null); }) &&
 throws(TypeError, function() { s.normalize(Symbol()); });
result=result && 'ö'.localeCompare('ö')===0 && 'Å'.localeCompare('Å')===0 &&
 'a'.localeCompare('b')===-1 && 'b'.localeCompare('a')===1;
"#,
    );
}
