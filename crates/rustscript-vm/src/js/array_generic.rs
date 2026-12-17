//! Generic Array operations, ECMA-262 edition 16 §23.1. Snapshot only length;
//! property reads, callbacks, coercions and writes remain live and resumable.
//! The helper builder, numeric admission and own-data definition are shared
//! with the existing Array algorithms. Locale output reuses owned text scratch.
use super::array_like::{Code, MAX_LENGTH};
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

#[path = "array_fill.rs"]
mod fill;

fn invalid() -> JsError {
    JsError::Verification("invalid generic Array continuation".into())
}
fn list_index(value: JsValue) -> Result<usize, JsError> {
    let JsValue::Number(index) = value else {
        return Err(invalid());
    };
    if index.is_finite() && index >= 0.0 && index.fract() == 0.0 && index < usize::MAX as f64 {
        Ok(index as usize)
    } else {
        Err(invalid())
    }
}

// Registers 46 and 47 hold private intrinsics. Shared Code uses 40..45 for
// temporary operations; 50..51 belong only to the text-copy loop below.
fn private(c: &mut Code, dst: u16, callee: u16, name: &str, args: &[u16]) {
    c.constant(45, C::String(key(name).into()));
    let mut inputs = vec![45];
    inputs.extend_from_slice(args);
    c.call(dst, callee, 3, &inputs);
}
fn append_text(c: &mut Code, state: u16, text: u16) {
    c.mov(50, 5);
    private(c, 51, 47, "textLength", &[text]);
    let (start, done) = c.loop_if_less(50, 51);
    private(c, 50, 47, "textChunk", &[state, text, 50]);
    c.back(start);
    c.patch(done, c.at());
}
fn relative(c: &mut Code, target: u16) {
    c.number(target, target);
    c.native(target, "relative", &[target, 8]);
}
fn end_index(c: &mut Code, target: u16, argument: u32) {
    c.arg(target, argument);
    c.binary(40, B::StrictEqual, target, 3);
    let explicit = c.unless(40);
    c.mov(target, 8);
    let done = c.jump();
    c.patch(explicit, c.at());
    relative(c, target);
    c.patch(done, c.at());
}

impl JsRuntime {
    fn array_generic_function(&mut self) -> Result<JsValue, JsError> {
        if self.array_generic_intrinsic == 0 {
            let JsValue::Object(id) = self.builtin("[[arrayGeneric]]")? else {
                return Err(invalid());
            };
            self.array_generic_intrinsic = id;
        }
        Ok(JsValue::Object(self.array_generic_intrinsic))
    }

    pub(super) fn call_array_generic(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "Object.prototype.toLocaleString" {
            let helper = self.object_locale_helper()?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![this],
                destination,
                false,
                host,
            );
        }
        let of = name == "Array.of";
        let object = if of {
            this
        } else {
            if matches!(this, JsValue::Null | JsValue::Undefined) {
                return Err(
                    JsException::type_error("array method receiver is null or undefined").into(),
                );
            }
            self.box_value(this)?
        };
        let constructor = of && self.array_from_is_constructor(object.clone())?;
        let helper = self.array_generic_helper(name)?;
        let common = self.array_like_function()?;
        let private = self.array_generic_function()?;
        if of {
            let count = args.len();
            let list = self.arguments_adopt(args)?;
            let result = self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    object,
                    list.clone(),
                    common,
                    private,
                    JsValue::Undefined,
                    JsValue::Number(count as f64),
                    JsValue::Boolean(constructor),
                ],
                destination,
                false,
                host,
            );
            return self.claim_constructor_list(result, list);
        }
        let text = if name == "Array.prototype.toLocaleString" {
            self.typed_methods_intrinsic()?
        } else {
            JsValue::Undefined
        };
        // These prototype methods inspect at most three actual arguments.
        // Unused extras are not retained through a potentially yielding call.
        let arguments = self.fresh_array_values(args.into_iter().take(3).map(Some))?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![object, arguments, common, private, text],
            destination,
            false,
            host,
        )
    }

    pub(super) fn call_array_generic_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(operation) = arg(0) else {
            return Err(invalid().into());
        };
        let result = match operation.as_ref() {
            // fillChunk: only proved ordinary writes can share a native slice.
            [102, 105, 108, 108, 67, 104, 117, 110, 107] => {
                let (JsValue::Number(start), JsValue::Number(end)) = (arg(2), arg(3)) else {
                    return Err(invalid().into());
                };
                JsValue::Number(self.array_fill_chunk(&arg(1), start, end, &arg(4))?)
            }
            // listValue: no temporary guest Array or public mutable lookup.
            [108, 105, 115, 116, 86, 97, 108, 117, 101] => {
                let list = arg(1);
                let index = list_index(arg(2))?;
                let value = self.arguments_value_ref(&list, index)?;
                let bytes = value_bytes(value);
                let work = match value {
                    JsValue::HostFunction(name) => name.len() as u64 + 1,
                    _ => 1,
                };
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                self.arguments_value_ref(&list, index)?.clone()
            }
            // dropList: disarm only after the owned storage has been released.
            [100, 114, 111, 112, 76, 105, 115, 116] => {
                let list = arg(1);
                let JsValue::Object(id) = list else {
                    return Err(invalid().into());
                };
                if self
                    .frames
                    .last()
                    .is_none_or(|frame| frame.typed_list != Some(id))
                {
                    return Err(invalid().into());
                }
                self.arguments_drop(&list)?;
                self.frames
                    .last_mut()
                    .expect("validated list owner")
                    .typed_list = None;
                JsValue::Undefined
            }
            // present: host Get/ownKeys cannot substitute for exact HasProperty.
            [112, 114, 101, 115, 101, 110, 116] => {
                let JsValue::Object(id) = arg(1) else {
                    return Err(JsException::unsupported(
                        "native array HasProperty requires an exact capability",
                    )
                    .into());
                };
                let JsValue::Number(index) = arg(2) else {
                    return Err(invalid().into());
                };
                if !(0.0..=MAX_LENGTH as f64).contains(&index) || index.fract() != 0.0 {
                    return Err(invalid().into());
                }
                // A nonnegative safe integer has at most sixteen decimal units.
                self.charge(16)?;
                self.charge_bytes(32)?;
                if self.chain_has_proxy(&arg(1)) {
                    return self.internal_has(id, pkey(&number_string(index)), destination, host);
                }
                JsValue::Boolean(self.reflect_has(id, &pkey(&number_string(index)))?)
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }

    fn array_generic_helper(&mut self, method: &str) -> Result<JsValue, JsError> {
        let name = format!("[[Generic:{method}]]");
        if let Some(helper) = self.cached_helper(&name) {
            return Ok(helper);
        }
        let mut c = if method == "Array.of" {
            // Same register contract as Code::new, but the arguments are a
            // branded private List, not an object with a public length getter.
            let mut c = Code(Vec::new());
            for (dst, name) in ["object", "argumentsList", "intrinsic"].iter().enumerate() {
                c.emit(I::GetName {
                    dst: dst as u16,
                    name: (*name).into(),
                });
            }
            c.constant(3, C::Undefined);
            c.constant(4, C::String(key("length").into()));
            c.constant(5, C::Number(0.0));
            c.constant(6, C::Number(1.0));
            c.constant(7, C::Number(MAX_LENGTH as f64));
            c.emit(I::GetName {
                dst: 9,
                name: "count".into(),
            });
            c.emit(I::GetName {
                dst: 48,
                name: "constructor".into(),
            });
            c
        } else {
            Code::new()
        };
        c.emit(I::GetName {
            dst: 46,
            name: "generic".into(),
        });
        c.emit(I::GetName {
            dst: 47,
            name: "text".into(),
        });
        if method == "Array.of" {
            Self::generic_of_code(&mut c);
        } else {
            c.length();
            match method {
                "Array.prototype.at" => Self::generic_at_code(&mut c),
                "Array.prototype.fill" => Self::generic_fill_code(&mut c),
                "Array.prototype.copyWithin" => Self::generic_copy_within_code(&mut c),
                "Array.prototype.find"
                | "Array.prototype.findIndex"
                | "Array.prototype.findLast"
                | "Array.prototype.findLastIndex" => Self::generic_find_code(&mut c, method),
                "Array.prototype.toLocaleString" => Self::generic_locale_code(&mut c),
                _ => return Err(invalid()),
            }
        }
        self.save_helper(
            name,
            [
                "object",
                "argumentsList",
                "intrinsic",
                "generic",
                "text",
                "count",
                "constructor",
            ]
            .map(str::to_owned)
            .into(),
            c.0,
            52,
        )
    }

    fn generic_of_code(c: &mut Code) {
        let default = c.unless(48);
        c.emit(I::Construct {
            dst: 10,
            callee: 0,
            args: vec![9],
        });
        let constructed = c.jump();
        c.patch(default, c.at());
        c.native(10, "create", &[9]);
        c.patch(constructed, c.at());
        c.mov(11, 5);
        let (start, done) = c.loop_if_less(11, 9);
        private(c, 12, 46, "listValue", &[1, 11]);
        c.define(10, 11, 12);
        c.increment(11);
        c.back(start);
        c.patch(done, c.at());
        private(c, 12, 46, "dropList", &[1]);
        c.set(10, 4, 9);
        c.ret(10);
    }
    fn generic_at_code(c: &mut Code) {
        c.arg(10, 0);
        c.number(10, 10);
        c.native(10, "integer", &[10]);
        c.binary(11, B::Less, 10, 5);
        let positive = c.unless(11);
        c.binary(10, B::Add, 8, 10);
        c.patch(positive, c.at());
        c.binary(11, B::GreaterEqual, 10, 5);
        let negative = c.unless(11);
        c.binary(11, B::Less, 10, 8);
        let past_end = c.unless(11);
        c.get(12, 0, 10);
        c.ret(12);
        c.patch(negative, c.at());
        c.patch(past_end, c.at());
        c.ret(3);
    }
    fn generic_fill_code(c: &mut Code) {
        c.arg(10, 0);
        c.arg(11, 1);
        relative(c, 11);
        end_index(c, 12, 2);
        let (start, done) = c.loop_if_less(11, 12);
        private(c, 13, 46, "fillChunk", &[0, 11, 12, 10]);
        c.binary(14, B::StrictEqual, 13, 11);
        let advanced = c.unless(14);
        // An unsafe proof must not rescan the same large property vector on
        // every slow Set. Continue ordinary observable writes for one chunk.
        c.constant(15, C::Number(fill::CHUNK as f64));
        c.binary(15, B::Add, 11, 15);
        c.native(15, "min", &[15, 12]);
        let (slow, slow_done) = c.loop_if_less(11, 15);
        c.set(0, 11, 10);
        c.increment(11);
        c.back(slow);
        c.patch(slow_done, c.at());
        c.back(start);
        c.patch(advanced, c.at());
        c.mov(11, 13);
        c.back(start);
        c.patch(done, c.at());
        c.ret(0);
    }
    fn generic_copy_within_code(c: &mut Code) {
        c.arg(10, 0);
        relative(c, 10);
        c.arg(11, 1);
        relative(c, 11);
        end_index(c, 12, 2);
        c.binary(13, B::Subtract, 12, 11);
        c.binary(14, B::Subtract, 8, 10);
        c.native(13, "min", &[13, 14]);
        c.mov(15, 6);
        c.binary(14, B::Less, 11, 10);
        let forward = c.unless(14);
        c.binary(14, B::Add, 11, 13);
        c.binary(14, B::Less, 10, 14);
        let nonoverlap = c.unless(14);
        c.constant(15, C::Number(-1.0));
        c.binary(11, B::Add, 11, 13);
        c.decrement(11);
        c.binary(10, B::Add, 10, 13);
        c.decrement(10);
        c.patch(forward, c.at());
        c.patch(nonoverlap, c.at());
        let start = c.at();
        c.binary(14, B::Greater, 13, 5);
        let done = c.unless(14);
        private(c, 14, 46, "present", &[0, 11]);
        let absent = c.unless(14);
        c.get(14, 0, 11);
        c.set(0, 10, 14);
        let copied = c.jump();
        c.patch(absent, c.at());
        c.delete(0, 10);
        c.patch(copied, c.at());
        c.binary(11, B::Add, 11, 15);
        c.binary(10, B::Add, 10, 15);
        c.decrement(13);
        c.back(start);
        c.patch(done, c.at());
        c.ret(0);
    }
    fn generic_find_code(c: &mut Code, method: &str) {
        let descending = method.contains("Last");
        let index = method.ends_with("Index");
        c.arg(10, 0);
        c.arg(11, 1);
        c.native(14, "callable", &[10]);
        let invalid = c.unless(14);
        if descending {
            c.binary(12, B::Subtract, 8, 6);
        } else {
            c.mov(12, 5);
        }
        let start = c.at();
        if descending {
            c.binary(14, B::GreaterEqual, 12, 5);
        } else {
            c.binary(14, B::Less, 12, 8);
        }
        let done = c.unless(14);
        // FindViaPredicate deliberately Get-visits holes, including holes made
        // by an earlier callback; do not use the sparse HasProperty shortcut.
        c.get(13, 0, 12);
        c.call(14, 10, 11, &[13, 12, 0]);
        let missed = c.unless(14);
        c.ret(if index { 12 } else { 13 });
        c.patch(missed, c.at());
        if descending {
            c.decrement(12);
        } else {
            c.increment(12);
        }
        c.back(start);
        c.patch(done, c.at());
        if index {
            c.constant(14, C::Number(-1.0));
            c.ret(14);
        } else {
            c.ret(3);
        }
        c.patch(invalid, c.at());
        c.emit(I::ThrowTypeError {
            message: "array predicate is not callable".into(),
        });
    }
    fn generic_locale_code(c: &mut Code) {
        // Edition16 non-Intl policy, matching the existing Number/TypedArray
        // implementation: comma separator and zero arguments to element calls.
        c.constant(10, C::String(key(",").into()));
        private(c, 11, 47, "scratch", &[]);
        c.mov(12, 5);
        let (start, done) = c.loop_if_less(12, 8);
        c.binary(14, B::Greater, 12, 5);
        let first = c.unless(14);
        append_text(c, 11, 10);
        c.patch(first, c.at());
        c.get(13, 0, 12);
        c.binary(14, B::StrictEqual, 13, 3);
        let defined = c.unless(14);
        let skip_undefined = c.jump();
        c.patch(defined, c.at());
        c.constant(14, C::Null);
        c.binary(14, B::StrictEqual, 13, 14);
        let present = c.unless(14);
        let skip_null = c.jump();
        c.patch(present, c.at());
        c.constant(14, C::String(key("toLocaleString").into()));
        c.get(15, 13, 14);
        c.call(13, 15, 13, &[]);
        c.emit(I::ToString { dst: 13, value: 13 });
        append_text(c, 11, 13);
        c.patch(skip_undefined, c.at());
        c.patch(skip_null, c.at());
        c.increment(12);
        c.back(start);
        c.patch(done, c.at());
        private(c, 10, 47, "textFinish", &[11]);
        c.ret(10);
    }
    fn object_locale_helper(&mut self) -> Result<JsValue, JsError> {
        const NAME: &str = "[[ObjectLocaleString]]";
        if let Some(helper) = self.cached_helper(NAME) {
            return Ok(helper);
        }
        self.save_helper(
            NAME.into(),
            vec!["receiver".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "receiver".into(),
                },
                I::Constant {
                    dst: 2,
                    value: C::String(key("toString").into()),
                },
                I::GetProperty {
                    dst: 1,
                    object: 0,
                    key: 2,
                },
                I::Call {
                    dst: 0,
                    callee: 1,
                    this: 0,
                    args: vec![],
                },
                I::Return { value: 0 },
            ],
            3,
        )
    }
}

#[cfg(test)]
#[path = "array_generic_tests.rs"]
mod tests;
