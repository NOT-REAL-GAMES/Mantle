//! Verified, resumable constructor algorithms; no mutable public helper lookup.
use super::*;

struct Code {
    code: Vec<I>,
    intrinsic: u16,
    undefined: u16,
}
impl Code {
    fn new(params: &[&str], intrinsic: u16, undefined: u16) -> Self {
        let mut c = Self {
            code: Vec::new(),
            intrinsic,
            undefined,
        };
        for (i, name) in params.iter().enumerate() {
            c.emit(I::GetName {
                dst: i as u16,
                name: (*name).into(),
            });
        }
        c.constant(undefined, C::Undefined);
        c
    }
    fn emit(&mut self, instruction: I) -> usize {
        let n = self.code.len();
        self.code.push(instruction);
        n
    }
    fn here(&self) -> usize {
        self.code.len()
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn string(&mut self, dst: u16, text: &str) {
        self.constant(dst, C::String(key(text).into()));
    }
    fn mov(&mut self, dst: u16, src: u16) {
        self.emit(I::Move { dst, src });
    }
    fn get(&mut self, dst: u16, object: u16, name: &str) {
        self.string(60, name);
        self.emit(I::GetProperty {
            dst,
            object,
            key: 60,
        });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
        });
    }
    fn native(&mut self, dst: u16, operation: &str, args: &[u16]) {
        self.string(61, operation);
        let mut arguments = vec![61];
        arguments.extend_from_slice(args);
        self.call(dst, self.intrinsic, self.undefined, &arguments);
    }
    fn binary(&mut self, dst: u16, op: B, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op,
            left,
            right,
        });
    }
    fn number(&mut self, dst: u16, value: u16) {
        self.emit(I::Unary {
            dst,
            op: JsUnaryOp::Plus,
            value,
        });
    }
    fn text(&mut self, dst: u16, value: u16) {
        self.emit(I::ToString { dst, value });
    }
    fn unless(&mut self, condition: u16) -> usize {
        self.emit(I::JumpIfFalse {
            condition,
            target: 0,
        })
    }
    fn jump(&mut self) -> usize {
        self.emit(I::Jump { target: 0 })
    }
    fn patch(&mut self, at: usize) {
        let target = self.here();
        match &mut self.code[at] {
            I::Jump { target: t } | I::JumpIfFalse { target: t, .. } => *t = target,
            _ => unreachable!(),
        }
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
    fn prototype(&mut self, dst: u16, target: u16, fallback: u16) {
        self.get(dst, target, "prototype");
        self.native(dst, "prototype", &[dst, fallback, target]);
    }
}

impl JsRuntime {
    pub(super) fn reflect_construct_helper(&mut self) -> Result<JsValue, JsError> {
        self.reflect_arguments_helper(true)
    }

    pub(in crate::js::runtime) fn reflect_arguments_helper(
        &mut self,
        construct: bool,
    ) -> Result<JsValue, JsError> {
        let name = if construct {
            "[[ReflectConstruct]]"
        } else {
            "[[ReflectApply]]"
        };
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let params = ["target", "context", "argumentsList", "intrinsic"];
        let mut c = Code::new(&params, 3, 4);
        c.constant(5, C::Number(0.0));
        c.constant(6, C::Number(1.0));
        c.native(2, "arrayLike", &[2]);
        c.get(7, 2, "length");
        c.number(7, 7);
        c.native(7, "length", &[7]);
        c.native(8, "newList", &[]);
        c.mov(9, 5);
        let start = c.here();
        c.binary(10, B::Less, 9, 7);
        let done = c.unless(10);
        c.emit(I::GetProperty {
            dst: 11,
            object: 2,
            key: 9,
        });
        c.emit(I::ArgumentsAppend { list: 8, value: 11 });
        c.binary(9, B::Add, 9, 6);
        c.emit(I::Jump { target: start });
        c.patch(done);
        c.native(
            12,
            if construct { "construct" } else { "apply" },
            &[0, 8, 1],
        );
        c.ret(12);
        self.save_helper(name.into(), params.map(str::to_owned).into(), c.code, 64)
    }

    pub(super) fn guest_constructor_helper(&mut self) -> Result<JsValue, JsError> {
        const NAME: &str = "[[GuestConstructorPrototype]]";
        if let Some(helper) = self.cached_helper(NAME) {
            return Ok(helper);
        }
        let params = [
            "function",
            "newTarget",
            "argumentsList",
            "intrinsic",
            "fallback",
        ];
        let mut c = Code::new(&params, 3, 5);
        c.prototype(6, 1, 4);
        c.native(7, "ordinary", &[6]);
        c.native(8, "guest", &[0, 2, 1, 7]);
        c.ret(8);
        self.save_helper(NAME.into(), params.map(str::to_owned).into(), c.code, 64)
    }

    pub(super) fn native_constructor_helper(
        &mut self,
        name: &str,
        count: usize,
    ) -> Result<JsValue, JsError> {
        let family = if name == "AggregateError" {
            "AggregateError"
        } else if self.error_prototypes.contains_key(name) {
            "Error"
        } else {
            name
        };
        let cache = format!(
            "[[NativeConstructor:{family}:{}]]",
            if family == "Date" { count } else { 0 }
        );
        if let Some(helper) = self.cached_helper(&cache) {
            return Ok(helper);
        }
        let params = [
            "active",
            "newTarget",
            "a0",
            "a1",
            "argc",
            "intrinsic",
            "primitive",
            "a2",
            "a3",
            "a4",
            "a5",
            "a6",
            "fallback",
            "construct",
        ];
        let mut c = Code::new(&params, 5, 14);
        c.constant(15, C::Number(0.0));
        c.constant(16, C::Number(1.0));
        c.constant(17, C::Null);
        c.constant(18, C::Boolean(false));
        c.constant(19, C::Boolean(true));
        match family {
            "Object" => {
                // Entry already handled active Object's special ToObject path.
                c.prototype(20, 1, 12);
                c.native(21, "ordinary", &[20]);
                c.ret(21);
            }
            "String" | "Number" | "Boolean" => {
                if family == "Boolean" {
                    c.native(21, "boolean", &[2]);
                } else {
                    c.binary(22, B::StrictEqual, 4, 15);
                    let present = c.unless(22);
                    if family == "String" {
                        c.string(21, "");
                    } else {
                        c.mov(21, 15);
                    }
                    let done = c.jump();
                    c.patch(present);
                    if family == "String" {
                        c.text(21, 2);
                    } else {
                        // Number explicitly permits BigInt; other numeric
                        // constructor operands still use abstract ToNumber.
                        c.emit(I::Unary {
                            dst: 21,
                            op: JsUnaryOp::NumberConvert,
                            value: 2,
                        });
                    }
                    c.patch(done);
                }
                c.prototype(20, 1, 12);
                c.native(22, "boxed", &[20, 21]);
                c.ret(22);
            }
            "Date" => {
                if count == 0 {
                    c.native(21, "now", &[]);
                } else if count == 1 {
                    c.native(22, "dateBrand", &[2]);
                    let other = c.unless(22);
                    c.native(21, "dateTime", &[2]);
                    let captured = c.jump();
                    c.patch(other);
                    c.string(23, "default");
                    c.call(21, 6, 14, &[2, 23]);
                    c.native(21, "dateSingle", &[21]);
                    c.patch(captured);
                } else {
                    let arguments = [2, 3, 7, 8, 9, 10, 11];
                    for register in arguments.into_iter().take(count) {
                        c.number(register, register);
                    }
                    c.native(21, "dateParts", &arguments[..count]);
                }
                c.prototype(20, 1, 12);
                c.native(22, "dateCreate", &[20, 21]);
                c.ret(22);
            }
            "Error" | "AggregateError" => {
                let (message_argument, options_argument) = if family == "AggregateError" {
                    (3, 7)
                } else {
                    (2, 3)
                };
                c.prototype(20, 1, 12);
                c.native(21, "error", &[20]);
                c.binary(22, B::StrictEqual, message_argument, 14);
                let message = c.unless(22);
                let skip_message = c.jump();
                c.patch(message);
                c.text(23, message_argument);
                c.string(24, "message");
                c.native(25, "hidden", &[21, 24, 23]);
                c.patch(skip_message);
                c.native(22, "errorOptions", &[options_argument]);
                let no_options = c.unless(22);
                c.string(24, "cause");
                c.binary(22, B::In, 24, options_argument);
                let no_cause = c.unless(22);
                c.emit(I::GetProperty {
                    dst: 23,
                    object: options_argument,
                    key: 24,
                });
                c.native(25, "hidden", &[21, 24, 23]);
                c.patch(no_cause);
                c.patch(no_options);
                if family == "AggregateError" {
                    // IteratorToList follows message/cause initialization. A
                    // failed next/done/value operation propagates without
                    // IteratorClose, exactly like the abstract operation.
                    // The fresh intrinsic Array is a private List accumulator:
                    // definitions never consult mutable Array.prototype.
                    c.emit(I::GetIterator { dst: 26, value: 2 });
                    c.emit(I::Array {
                        dst: 27,
                        items: vec![],
                    });
                    c.mov(28, 15);
                    let next = c.here();
                    c.emit(I::IteratorStep {
                        dst: 22,
                        iterator: 26,
                    });
                    let done = c.unless(22);
                    c.emit(I::IteratorValue {
                        dst: 23,
                        iterator: 26,
                    });
                    c.emit(I::DefineDataProperty {
                        object: 27,
                        key: 28,
                        value: 23,
                    });
                    c.binary(28, B::Add, 28, 16);
                    c.emit(I::Jump { target: next });
                    c.patch(done);
                    c.string(24, "errors");
                    c.native(25, "hidden", &[21, 24, 27]);
                }
                c.ret(21);
            }
            "RegExp" => {
                // IsRegExp performs @@match Get only on objects. The genuine
                // matcher brand is a separate predicate used again below.
                c.native(20, "object", &[2]);
                let primitive = c.unless(20);
                c.emit(I::WellKnownSymbol {
                    dst: 21,
                    symbol: JsWellKnownSymbol::Match,
                });
                c.emit(I::GetProperty {
                    dst: 21,
                    object: 2,
                    key: 21,
                });
                c.binary(22, B::StrictEqual, 21, 14);
                let match_present = c.unless(22);
                c.native(20, "regexpBrand", &[2]);
                let classified = c.jump();
                c.patch(match_present);
                // ToBoolean has no guest conversion; conditional uses its truthiness.
                c.mov(20, 21);
                let custom = c.jump();
                c.patch(primitive);
                c.mov(20, 18);
                c.patch(classified);
                c.patch(custom);
                let no_regexp = c.unless(20);
                let ordinary_call = c.unless(13);
                let skip_return = c.jump();
                c.patch(ordinary_call);
                c.binary(22, B::StrictEqual, 3, 14);
                let flags_present = c.unless(22);
                c.get(21, 2, "constructor");
                c.binary(22, B::StrictEqual, 21, 0);
                let different = c.unless(22);
                c.ret(2);
                c.patch(different);
                c.patch(flags_present);
                c.patch(skip_return);
                c.patch(no_regexp);
                c.native(22, "regexpBrand", &[2]);
                let unbranded = c.unless(22);
                c.native(23, "regexpSource", &[2]);
                c.binary(22, B::StrictEqual, 3, 14);
                let explicit_flags = c.unless(22);
                c.native(24, "regexpFlags", &[2]);
                let branded_ready = c.jump();
                c.patch(explicit_flags);
                c.mov(24, 3);
                let branded_explicit = c.jump();
                c.patch(unbranded);
                let ordinary_pattern = c.unless(20);
                c.get(23, 2, "source");
                c.binary(22, B::StrictEqual, 3, 14);
                let custom_explicit = c.unless(22);
                c.get(24, 2, "flags");
                let custom_ready = c.jump();
                c.patch(custom_explicit);
                c.mov(24, 3);
                let custom_flags_ready = c.jump();
                c.patch(ordinary_pattern);
                c.mov(23, 2);
                c.mov(24, 3);
                c.patch(branded_ready);
                c.patch(branded_explicit);
                c.patch(custom_ready);
                c.patch(custom_flags_ready);
                c.prototype(25, 1, 12);
                c.native(26, "regexpAllocate", &[25]);
                for register in [23, 24] {
                    c.binary(22, B::StrictEqual, register, 14);
                    let defined = c.unless(22);
                    c.string(register, "");
                    let ready = c.jump();
                    c.patch(defined);
                    c.text(register, register);
                    c.patch(ready);
                }
                c.native(26, "regexpInitialize", &[26, 23, 24]);
                c.ret(26);
            }
            _ => return Err(invalid()),
        }
        self.save_helper(cache, params.map(str::to_owned).into(), c.code, 64)
    }
}
