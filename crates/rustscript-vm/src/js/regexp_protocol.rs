//! The RegExp symbol protocols of ECMA-262 2025: `RegExp.prototype[@@match]`,
//! `[@@matchAll]`, `[@@replace]`, `[@@search]` and `[@@split]`, the RegExp
//! String Iterator, generic `exec`/`test`, and the String methods that
//! dispatch to them.
//!
//! Every observable step (property Gets and Sets, `exec` and hook calls,
//! conversions, species lookups) runs in verified bytecode helpers, so guest
//! code keeps ordinary yielding, exception and quota behavior. The matcher,
//! substitution templates and other steps guest code cannot observe stay
//! native behind one private intrinsic.
//!
//! The native string and matcher paths remain the fast path. They are taken
//! only when no guest code could observe the difference: a genuine RegExp with
//! no own properties besides a numeric `lastIndex`, an untouched
//! `RegExp.prototype`, and primitive operands.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
use helper_asm::Asm;

pub(super) const PRIVATE: &str = "[[regexpProtocol]]";
const SPECIES: &str = "RegExp.get [Symbol.species]";
const ITERATOR_NEXT: &str = "RegExpStringIterator.prototype.next";
const SYMBOL_METHODS: [(JsWellKnownSymbol, &str); 5] = [
    (JsWellKnownSymbol::Match, "RegExp.prototype.[Symbol.match]"),
    (
        JsWellKnownSymbol::MatchAll,
        "RegExp.prototype.[Symbol.matchAll]",
    ),
    (
        JsWellKnownSymbol::Replace,
        "RegExp.prototype.[Symbol.replace]",
    ),
    (
        JsWellKnownSymbol::Search,
        "RegExp.prototype.[Symbol.search]",
    ),
    (JsWellKnownSymbol::Split, "RegExp.prototype.[Symbol.split]"),
];
/// String-keyed `RegExp.prototype` properties the protocols read, with the
/// builtin that must still be installed for the native fast path.
const PROTOTYPE_METHODS: [(&str, &str, bool); 10] = [
    ("exec", "RegExp.prototype.exec", false),
    ("flags", "RegExp.prototype.get flags", true),
    ("global", "RegExp.prototype.get global", true),
    ("ignoreCase", "RegExp.prototype.get ignoreCase", true),
    ("multiline", "RegExp.prototype.get multiline", true),
    ("sticky", "RegExp.prototype.get sticky", true),
    ("dotAll", "RegExp.prototype.get dotAll", true),
    ("hasIndices", "RegExp.prototype.get hasIndices", true),
    ("unicode", "RegExp.prototype.get unicode", true),
    ("unicodeSets", "RegExp.prototype.get unicodeSets", true),
];

#[derive(Default)]
pub(super) struct RegExpProtocolState {
    pub(super) intrinsic: u64,
    pub(super) constructor: u64,
    pub(super) iterator_prototype: u64,
    helpers: Vec<(&'static str, JsValue)>,
    /// A helper already performed the hook lookup and is handing the rest of
    /// a String method to its native implementation.
    hook_checked: bool,
}
impl RegExpProtocolState {
    pub(super) fn swap_realm(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.intrinsic, &mut other.intrinsic);
        std::mem::swap(&mut self.constructor, &mut other.constructor);
        std::mem::swap(&mut self.iterator_prototype, &mut other.iterator_prototype);
        std::mem::swap(&mut self.helpers, &mut other.helpers);
    }
    pub(super) fn realm_roots(&self, trace: &mut GcTrace) {
        trace.extend(
            [self.intrinsic, self.constructor, self.iterator_prototype]
                .into_iter()
                .filter(|id| *id != 0),
        );
        for (_, helper) in &self.helpers {
            trace.value(helper);
        }
    }
    /// The identity `other` holds where this realm holds `id`.
    pub(super) fn realm_counterpart(&self, other: &Self, id: u64) -> Option<u64> {
        [
            (self.constructor, other.constructor),
            (self.iterator_prototype, other.iterator_prototype),
        ]
        .into_iter()
        .find_map(|(own, theirs)| (own == id).then_some(theirs))
    }
}

// Only freshly allocated objects reach this helper.
fn as_id(value: JsValue) -> u64 {
    let JsValue::Object(id) = value else {
        unreachable!("freshly allocated object")
    };
    id
}
fn invalid() -> JsError {
    JsError::Verification("invalid RegExp protocol continuation".into())
}
fn type_error(message: &str) -> Fault {
    JsException::type_error(message).into()
}
fn units(value: &JsValue) -> Result<Arc<[u16]>, JsError> {
    match value {
        JsValue::String(text) => Ok(text.clone()),
        _ => Err(invalid()),
    }
}
fn number(value: &JsValue) -> Result<f64, JsError> {
    match value {
        JsValue::Number(number) => Ok(*number),
        _ => Err(invalid()),
    }
}
/// Compares a property name with an ASCII literal without allocating.
fn named(name: &[u16], text: &str) -> bool {
    name.len() == text.len()
        && name
            .iter()
            .zip(text.bytes())
            .all(|(unit, byte)| *unit == u16::from(byte))
}
/// ToIntegerOrInfinity of a Number.
fn integer(value: f64) -> f64 {
    if value.is_nan() { 0.0 } else { value.trunc() }
}
/// ToLength of a Number.
fn length(value: f64) -> f64 {
    integer(value).clamp(0.0, 9_007_199_254_740_991.0)
}

/// The `$<name>` references of a replacement template, in the order
/// GetSubstitution reads them from the groups object.
fn substitution_names(template: &[u16]) -> Vec<&[u16]> {
    let mut names = Vec::new();
    let mut index = 0;
    while index < template.len() {
        if template[index] != 36 || index + 1 == template.len() {
            index += 1;
            continue;
        }
        match template[index + 1] {
            60 => {
                let Some(close) = template[index + 2..].iter().position(|unit| *unit == 62) else {
                    index += 2;
                    continue;
                };
                names.push(&template[index + 2..index + 2 + close]);
                index += close + 3;
            }
            // `$$`, `$&`, `` $` ``, `$'` and a first digit are consumed whole.
            36 | 38 | 96 | 39 | 48..=57 => index += 2,
            _ => index += 1,
        }
    }
    names
}

/// GetSubstitution, ECMA-262 §22.1.3.19.1. `named` holds the already
/// converted value of each `$<name>` reference in template order, or None
/// when the match has no groups object.
fn get_substitution(
    matched: &[u16],
    text: &[u16],
    position: usize,
    captures: &[Option<Arc<[u16]>>],
    named: Option<&[Option<Arc<[u16]>>]>,
    template: &[u16],
    output: &mut Vec<u16>,
) {
    let digit = |index: usize| {
        template
            .get(index)
            .filter(|unit| (48..=57).contains(*unit))
            .map(|unit| usize::from(*unit - 48))
    };
    let mut named_index = 0;
    let mut index = 0;
    while index < template.len() {
        if template[index] != 36 || index + 1 == template.len() {
            output.push(template[index]);
            index += 1;
            continue;
        }
        match template[index + 1] {
            36 => {
                output.push(36);
                index += 2;
            }
            38 => {
                output.extend_from_slice(matched);
                index += 2;
            }
            96 => {
                output.extend_from_slice(&text[..position.min(text.len())]);
                index += 2;
            }
            39 => {
                let tail = position.saturating_add(matched.len()).min(text.len());
                output.extend_from_slice(&text[tail..]);
                index += 2;
            }
            48..=57 => {
                let first = digit(index + 1).expect("digit");
                let (mut count, mut capture) = match digit(index + 2) {
                    Some(second) => (2, first * 10 + second),
                    None => (1, first),
                };
                if capture > captures.len() && count == 2 {
                    count = 1;
                    capture = first;
                }
                if (1..=captures.len()).contains(&capture) {
                    if let Some(value) = &captures[capture - 1] {
                        output.extend_from_slice(value);
                    }
                } else {
                    output.extend_from_slice(&template[index..index + 1 + count]);
                }
                index += 1 + count;
            }
            60 => {
                let close = template[index + 2..].iter().position(|unit| *unit == 62);
                match (named, close) {
                    (Some(values), Some(close)) => {
                        if let Some(Some(value)) = values.get(named_index) {
                            output.extend_from_slice(value);
                        }
                        named_index += 1;
                        index += close + 3;
                    }
                    _ => {
                        output.extend_from_slice(&[36, 60]);
                        index += 2;
                    }
                }
            }
            _ => {
                output.push(36);
                index += 1;
            }
        }
    }
}

/// An assembler with the conversions and abstract operations the protocol
/// helpers share.
struct Code {
    a: Asm,
    converter: u16,
    null: u16,
}
impl Code {
    fn new(params: &[&str]) -> Self {
        let mut all = params.to_vec();
        all.push("intrinsic");
        let mut a = Asm::new(&all);
        let converter = a.op("converter", &[]);
        let null = a.constant(C::Null);
        Self { a, converter, null }
    }
    fn unary(&mut self, op: JsUnaryOp, value: u16) -> u16 {
        let dst = self.a.reg();
        self.a.code.push(I::Unary { dst, op, value });
        dst
    }
    fn equal(&mut self, left: u16, right: u16) -> u16 {
        self.a.binary(B::StrictEqual, left, right)
    }
    fn is_undefined(&mut self, value: u16) -> u16 {
        let undefined = self.a.undefined;
        self.equal(value, undefined)
    }
    fn is_null(&mut self, value: u16) -> u16 {
        let null = self.null;
        self.equal(value, null)
    }
    fn is_object(&mut self, value: u16) -> u16 {
        self.unary(JsUnaryOp::IsObject, value)
    }
    fn throw_if(&mut self, condition: u16, message: &str) {
        let skip = self.a.unless(condition);
        self.a.throw(message);
        self.a.land(skip);
    }
    fn throw_unless(&mut self, condition: u16, message: &str) {
        let inverted = self.a.not(condition);
        self.throw_if(inverted, message);
    }
    fn require_object(&mut self, value: u16, message: &str) {
        let object = self.is_object(value);
        self.throw_unless(object, message);
    }
    /// ToString through the yieldable ToPrimitive helper.
    fn text(&mut self, value: u16) -> u16 {
        let hint = self.a.string("string");
        let undefined = self.a.undefined;
        let primitive = self.a.call(self.converter, undefined, &[value, hint]);
        let dst = self.a.reg();
        self.a.code.push(I::PrimitiveToString {
            dst,
            value: primitive,
        });
        dst
    }
    /// ToLength, whose ToNumber may run guest code.
    fn length_of(&mut self, value: u16) -> u16 {
        let number = self.unary(JsUnaryOp::Plus, value);
        self.a.op("toLength", &[number])
    }
    fn symbol(&mut self, symbol: JsWellKnownSymbol) -> u16 {
        let dst = self.a.reg();
        self.a.code.push(I::WellKnownSymbol { dst, symbol });
        dst
    }
    /// GetMethod: undefined for a missing hook, a TypeError for a non-callable one.
    fn get_method(&mut self, object: u16, symbol: JsWellKnownSymbol) -> u16 {
        let key = self.symbol(symbol);
        let value = self.a.get(object, key);
        self.a.op("method", &[value])
    }
    fn set(&mut self, object: u16, name: &str, value: u16) {
        let key = self.a.string(name);
        self.a.code.push(I::SetProperty { object, key, value });
    }
    fn define(&mut self, object: u16, key: u16, value: u16) {
        self.a
            .code
            .push(I::DefineDataProperty { object, key, value });
    }
    fn array(&mut self) -> u16 {
        let dst = self.a.reg();
        self.a.code.push(I::Array {
            dst,
            items: Vec::new(),
        });
        dst
    }
    /// A mutable Number register.
    fn counter(&mut self, start: f64) -> u16 {
        self.a.number(start)
    }
    fn increment(&mut self, counter: u16) {
        let one = self.a.number(1.0);
        self.a.code.push(I::Binary {
            dst: counter,
            op: B::Add,
            left: counter,
            right: one,
        });
    }
    fn flags(&mut self, regexp: u16) -> u16 {
        let flags = self.a.get_named(regexp, "flags");
        self.text(flags)
    }
    fn contains(&mut self, flags: u16, flag: &str) -> u16 {
        let flag = self.a.string(flag);
        self.a.op("contains", &[flags, flag])
    }
    fn full_unicode(&mut self, flags: u16) -> u16 {
        let unicode = self.a.string("uv");
        self.a.op("contains", &[flags, unicode])
    }
    /// RegExpBuiltinExec after the brand check: only ToLength of `lastIndex`
    /// can run guest code.
    fn builtin_exec(&mut self, regexp: u16, string: u16) -> u16 {
        let last_index = self.a.get_named(regexp, "lastIndex");
        let last_index = self.length_of(last_index);
        self.a.op("match", &[regexp, string, last_index])
    }
    /// RegExpExec, ECMA-262 §22.2.7.1.
    fn regexp_exec(&mut self, regexp: u16, string: u16) -> u16 {
        let result = self.a.reg();
        let exec = self.a.get_named(regexp, "exec");
        let callable = self.unary(JsUnaryOp::IsCallable, exec);
        let builtin = self.a.unless(callable);
        let value = self.a.call(exec, regexp, &[string]);
        self.a.op_into(result, "execResult", &[value]);
        let done = self.a.jump();
        self.a.land(builtin);
        self.a.op("requireRegExp", &[regexp]);
        let value = self.builtin_exec(regexp, string);
        self.a.mov(result, value);
        self.a.land(done);
        result
    }
    /// Steps an empty match forward: `lastIndex = AdvanceStringIndex(...)`.
    fn advance_last_index(&mut self, regexp: u16, string: u16, full_unicode: u16) {
        let last_index = self.a.get_named(regexp, "lastIndex");
        let this_index = self.length_of(last_index);
        let next = self.a.op("advance", &[string, this_index, full_unicode]);
        self.set(regexp, "lastIndex", next);
    }
    /// IsRegExp, ECMA-262 §7.2.8, for a value already known to be an object.
    fn is_regexp(&mut self, value: u16) -> u16 {
        let result = self.a.reg();
        let key = self.symbol(JsWellKnownSymbol::Match);
        let matcher = self.a.get(value, key);
        let absent = self.is_undefined(matcher);
        let present = self.a.unless(absent);
        self.a.op_into(result, "isRegExp", &[value]);
        let done = self.a.jump();
        self.a.land(present);
        // ToBoolean runs no guest code; record it as a Boolean.
        let truthy = self.a.not(matcher);
        let truthy = self.a.not(truthy);
        self.a.mov(result, truthy);
        self.a.land(done);
        result
    }
    /// SpeciesConstructor(object, %RegExp%), ECMA-262 §7.3.22.
    fn species_constructor(&mut self, object: u16) -> u16 {
        let result = self.a.op("regexpConstructor", &[]);
        let constructor = self.a.get_named(object, "constructor");
        let absent = self.is_undefined(constructor);
        let default = self.a.not(absent);
        let keep = self.a.unless(default);
        self.require_object(constructor, "constructor is not an object");
        let key = self.symbol(JsWellKnownSymbol::Species);
        let species = self.a.get(constructor, key);
        let undefined = self.is_undefined(species);
        let has_species = self.a.not(undefined);
        let no_species = self.a.unless(has_species);
        let null = self.is_null(species);
        let not_null = self.a.not(null);
        let null_species = self.a.unless(not_null);
        let valid = self.a.op("isConstructor", &[species]);
        self.throw_unless(valid, "species is not a constructor");
        self.a.mov(result, species);
        self.a.land(keep);
        self.a.land(no_species);
        self.a.land(null_species);
        result
    }
    fn construct(&mut self, callee: u16, args: &[u16]) -> u16 {
        let dst = self.a.reg();
        self.a.code.push(I::Construct {
            dst,
            callee,
            args: args.into(),
        });
        dst
    }
    /// CreateIteratorResultObject.
    fn iterator_result(&mut self, value: u16, done: bool) -> u16 {
        let dst = self.a.reg();
        self.a.code.push(I::Object { dst });
        let key = self.a.string("value");
        self.define(dst, key, value);
        let key = self.a.string("done");
        let done = self.a.boolean(done);
        self.define(dst, key, done);
        dst
    }
    /// Hands the rest of a String method to its native implementation.
    fn native(&mut self, name: &str, this: u16, args: &[u16]) -> u16 {
        let name = self.a.string(name);
        let mut inputs = vec![name, this];
        inputs.extend_from_slice(args);
        self.a.op("native", &inputs)
    }
    /// `RegExpCreate(pattern, flags)` followed by `Invoke(rx, symbol, [string])`.
    fn create_and_invoke(
        &mut self,
        pattern: u16,
        flags: &str,
        symbol: JsWellKnownSymbol,
        receiver: u16,
    ) {
        let string = self.text(receiver);
        let source = self.a.string("");
        let undefined = self.is_undefined(pattern);
        let given = self.a.not(undefined);
        let empty = self.a.unless(given);
        let converted = self.text(pattern);
        self.a.mov(source, converted);
        self.a.land(empty);
        let flags = self.a.string(flags);
        let regexp = self.a.op("create", &[source, flags]);
        let key = self.symbol(symbol);
        let method = self.a.get(regexp, key);
        let result = self.a.call(method, regexp, &[string]);
        self.a.ret(result);
    }
    /// Calls `object[symbol]` with the given arguments when the hook exists.
    fn dispatch(&mut self, object: u16, symbol: JsWellKnownSymbol, args: &[u16]) {
        let method = self.get_method(object, symbol);
        let absent = self.is_undefined(method);
        let present = self.a.not(absent);
        let skip = self.a.unless(present);
        let result = self.a.call(method, object, args);
        self.a.ret(result);
        self.a.land(skip);
    }
    /// The `flags` check matchAll and replaceAll apply to a RegExp argument.
    fn require_global(&mut self, regexp: u16, message: &str) {
        let is_regexp = self.is_regexp(regexp);
        let skip = self.a.unless(is_regexp);
        let flags = self.a.get_named(regexp, "flags");
        let undefined = self.is_undefined(flags);
        self.throw_if(undefined, "flags is undefined or null");
        let null = self.is_null(flags);
        self.throw_if(null, "flags is undefined or null");
        let flags = self.text(flags);
        let global = self.contains(flags, "g");
        self.throw_unless(global, message);
        self.a.land(skip);
    }
}

impl JsRuntime {
    pub(super) fn initialize_regexp_protocol(&mut self) -> Result<(), JsError> {
        self.charge_bytes(std::mem::size_of::<RegExpProtocolState>())?;
        for (symbol, builtin) in SYMBOL_METHODS {
            let function = self.builtin(builtin)?;
            self.hidden_key(self.regex_prototype, Key::Symbol(symbol.symbol()), function)?;
        }
        let JsValue::Object(constructor) = self.get_global("RegExp") else {
            return Err(JsError::Internal("missing intrinsic RegExp".into()));
        };
        self.regexp_protocol.constructor = constructor;
        let getter = self.builtin(SPECIES)?;
        let species = Key::Symbol(JsWellKnownSymbol::Species.symbol());
        self.define_accessor(constructor, species.clone(), Some(getter), None)?;
        let property = self
            .get_object_mut(constructor)?
            .properties
            .iter_mut()
            .find(|property| property.key == species)
            .ok_or_else(|| JsError::Internal("RegExp species installation failed".into()))?;
        property.enumerable = false;
        property.configurable = true;

        let prototype = as_id(self.object(ObjectKind::Ordinary, Some(self.iterator_prototype))?);
        self.regexp_protocol.iterator_prototype = prototype;
        self.method(prototype, "next", ITERATOR_NEXT)?;
        let tag = Key::Symbol(JsWellKnownSymbol::ToStringTag.symbol());
        self.hidden_key(
            prototype,
            tag.clone(),
            JsValue::string("RegExp String Iterator"),
        )?;
        self.get_object_mut(prototype)?
            .properties
            .iter_mut()
            .find(|property| property.key == tag)
            .expect("iterator tag")
            .writable = false;
        self.method(
            self.string_prototype,
            "matchAll",
            "String.prototype.matchAll",
        )?;
        let JsValue::Object(intrinsic) = self.builtin(PRIVATE)? else {
            return Err(invalid());
        };
        self.regexp_protocol.intrinsic = intrinsic;
        Ok(())
    }

    /// A non-enumerable own data property under any key.
    fn hidden_key(&mut self, id: u64, name: Key, value: JsValue) -> Result<(), JsError> {
        self.own_set(id, name.clone(), value)?;
        self.get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|property| property.key == name)
            .ok_or_else(|| JsError::Internal("intrinsic property installation failed".into()))?
            .enumerable = false;
        Ok(())
    }

    fn builtin_named(&self, value: &JsValue, name: &str) -> bool {
        matches!(value, JsValue::Object(id) if self.get_object(*id).is_ok_and(
            |object| matches!(&object.kind, ObjectKind::Builtin(builtin) if builtin == name)))
    }

    /// True while every `RegExp.prototype` property the protocols consult is
    /// the original builtin, so the native paths cannot be told apart. The
    /// scan is charged like any other property walk.
    fn regexp_prototype_pristine(&mut self) -> Result<bool, JsError> {
        self.charge(self.get_object(self.regex_prototype)?.properties.len() as u64 + 1)?;
        Ok(self.regexp_prototype_scan())
    }

    fn regexp_prototype_scan(&self) -> bool {
        let Ok(prototype) = self.get_object(self.regex_prototype) else {
            return false;
        };
        let mut found = 0;
        for property in &prototype.properties {
            let expected = match &property.key {
                Key::String(name) => {
                    if named(name, "constructor") {
                        if property.accessor
                            || property.value != JsValue::Object(self.regexp_protocol.constructor)
                        {
                            return false;
                        }
                        found += 1;
                        continue;
                    }
                    PROTOTYPE_METHODS
                        .iter()
                        .find(|(method, _, _)| named(name, method))
                        .map(|(_, builtin, accessor)| (*builtin, *accessor))
                }
                Key::Symbol(symbol) => SYMBOL_METHODS
                    .iter()
                    .find(|(known, _)| known.symbol() == *symbol)
                    .map(|(_, builtin)| (*builtin, false)),
            };
            let Some((builtin, accessor)) = expected else {
                continue;
            };
            let original = if accessor {
                property.accessor
                    && property
                        .getter
                        .as_ref()
                        .is_some_and(|getter| self.builtin_named(getter, builtin))
            } else {
                !property.accessor && self.builtin_named(&property.value, builtin)
            };
            if !original {
                return false;
            }
            found += 1;
        }
        let species = Key::Symbol(JsWellKnownSymbol::Species.symbol());
        found == PROTOTYPE_METHODS.len() + SYMBOL_METHODS.len() + 1
            && self
                .get_object(self.regexp_protocol.constructor)
                .is_ok_and(|constructor| {
                    constructor.properties.iter().any(|property| {
                        property.key == species
                            && property.accessor
                            && property
                                .getter
                                .as_ref()
                                .is_some_and(|getter| self.builtin_named(getter, SPECIES))
                    })
                })
    }

    /// True for an object with a [[RegExpMatcher]] internal slot.
    fn regexp_branded(&self, value: &JsValue) -> bool {
        matches!(value, JsValue::Object(id) if self.get_object(*id).is_ok_and(
            |object| matches!(object.kind, ObjectKind::RegExp(_))))
    }

    /// A genuine RegExp whose only own property is a writable numeric
    /// `lastIndex` and whose prototype is the intrinsic one.
    fn regexp_plain(&self, value: &JsValue) -> bool {
        let JsValue::Object(id) = value else {
            return false;
        };
        self.get_object(*id).is_ok_and(|object| {
            matches!(object.kind, ObjectKind::RegExp(_))
                && object.prototype == Some(self.regex_prototype)
                && object.properties.len() == 1
                && matches!(&object.properties[0].key, Key::String(name) if named(name, "lastIndex"))
                && object.properties[0].writable
                && matches!(object.properties[0].value, JsValue::Number(_))
        })
    }

    fn regexp_fast(&mut self, value: &JsValue) -> Result<bool, JsError> {
        Ok(self.regexp_plain(value) && self.regexp_prototype_pristine()?)
    }

    pub(super) fn is_regexp_protocol_builtin(name: &str) -> bool {
        matches!(
            name,
            PRIVATE
                | SPECIES
                | ITERATOR_NEXT
                | "RegExp.prototype.exec"
                | "RegExp.prototype.test"
                | "String.prototype.match"
                | "String.prototype.matchAll"
                | "String.prototype.search"
                | "String.prototype.replace"
                | "String.prototype.replaceAll"
                | "String.prototype.split"
                | "String.prototype.startsWith"
                | "String.prototype.endsWith"
                | "String.prototype.includes"
        ) || SYMBOL_METHODS.iter().any(|(_, builtin)| *builtin == name)
    }

    /// Runs a protocol builtin. None means the existing native implementation
    /// is exact for these operands and should run instead.
    pub(super) fn call_regexp_protocol(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<Option<InvocationResult>, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let nullish = matches!(this, JsValue::Undefined | JsValue::Null);
        let (helper, inputs) = match name {
            PRIVATE => {
                return self.regexp_operation(args, destination, host).map(Some);
            }
            SPECIES => return Ok(Some(InvocationResult::Value(this.clone()))),
            ITERATOR_NEXT => ("next", vec![this.clone()]),
            "RegExp.prototype.[Symbol.match]" => ("match", vec![this.clone(), arg(0)]),
            "RegExp.prototype.[Symbol.matchAll]" => ("matchAll", vec![this.clone(), arg(0)]),
            "RegExp.prototype.[Symbol.search]" => ("search", vec![this.clone(), arg(0)]),
            "RegExp.prototype.[Symbol.replace]" => ("replace", vec![this.clone(), arg(0), arg(1)]),
            "RegExp.prototype.[Symbol.split]" => ("split", vec![this.clone(), arg(0), arg(1)]),
            "RegExp.prototype.exec" => {
                if self.regexp_plain(this) && !is_object(&arg(0)) {
                    return Ok(None);
                }
                ("exec", vec![this.clone(), arg(0)])
            }
            "RegExp.prototype.test" => {
                if !is_object(&arg(0)) && self.regexp_fast(this)? {
                    return Ok(None);
                }
                ("test", vec![this.clone(), arg(0)])
            }
            "String.prototype.matchAll" => {
                if nullish {
                    return Err(type_error("string receiver is null"));
                }
                ("stringMatchAll", vec![this.clone(), arg(0)])
            }
            "String.prototype.match" | "String.prototype.search" => {
                let pattern = arg(0);
                if nullish
                    || !is_object(this)
                        && (self.regexp_plain(&pattern) || !is_object(&pattern))
                        && self.regexp_prototype_pristine()?
                {
                    return Ok(None);
                }
                (
                    if name.ends_with("match") {
                        "stringMatch"
                    } else {
                        "stringSearch"
                    },
                    vec![this.clone(), pattern],
                )
            }
            "String.prototype.replace"
            | "String.prototype.replaceAll"
            | "String.prototype.split" => {
                let (pattern, second) = (arg(0), arg(1));
                if std::mem::take(&mut self.regexp_protocol.hook_checked) || nullish {
                    return Ok(None);
                }
                let replacer = !name.ends_with("split") && self.is_callable(&second);
                if !is_object(this)
                    && (!is_object(&second) || replacer)
                    && (!is_object(&pattern) || self.regexp_fast(&pattern)?)
                {
                    return Ok(None);
                }
                (
                    match name {
                        "String.prototype.replace" => "stringReplace",
                        "String.prototype.replaceAll" => "stringReplaceAll",
                        _ => "stringSplit",
                    },
                    vec![this.clone(), pattern, second],
                )
            }
            "String.prototype.startsWith"
            | "String.prototype.endsWith"
            | "String.prototype.includes" => {
                let search = arg(0);
                if std::mem::take(&mut self.regexp_protocol.hook_checked)
                    || nullish
                    || !is_object(&search)
                    || self.regexp_fast(&search)?
                {
                    return Ok(None);
                }
                (
                    match name {
                        "String.prototype.startsWith" => "stringStartsWith",
                        "String.prototype.endsWith" => "stringEndsWith",
                        _ => "stringIncludes",
                    },
                    vec![this.clone(), search, arg(1)],
                )
            }
            _ => return Err(invalid().into()),
        };
        self.regexp_run(helper, inputs, destination, host).map(Some)
    }

    fn regexp_run(
        &mut self,
        helper: &'static str,
        mut args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let function = self.regexp_helper(helper)?;
        args.push(JsValue::Object(self.regexp_protocol.intrinsic));
        self.invoke(function, JsValue::Undefined, args, destination, false, host)
    }

    /// Strict `Set(R, "lastIndex", value)`. Creation installs `lastIndex` as a
    /// non-configurable data property, so only its writability can reject.
    pub(super) fn regexp_set_last_index(&mut self, id: u64, value: f64) -> Result<(), Fault> {
        let property = self
            .get_object_mut(id)?
            .properties
            .iter_mut()
            .find(|property| property.key == key("lastIndex"))
            .ok_or_else(|| JsError::Internal("RegExp lastIndex is missing".into()))?;
        if !property.writable {
            return Err(type_error("RegExp lastIndex is read-only"));
        }
        property.value = JsValue::Number(value);
        Ok(())
    }

    /// RegExpBuiltinExec, ECMA-262 §22.2.7.2, from an already converted
    /// `lastIndex`.
    pub(super) fn regexp_builtin_exec(
        &mut self,
        value: &JsValue,
        text: &Arc<[u16]>,
        last_index: f64,
    ) -> ResultValue {
        let (JsValue::Object(id), Some(regex)) = (value, self.regex(value)) else {
            return Err(type_error("RegExp receiver required"));
        };
        let tracked = regex.global || regex.sticky;
        let start = if tracked { last_index } else { 0.0 };
        if start > text.len() as f64 {
            if tracked {
                self.regexp_set_last_index(*id, 0.0)?;
            }
            return Ok(JsValue::Null);
        }
        let (result, units) = regex.execute(
            text,
            start as usize,
            self.limits.fuel.saturating_sub(self.job_fuel),
        )?;
        self.charge_category(units, ChargeKind::Regex)?;
        if tracked {
            let end = result.as_ref().map_or(0.0, |matched| matched.end as f64);
            self.regexp_set_last_index(*id, end)?;
        }
        self.match_array(result, text, value)
    }

    fn regexp_iterator_state(&self, value: &JsValue) -> Result<u64, Fault> {
        if let JsValue::Object(id) = value
            && let ObjectKind::RegExpStringIterator(state) = self.get_object(*id)?.kind
        {
            return Ok(state);
        }
        Err(type_error("RegExp String Iterator receiver required"))
    }

    fn regexp_strings(&self, list: &JsValue) -> Result<Vec<Option<Arc<[u16]>>>, Fault> {
        let JsValue::Object(id) = list else {
            return Err(invalid().into());
        };
        let object = self.get_object(*id)?;
        let ObjectKind::Array(length) = object.kind else {
            return Err(invalid().into());
        };
        let mut values = vec![None; length as usize];
        for property in &object.properties {
            if let Some(index) = property_index(&property.key)
                && let (Some(slot), JsValue::String(text)) =
                    (values.get_mut(index as usize), &property.value)
            {
                *slot = Some(text.clone());
            }
        }
        Ok(values)
    }

    fn regexp_operation(
        &mut self,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(JsValue::String(operation)) = args.first() else {
            return Err(invalid().into());
        };
        let operation = String::from_utf16(operation).map_err(|_| invalid())?;
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let (a, b, c) = (arg(1), arg(2), arg(3));
        self.charge(1)?;
        let value = match operation.as_str() {
            "converter" => self.primitive_function()?,
            "regexpConstructor" => JsValue::Object(self.regexp_protocol.constructor),
            "method" => match a {
                JsValue::Undefined | JsValue::Null => JsValue::Undefined,
                value if self.is_callable(&value) => value,
                _ => return Err(type_error("symbol method is not a function")),
            },
            "execResult" => {
                if !is_object(&a) && !matches!(a, JsValue::Null) {
                    return Err(type_error("exec result is neither an object nor null"));
                }
                a
            }
            "requireRegExp" => {
                if !self.regexp_branded(&a) {
                    return Err(type_error("RegExp receiver required"));
                }
                a
            }
            "isRegExp" => JsValue::Boolean(self.regexp_branded(&a)),
            "isConstructor" => JsValue::Boolean(self.array_from_is_constructor(a)?),
            "same" => JsValue::Boolean(same_value(&a, &b)),
            "toLength" => JsValue::Number(length(number(&a)?)),
            "toUint32" => JsValue::Number(f64::from(to_i32(number(&a)?) as u32)),
            // ToIntegerOrInfinity clamped into the string, for a match position.
            "position" => JsValue::Number(integer(number(&a)?).clamp(0.0, number(&b)?)),
            "min" => JsValue::Number(number(&a)?.min(number(&b)?)),
            "captureCount" => JsValue::Number((number(&a)? - 1.0).max(0.0)),
            "length" => JsValue::Number(units(&a)?.len() as f64),
            "contains" => {
                let (flags, wanted) = (units(&a)?, units(&b)?);
                JsValue::Boolean(flags.iter().any(|unit| wanted.contains(unit)))
            }
            "advance" => {
                let (text, index) = (units(&a)?, number(&b)?);
                JsValue::Number(if index >= text.len() as f64 {
                    index + 1.0
                } else {
                    regexp_results::advance_string_index(
                        &text,
                        index as usize,
                        matches!(c, JsValue::Boolean(true)),
                    ) as f64
                })
            }
            "substring" => {
                let text = units(&a)?;
                let from = (number(&b)? as usize).min(text.len());
                let to = match c {
                    JsValue::Undefined => text.len(),
                    other => (number(&other)? as usize).clamp(from, text.len()),
                };
                self.charge_category((to - from) as u64, ChargeKind::String)?;
                self.charge_bytes((to - from) * 2)?;
                JsValue::utf16(text[from..to].to_vec())
            }
            "match" => self.regexp_builtin_exec(&a, &units(&b)?, number(&c)?)?,
            "create" => self.new_regex(units(&a)?.to_vec(), units(&b)?.to_vec())?,
            "iterator" => {
                let state = self.array(vec![
                    Some(a),
                    Some(b),
                    Some(c),
                    Some(arg(4)),
                    Some(JsValue::Boolean(false)),
                ])?;
                self.object(
                    ObjectKind::RegExpStringIterator(as_id(state)),
                    Some(self.regexp_protocol.iterator_prototype),
                )?
            }
            "iteratorState" => JsValue::Object(self.regexp_iterator_state(&a)?),
            "substitutionNames" => {
                let template = units(&a)?;
                let names = substitution_names(&template)
                    .into_iter()
                    .map(|name| Some(JsValue::utf16(name.to_vec())))
                    .collect::<Vec<_>>();
                self.charge_category(template.len() as u64, ChargeKind::String)?;
                self.charge_bytes(template.len() * 2 + names.len() * 32)?;
                self.array(names)?
            }
            "substitute" => {
                let (matched, text) = (units(&a)?, units(&b)?);
                let position = number(&c)? as usize;
                let captures = self.regexp_strings(&arg(4))?;
                let named = match arg(5) {
                    JsValue::Undefined => None,
                    list => Some(self.regexp_strings(&list)?),
                };
                let template = units(&arg(6))?;
                let mut output = Vec::new();
                get_substitution(
                    &matched,
                    &text,
                    position,
                    &captures,
                    named.as_deref(),
                    &template,
                    &mut output,
                );
                self.charge_category((template.len() + output.len()) as u64, ChargeKind::String)?;
                self.charge_bytes(output.len() * 2)?;
                if output.len() > self.limits.heap_bytes / 2 {
                    return Err(JsError::Resource("string length limit exceeded".into()).into());
                }
                JsValue::utf16(output)
            }
            "native" => {
                let name = String::from_utf16(&units(&a)?).map_err(|_| invalid())?;
                self.regexp_protocol.hook_checked = true;
                let result = self.call_builtin(
                    &name,
                    b,
                    args.get(3..).unwrap_or_default().to_vec(),
                    destination,
                    false,
                    host,
                );
                self.regexp_protocol.hook_checked = false;
                return result;
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }

    fn regexp_helper(&mut self, name: &'static str) -> Result<JsValue, JsError> {
        if let Some((_, helper)) = self
            .regexp_protocol
            .helpers
            .iter()
            .find(|(key, _)| *key == name)
        {
            return Ok(helper.clone());
        }
        let (params, code) = Self::regexp_helper_code(name)?;
        let mut parameters: Vec<String> = params.iter().map(|name| (*name).into()).collect();
        parameters.push("intrinsic".into());
        self.charge_bytes(std::mem::size_of::<(&str, JsValue)>())?;
        let helper = self.save_helper(
            format!("[[RegExp:{name}]]"),
            parameters,
            code.a.code,
            code.a.next + 1,
        )?;
        self.regexp_protocol.helpers.push((name, helper.clone()));
        Ok(helper)
    }

    fn regexp_helper_code(name: &str) -> Result<(&'static [&'static str], Code), JsError> {
        Ok(match name {
            // RegExp.prototype.exec, ECMA-262 §22.2.6.2.
            "exec" => {
                let params = &["regexp", "string"];
                let mut c = Code::new(params);
                c.a.op("requireRegExp", &[0]);
                let string = c.text(1);
                let result = c.builtin_exec(0, string);
                c.a.ret(result);
                (params, c)
            }
            // RegExp.prototype.test, §22.2.6.16.
            "test" => {
                let params = &["regexp", "string"];
                let mut c = Code::new(params);
                c.require_object(0, "RegExp.prototype.test requires an object receiver");
                let string = c.text(1);
                let result = c.regexp_exec(0, string);
                let failed = c.is_null(result);
                let matched = c.a.not(failed);
                c.a.ret(matched);
                (params, c)
            }
            // RegExp.prototype[@@match], §22.2.6.8.
            "match" => {
                let params = &["regexp", "string"];
                let mut c = Code::new(params);
                c.require_object(
                    0,
                    "RegExp.prototype[Symbol.match] requires an object receiver",
                );
                let string = c.text(1);
                let flags = c.flags(0);
                let global = c.contains(flags, "g");
                let single = c.a.unless(global);
                let full_unicode = c.full_unicode(flags);
                let zero = c.a.number(0.0);
                c.set(0, "lastIndex", zero);
                let matches = c.array();
                let count = c.counter(0.0);
                let first = c.a.string("0");
                let empty = c.a.string("");
                let start = c.a.at();
                let result = c.regexp_exec(0, string);
                let failed = c.is_null(result);
                let more = c.a.not(failed);
                let finished = c.a.unless(more);
                let value = c.a.get(result, first);
                let value = c.text(value);
                c.define(matches, count, value);
                let is_empty = c.equal(value, empty);
                let advanced = c.a.unless(is_empty);
                c.advance_last_index(0, string, full_unicode);
                c.a.land(advanced);
                c.increment(count);
                c.a.jump_to(start);
                c.a.land(finished);
                let none = c.equal(count, zero);
                let some = c.a.unless(none);
                let null = c.null;
                c.a.ret(null);
                c.a.land(some);
                c.a.ret(matches);
                c.a.land(single);
                let result = c.regexp_exec(0, string);
                c.a.ret(result);
                (params, c)
            }
            // RegExp.prototype[@@matchAll], §22.2.6.9.
            "matchAll" => {
                let params = &["regexp", "string"];
                let mut c = Code::new(params);
                c.require_object(
                    0,
                    "RegExp.prototype[Symbol.matchAll] requires an object receiver",
                );
                let string = c.text(1);
                let constructor = c.species_constructor(0);
                let flags = c.flags(0);
                let matcher = c.construct(constructor, &[0, flags]);
                let last_index = c.a.get_named(0, "lastIndex");
                let last_index = c.length_of(last_index);
                c.set(matcher, "lastIndex", last_index);
                let global = c.contains(flags, "g");
                let full_unicode = c.full_unicode(flags);
                let iterator = c.a.op("iterator", &[matcher, string, global, full_unicode]);
                c.a.ret(iterator);
                (params, c)
            }
            // %RegExpStringIteratorPrototype%.next, §22.2.9.2.1. The iterator
            // is marked done before `exec` runs, as an abrupt completion
            // finishes it, and reopened after a global match.
            "next" => {
                let params = &["iterator"];
                let mut c = Code::new(params);
                let state = c.a.op("iteratorState", &[0]);
                let slots: Vec<u16> = (0..5).map(|slot| c.a.number(f64::from(slot))).collect();
                let undefined = c.a.undefined;
                let done = c.a.get(state, slots[4]);
                let open = c.a.not(done);
                let closed = c.a.unless(open);
                let regexp = c.a.get(state, slots[0]);
                let string = c.a.get(state, slots[1]);
                let global = c.a.get(state, slots[2]);
                let full_unicode = c.a.get(state, slots[3]);
                let yes = c.a.boolean(true);
                c.define(state, slots[4], yes);
                let result = c.regexp_exec(regexp, string);
                let failed = c.is_null(result);
                let matched = c.a.not(failed);
                let exhausted = c.a.unless(matched);
                let last = c.a.unless(global);
                let first = c.a.string("0");
                let value = c.a.get(result, first);
                let value = c.text(value);
                let empty = c.a.string("");
                let is_empty = c.equal(value, empty);
                let advanced = c.a.unless(is_empty);
                c.advance_last_index(regexp, string, full_unicode);
                c.a.land(advanced);
                let no = c.a.boolean(false);
                c.define(state, slots[4], no);
                c.a.land(last);
                let step = c.iterator_result(result, false);
                c.a.ret(step);
                c.a.land(closed);
                c.a.land(exhausted);
                let step = c.iterator_result(undefined, true);
                c.a.ret(step);
                (params, c)
            }
            // RegExp.prototype[@@search], §22.2.6.12.
            "search" => {
                let params = &["regexp", "string"];
                let mut c = Code::new(params);
                c.require_object(
                    0,
                    "RegExp.prototype[Symbol.search] requires an object receiver",
                );
                let string = c.text(1);
                let previous = c.a.get_named(0, "lastIndex");
                let zero = c.a.number(0.0);
                let same = c.a.op("same", &[previous, zero]);
                let reset = c.a.not(same);
                let skip = c.a.unless(reset);
                c.set(0, "lastIndex", zero);
                c.a.land(skip);
                let result = c.regexp_exec(0, string);
                let current = c.a.get_named(0, "lastIndex");
                let same = c.a.op("same", &[current, previous]);
                let restore = c.a.not(same);
                let skip = c.a.unless(restore);
                c.set(0, "lastIndex", previous);
                c.a.land(skip);
                let failed = c.is_null(result);
                let found = c.a.unless(failed);
                let missing = c.a.number(-1.0);
                c.a.ret(missing);
                c.a.land(found);
                let index = c.a.get_named(result, "index");
                c.a.ret(index);
                (params, c)
            }
            // RegExp.prototype[@@split], §22.2.6.14.
            "split" => {
                let params = &["regexp", "string", "limit"];
                let mut c = Code::new(params);
                c.require_object(
                    0,
                    "RegExp.prototype[Symbol.split] requires an object receiver",
                );
                let string = c.text(1);
                let constructor = c.species_constructor(0);
                let flags = c.flags(0);
                let full_unicode = c.full_unicode(flags);
                let new_flags = c.a.reg();
                c.a.mov(new_flags, flags);
                let sticky = c.contains(flags, "y");
                let has_sticky = c.a.not(sticky);
                let keep = c.a.unless(has_sticky);
                let suffix = c.a.string("y");
                let extended = c.a.binary(B::Add, flags, suffix);
                c.a.mov(new_flags, extended);
                c.a.land(keep);
                let splitter = c.construct(constructor, &[0, new_flags]);
                let parts = c.array();
                let count = c.counter(0.0);
                let limit = c.a.number(4_294_967_295.0);
                let unlimited = c.is_undefined(2);
                let given = c.a.not(unlimited);
                let default = c.a.unless(given);
                let converted = c.unary(JsUnaryOp::Plus, 2);
                let converted = c.a.op("toUint32", &[converted]);
                c.a.mov(limit, converted);
                c.a.land(default);
                let zero = c.a.number(0.0);
                let none = c.equal(limit, zero);
                let some = c.a.unless(none);
                c.a.ret(parts);
                c.a.land(some);
                let size = c.a.op("length", &[string]);
                let is_empty = c.equal(size, zero);
                let non_empty = c.a.unless(is_empty);
                let result = c.regexp_exec(splitter, string);
                let failed = c.is_null(result);
                let matched = c.a.not(failed);
                let whole = c.a.unless(matched);
                c.a.ret(parts);
                c.a.land(whole);
                c.define(parts, zero, string);
                c.a.ret(parts);
                c.a.land(non_empty);
                let p = c.counter(0.0);
                let q = c.counter(0.0);
                let start = c.a.at();
                let more = c.a.binary(B::Less, q, size);
                let finished = c.a.unless(more);
                c.set(splitter, "lastIndex", q);
                let result = c.regexp_exec(splitter, string);
                let failed = c.is_null(result);
                let matched = c.a.not(failed);
                let no_match = c.a.unless(matched);
                let end = c.a.get_named(splitter, "lastIndex");
                let end = c.length_of(end);
                let end = c.a.op("min", &[end, size]);
                let stuck = c.equal(end, p);
                let moved = c.a.not(stuck);
                let no_progress = c.a.unless(moved);
                let piece = c.a.op("substring", &[string, p, q]);
                c.define(parts, count, piece);
                c.increment(count);
                let full = c.equal(count, limit);
                let room = c.a.unless(full);
                c.a.ret(parts);
                c.a.land(room);
                c.a.mov(p, end);
                let captures = c.a.get_named(result, "length");
                let captures = c.length_of(captures);
                let captures = c.a.op("captureCount", &[captures]);
                let index = c.counter(1.0);
                let capture_start = c.a.at();
                let pending = c.a.binary(B::LessEqual, index, captures);
                let captured = c.a.unless(pending);
                let capture = c.a.get(result, index);
                c.define(parts, count, capture);
                c.increment(index);
                c.increment(count);
                let full = c.equal(count, limit);
                let room = c.a.unless(full);
                c.a.ret(parts);
                c.a.land(room);
                c.a.jump_to(capture_start);
                c.a.land(captured);
                c.a.mov(q, p);
                c.a.jump_to(start);
                c.a.land(no_match);
                c.a.land(no_progress);
                let next = c.a.op("advance", &[string, q, full_unicode]);
                c.a.mov(q, next);
                c.a.jump_to(start);
                c.a.land(finished);
                let tail = c.a.op("substring", &[string, p, size]);
                c.define(parts, count, tail);
                c.a.ret(parts);
                (params, c)
            }
            // RegExp.prototype[@@replace], §22.2.6.11.
            "replace" => {
                let params = &["regexp", "string", "replaceValue"];
                let mut c = Code::new(params);
                c.require_object(
                    0,
                    "RegExp.prototype[Symbol.replace] requires an object receiver",
                );
                let string = c.text(1);
                let size = c.a.op("length", &[string]);
                let undefined = c.a.undefined;
                let functional = c.unary(JsUnaryOp::IsCallable, 2);
                let template = c.a.reg();
                c.a.mov(template, undefined);
                let names = c.a.reg();
                c.a.mov(names, undefined);
                let is_template = c.a.not(functional);
                let callable = c.a.unless(is_template);
                let converted = c.text(2);
                c.a.mov(template, converted);
                c.a.op_into(names, "substitutionNames", &[template]);
                c.a.land(callable);
                let flags = c.flags(0);
                let global = c.contains(flags, "g");
                let full_unicode = c.full_unicode(flags);
                let zero = c.a.number(0.0);
                let single = c.a.unless(global);
                c.set(0, "lastIndex", zero);
                c.a.land(single);
                let results = c.array();
                let found = c.counter(0.0);
                let first = c.a.string("0");
                let empty = c.a.string("");
                let start = c.a.at();
                let result = c.regexp_exec(0, string);
                let failed = c.is_null(result);
                let matched = c.a.not(failed);
                let exhausted = c.a.unless(matched);
                c.define(results, found, result);
                c.increment(found);
                let once = c.a.unless(global);
                let value = c.a.get(result, first);
                let value = c.text(value);
                let is_empty = c.equal(value, empty);
                let advanced = c.a.unless(is_empty);
                c.advance_last_index(0, string, full_unicode);
                c.a.land(advanced);
                c.a.jump_to(start);
                c.a.land(exhausted);
                c.a.land(once);

                let accumulated = c.a.string("");
                let next_position = c.counter(0.0);
                let current = c.counter(0.0);
                let each = c.a.at();
                let pending = c.a.binary(B::Less, current, found);
                let finished = c.a.unless(pending);
                let result = c.a.get(results, current);
                let captures_length = c.a.get_named(result, "length");
                let captures_length = c.length_of(captures_length);
                let capture_count = c.a.op("captureCount", &[captures_length]);
                let matched = c.a.get(result, first);
                let matched = c.text(matched);
                let match_length = c.a.op("length", &[matched]);
                let position = c.a.get_named(result, "index");
                let position = c.unary(JsUnaryOp::Plus, position);
                let position = c.a.op("position", &[position, size]);
                let captures = c.array();
                let stored = c.counter(0.0);
                let index = c.counter(1.0);
                let capture_start = c.a.at();
                let more = c.a.binary(B::LessEqual, index, capture_count);
                let captured = c.a.unless(more);
                let capture = c.a.reg();
                let raw = c.a.get(result, index);
                c.a.mov(capture, raw);
                let absent = c.is_undefined(capture);
                let present = c.a.not(absent);
                let skip = c.a.unless(present);
                let converted = c.text(capture);
                c.a.mov(capture, converted);
                c.a.land(skip);
                c.define(captures, stored, capture);
                c.increment(stored);
                c.increment(index);
                c.a.jump_to(capture_start);
                c.a.land(captured);
                let groups = c.a.get_named(result, "groups");
                let replacement = c.a.reg();
                let by_template = c.a.unless(functional);
                // Call(replaceValue, undefined, « matched, ...captures, position, S, groups? »)
                let list = c.a.reg();
                c.a.code.push(I::ArgumentsNew { dst: list });
                c.a.code.push(I::ArgumentsAppend {
                    list,
                    value: matched,
                });
                let item = c.counter(0.0);
                let item_start = c.a.at();
                let more = c.a.binary(B::Less, item, stored);
                let appended = c.a.unless(more);
                let value = c.a.get(captures, item);
                c.a.code.push(I::ArgumentsAppend { list, value });
                c.increment(item);
                c.a.jump_to(item_start);
                c.a.land(appended);
                c.a.code.push(I::ArgumentsAppend {
                    list,
                    value: position,
                });
                c.a.code.push(I::ArgumentsAppend {
                    list,
                    value: string,
                });
                let no_groups = c.is_undefined(groups);
                let has_groups = c.a.not(no_groups);
                let skip = c.a.unless(has_groups);
                c.a.code.push(I::ArgumentsAppend {
                    list,
                    value: groups,
                });
                c.a.land(skip);
                let value = c.a.reg();
                c.a.code.push(I::CallArguments {
                    dst: value,
                    callee: 2,
                    this: undefined,
                    list,
                });
                let converted = c.text(value);
                c.a.mov(replacement, converted);
                let replaced = c.a.jump();
                c.a.land(by_template);
                // GetSubstitution reads each `$<name>` from ToObject(groups).
                let resolved = c.a.reg();
                c.a.mov(resolved, undefined);
                let no_groups = c.is_undefined(groups);
                let has_groups = c.a.not(no_groups);
                let unnamed = c.a.unless(has_groups);
                let null_groups = c.is_null(groups);
                c.throw_if(null_groups, "groups is null");
                let values = c.array();
                c.a.mov(resolved, values);
                let name_count = c.a.get_named(names, "length");
                let name_index = c.counter(0.0);
                let name_start = c.a.at();
                let more = c.a.binary(B::Less, name_index, name_count);
                let named = c.a.unless(more);
                let name = c.a.get(names, name_index);
                let capture = c.a.reg();
                let raw = c.a.get(groups, name);
                c.a.mov(capture, raw);
                let absent = c.is_undefined(capture);
                let present = c.a.not(absent);
                let skip = c.a.unless(present);
                let converted = c.text(capture);
                c.a.mov(capture, converted);
                c.a.land(skip);
                c.define(resolved, name_index, capture);
                c.increment(name_index);
                c.a.jump_to(name_start);
                c.a.land(named);
                c.a.land(unnamed);
                c.a.op_into(
                    replacement,
                    "substitute",
                    &[matched, string, position, captures, resolved, template],
                );
                c.a.land(replaced);
                let ahead = c.a.binary(B::GreaterEqual, position, next_position);
                let behind = c.a.unless(ahead);
                let between = c.a.op("substring", &[string, next_position, position]);
                let grown = c.a.binary(B::Add, accumulated, between);
                let grown = c.a.binary(B::Add, grown, replacement);
                c.a.mov(accumulated, grown);
                let after = c.a.binary(B::Add, position, match_length);
                c.a.mov(next_position, after);
                c.a.land(behind);
                c.increment(current);
                c.a.jump_to(each);
                c.a.land(finished);
                let tail = c.a.op("substring", &[string, next_position, size]);
                let whole = c.a.binary(B::Add, accumulated, tail);
                c.a.ret(whole);
                (params, c)
            }
            // String.prototype.match and search, §22.1.3.13 and §22.1.3.21.
            "stringMatch" | "stringSearch" => {
                let symbol = if name == "stringMatch" {
                    JsWellKnownSymbol::Match
                } else {
                    JsWellKnownSymbol::Search
                };
                let params = &["receiver", "regexp"];
                let mut c = Code::new(params);
                let object = c.is_object(1);
                let primitive = c.a.unless(object);
                c.dispatch(1, symbol, &[0]);
                c.a.land(primitive);
                c.create_and_invoke(1, "", symbol, 0);
                (params, c)
            }
            // String.prototype.matchAll, §22.1.3.14.
            "stringMatchAll" => {
                let params = &["receiver", "regexp"];
                let mut c = Code::new(params);
                let object = c.is_object(1);
                let primitive = c.a.unless(object);
                c.require_global(1, "String.prototype.matchAll requires a global RegExp");
                c.dispatch(1, JsWellKnownSymbol::MatchAll, &[0]);
                c.a.land(primitive);
                c.create_and_invoke(1, "g", JsWellKnownSymbol::MatchAll, 0);
                (params, c)
            }
            // String.prototype.replace and replaceAll with an object operand,
            // §22.1.3.19 and §22.1.3.20. Without a hook the string algorithm
            // continues natively from the converted strings.
            "stringReplace" | "stringReplaceAll" => {
                let params = &["receiver", "searchValue", "replaceValue"];
                let mut c = Code::new(params);
                let object = c.is_object(1);
                let primitive = c.a.unless(object);
                if name == "stringReplaceAll" {
                    c.require_global(1, "String.prototype.replaceAll requires a global RegExp");
                }
                c.dispatch(1, JsWellKnownSymbol::Replace, &[0, 2]);
                c.a.land(primitive);
                let string = c.text(0);
                let search = c.text(1);
                let replacement = c.a.reg();
                c.a.mov(replacement, 2);
                let functional = c.unary(JsUnaryOp::IsCallable, 2);
                let template = c.a.not(functional);
                let callable = c.a.unless(template);
                let converted = c.text(2);
                c.a.mov(replacement, converted);
                c.a.land(callable);
                let result = c.native(
                    if name == "stringReplace" {
                        "String.prototype.replace"
                    } else {
                        "String.prototype.replaceAll"
                    },
                    string,
                    &[search, replacement],
                );
                c.a.ret(result);
                (params, c)
            }
            // String.prototype.split with an object operand, §22.1.3.23.
            "stringSplit" => {
                let params = &["receiver", "separator", "limit"];
                let mut c = Code::new(params);
                let object = c.is_object(1);
                let primitive = c.a.unless(object);
                c.dispatch(1, JsWellKnownSymbol::Split, &[0, 2]);
                c.a.land(primitive);
                let string = c.text(0);
                let limit = c.a.reg();
                c.a.mov(limit, 2);
                let unlimited = c.is_undefined(2);
                let given = c.a.not(unlimited);
                let skip = c.a.unless(given);
                let converted = c.unary(JsUnaryOp::Plus, 2);
                c.a.op_into(limit, "toUint32", &[converted]);
                c.a.land(skip);
                // ToString(undefined) is unobservable; the native tail needs
                // the missing separator to return the whole string.
                let separator = c.a.reg();
                c.a.mov(separator, 1);
                let missing = c.is_undefined(1);
                let present = c.a.not(missing);
                let skip = c.a.unless(present);
                let converted = c.text(1);
                c.a.mov(separator, converted);
                c.a.land(skip);
                let result = c.native("String.prototype.split", string, &[separator, limit]);
                c.a.ret(result);
                (params, c)
            }
            // The IsRegExp rejection of startsWith, endsWith and includes.
            "stringStartsWith" | "stringEndsWith" | "stringIncludes" => {
                let params = &["receiver", "search", "position"];
                let mut c = Code::new(params);
                let string = c.text(0);
                let is_regexp = c.is_regexp(1);
                c.throw_if(
                    is_regexp,
                    "regular expression is not a string search argument",
                );
                let search = c.text(1);
                let result = c.native(
                    match name {
                        "stringStartsWith" => "String.prototype.startsWith",
                        "stringEndsWith" => "String.prototype.endsWith",
                        _ => "String.prototype.includes",
                    },
                    string,
                    &[search, 2],
                );
                c.a.ret(result);
                (params, c)
            }
            _ => return Err(invalid()),
        })
    }
}
