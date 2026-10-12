//! Resumable async-generator queue, yield and delegation algorithms.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
use array_like::Code;
fn init() -> Code {
    let mut c = Code(Vec::new());
    for (dst, name) in [
        (0, "a"),
        (1, "b"),
        (4, "c"),
        (5, "d"),
        (8, "e"),
        (2, "intrinsic"),
    ] {
        c.emit(I::GetName {
            dst,
            name: name.into(),
        });
    }
    c.constant(3, C::Undefined);
    c
}
fn catch(c: &mut Code, register: u16) -> usize {
    c.emit(I::PushCatch {
        target: 0,
        register,
    })
}
fn caught(c: &mut Code, at: usize) {
    let target = c.at();
    if let I::PushCatch { target: slot, .. } = &mut c.0[at] {
        *slot = target;
    }
}
fn equal(c: &mut Code, input: u16, value: f64) -> usize {
    c.constant(39, C::Number(value));
    c.binary(40, B::StrictEqual, input, 39);
    c.unless(40)
}
fn get(c: &mut Code, dst: u16, object: u16, name: &str) {
    c.constant(41, C::String(key(name).into()));
    c.get(dst, object, 41);
}
fn nullish(c: &mut Code, input: u16) -> [usize; 2] {
    c.binary(40, B::StrictEqual, input, 3);
    let not_undefined = c.unless(40);
    let undefined = c.jump();
    c.patch(not_undefined, c.at());
    c.constant(39, C::Null);
    c.binary(40, B::StrictEqual, input, 39);
    let not_null = c.unless(40);
    let null = c.jump();
    c.patch(not_null, c.at());
    [undefined, null]
}
impl JsRuntime {
    pub(in crate::js::runtime) fn async_generator_helper(
        &mut self,
        operation: &str,
    ) -> Result<JsValue, JsError> {
        let name = format!("[[AsyncGenerator {operation}]]");
        if let Some(value) = self.cached_helper(&name) {
            return Ok(value);
        }
        let mut c = init();
        match operation {
            "request" => {
                c.native(20, "capPromise", &[5]);
                let failed = catch(&mut c, 23);
                c.native(9, "enqueue", &[0, 1, 4, 5]);
                c.native(9, "driver", &[0]);
                c.emit(I::PopCatch);
                c.ret(20);
                caught(&mut c, failed);
                c.native(22, "capReject", &[5]);
                c.call(9, 22, 3, &[23]);
                c.ret(20);
            }
            "await" => {
                c.native(9, "resolve", &[1]);
                c.native(9, "wait", &[0, 9]);
                c.ret(9);
            }
            "yield" => {
                c.emit(I::Await { dst: 9, value: 1 });
                c.emit(I::YieldResult {
                    mode: 10,
                    value: 11,
                    result: 9,
                });
                let not_throw = equal(&mut c, 10, 1.0);
                c.emit(I::Throw { value: 11 });
                c.patch(not_throw, c.at());
                let not_return = equal(&mut c, 10, 2.0);
                c.emit(I::Await { dst: 11, value: 11 });
                c.emit(I::GeneratorReturn { value: 11 });
                c.patch(not_return, c.at());
                c.ret(11);
            }
            "driver" => {
                let again = c.at();
                let no_complete = c.unless(1);
                // Shift the request before any resolving-function guest Get.
                c.native(20, "takeCap", &[0]);
                let fulfill = c.unless(5);
                c.native(21, "capReject", &[20]);
                c.mov(22, 4);
                let call = c.jump();
                c.patch(fulfill, c.at());
                c.native(21, "capResolve", &[20]);
                c.native(22, "result", &[4, 8]);
                c.patch(call, c.at());
                c.call(23, 21, 3, &[22]);
                c.native(23, "settled", &[0, 8]);
                c.patch(no_complete, c.at());
                c.native(9, "action", &[0]);
                let not_idle = equal(&mut c, 9, 0.0);
                c.ret(3);
                c.patch(not_idle, c.at());
                let not_resume = equal(&mut c, 9, 1.0);
                c.native(23, "resume", &[0]);
                c.ret(3);
                c.patch(not_resume, c.at());
                c.native(4, "frontValue", &[0]);
                c.constant(1, C::Boolean(true));
                c.constant(8, C::Boolean(true));
                let not_return = equal(&mut c, 9, 2.0);
                let failed = catch(&mut c, 23);
                c.native(10, "resolve", &[4]);
                c.native(23, "waitReturn", &[0, 10]);
                c.emit(I::PopCatch);
                c.ret(3);
                caught(&mut c, failed);
                c.native(24, "returnFailed", &[0]);
                c.mov(4, 23);
                c.constant(5, C::Boolean(true));
                c.back(again);
                c.patch(not_return, c.at());
                c.native(5, "frontThrow", &[0]);
                let throwing = c.unless(5);
                c.back(again);
                c.patch(throwing, c.at());
                c.mov(4, 3);
                c.back(again);
            }
            "delegate" => {
                // a=iterable, b=iterator.read, c=iterator.object.
                c.emit(I::GetAsyncIterator { dst: 0, value: 0 });
                c.constant(9, C::Number(1.0));
                c.call(10, 1, 3, &[0, 9]); // iterator
                c.constant(9, C::Number(2.0));
                c.call(11, 1, 3, &[0, 9]); // captured next
                c.constant(12, C::Number(0.0));
                c.mov(13, 3);
                let again = c.at();
                let not_next = equal(&mut c, 12, 0.0);
                c.call(14, 11, 10, &[13]);
                let result = c.jump();
                c.patch(not_next, c.at());
                let returning = equal(&mut c, 12, 1.0);
                get(&mut c, 15, 10, "throw");
                let missing = nullish(&mut c, 15);
                c.call(14, 15, 10, &[13]);
                let throw_result = c.jump();
                for jump in missing {
                    c.patch(jump, c.at());
                }
                let close = c.emit(I::PushFinally { target: 0 });
                let run = c.emit(I::RunFinally { resume: 0 });
                c.patch(close, c.at());
                c.emit(I::AsyncIteratorClose { iterator: 0 });
                c.emit(I::EndFinally);
                let after = c.at();
                if let I::RunFinally { resume } = &mut c.0[run] {
                    *resume = after;
                }
                c.emit(I::ThrowTypeError {
                    message: "delegated async iterator has no throw method".into(),
                });
                c.patch(returning, c.at());
                get(&mut c, 15, 10, "return");
                let missing = nullish(&mut c, 15);
                c.call(14, 15, 10, &[13]);
                let return_result = c.jump();
                for jump in missing {
                    c.patch(jump, c.at());
                }
                c.emit(I::Await { dst: 13, value: 13 });
                c.emit(I::GeneratorReturn { value: 13 });
                for jump in [result, throw_result, return_result] {
                    c.patch(jump, c.at());
                }
                c.emit(I::Await { dst: 14, value: 14 });
                c.call(14, 4, 3, &[14]);
                get(&mut c, 15, 14, "done");
                let yielding = c.unless(15);
                get(&mut c, 13, 14, "value");
                let normal = equal(&mut c, 12, 2.0);
                c.emit(I::GeneratorReturn { value: 13 });
                c.patch(normal, c.at());
                c.ret(13);
                c.patch(yielding, c.at());
                get(&mut c, 14, 14, "value");
                c.emit(I::YieldResult {
                    mode: 12,
                    value: 13,
                    result: 14,
                });
                // Every return resumption is unwrapped before live return Get.
                let other = equal(&mut c, 12, 2.0);
                let failed = catch(&mut c, 23);
                c.emit(I::Await { dst: 13, value: 13 });
                c.emit(I::PopCatch);
                let unwrapped = c.jump();
                caught(&mut c, failed);
                c.mov(13, 23);
                c.constant(12, C::Number(1.0));
                c.patch(other, c.at());
                c.patch(unwrapped, c.at());
                c.back(again);
            }
            _ => return Err(invalid()),
        }
        self.save_helper(
            name,
            vec![
                "a".into(),
                "b".into(),
                "c".into(),
                "d".into(),
                "e".into(),
                "intrinsic".into(),
            ],
            c.0,
            48,
        )
    }
}
