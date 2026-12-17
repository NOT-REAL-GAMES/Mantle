//! Observable Promise algorithms expressed as resumable interpreter frames.
use super::*;
use crate::js::runtime::array_like::Code;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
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
fn callable(c: &mut Code, value: u16) {
    c.emit(I::Unary {
        dst: 40,
        op: JsUnaryOp::IsCallable,
        value,
    });
    let yes = c.unless(40);
    let done = c.jump();
    c.patch(yes, c.at());
    c.emit(I::ThrowTypeError {
        message: "Promise operation requires a callable".into(),
    });
    c.patch(done, c.at());
}
fn get(c: &mut Code, dst: u16, obj: u16, name: &str) {
    c.constant(41, C::String(key(name).into()));
    c.get(dst, obj, 41);
}
fn catch(c: &mut Code, reg: u16) -> usize {
    c.emit(I::PushCatch {
        target: 0,
        register: reg,
    })
}
fn patch_catch(c: &mut Code, at: usize) {
    let target = c.at();
    if let I::PushCatch { target: t, .. } = &mut c.0[at] {
        *t = target;
    }
}
fn drain(c: &mut Code, id: u16) {
    let start = c.at();
    c.native(40, "drain", &[id]);
    let end = c.unless(40);
    c.back(start);
    c.patch(end, c.at());
}
fn cap_parts(c: &mut Code, cap: u16) {
    c.native(20, "capPromise", &[cap]);
    c.native(21, "capResolve", &[cap]);
    c.native(22, "capReject", &[cap]);
}
impl JsRuntime {
    pub(in crate::js::runtime) fn promise_helper(
        &mut self,
        operation: &str,
    ) -> Result<JsValue, JsError> {
        let name = format!("[[Promise {operation}]]");
        if let Some(v) = self.cached_helper(&name) {
            return Ok(v);
        }
        let mut c = init();
        match operation {
            "asyncAwait" => {
                c.native(9, "defaultConstructor", &[]);
                c.native(9, "resolve", &[9, 1]);
                c.native(10, "awaitSuspend", &[0, 9]);
                c.ret(10);
            }
            "asyncComplete" => {
                c.native(9, "resolveValue", &[0, 1]);
                c.ret(0);
            }
            "asyncRejected" => {
                c.native(9, "reject", &[0, 1]);
                drain(&mut c, 0);
                c.ret(0);
            }
            "capability" => {
                c.native(9, "constructor", &[0]);
                c.native(9, "newCap", &[]);
                c.native(10, "executor", &[9]);
                c.emit(I::Construct {
                    dst: 11,
                    callee: 0,
                    args: vec![10],
                });
                c.native(9, "finishCap", &[9, 11]);
                c.ret(9);
            }
            "species" => {
                get(&mut c, 9, 0, "constructor");
                c.native(10, "defaultConstructor", &[]);
                c.binary(40, B::StrictEqual, 9, 3);
                let has = c.unless(40);
                c.ret(10);
                c.patch(has, c.at());
                c.emit(I::Unary {
                    dst: 40,
                    op: JsUnaryOp::IsObject,
                    value: 9,
                });
                let bad = c.unless(40);
                c.native(11, "speciesKey", &[]);
                c.get(9, 9, 11);
                c.binary(40, B::StrictEqual, 9, 3);
                let def1 = c.unless(40);
                c.ret(10);
                c.patch(def1, c.at());
                c.constant(11, C::Null);
                c.binary(40, B::StrictEqual, 9, 11);
                let def2 = c.unless(40);
                c.ret(10);
                c.patch(def2, c.at());
                c.native(9, "constructor", &[9]);
                c.ret(9);
                c.patch(bad, c.at());
                c.emit(I::ThrowTypeError {
                    message: "Promise constructor is not an object".into(),
                });
            }
            "constructor" => {
                callable(&mut c, 0);
                get(&mut c, 9, 1, "prototype");
                c.native(9, "newPromise", &[9, 1]);
                c.native(10, "resolving", &[9]);
                cap_parts(&mut c, 10);
                let failed = catch(&mut c, 23);
                c.call(24, 0, 3, &[21, 22]);
                c.emit(I::PopCatch);
                c.ret(9);
                patch_catch(&mut c, failed);
                c.call(24, 22, 3, &[23]);
                c.ret(9);
            }
            "resolveValue" => {
                c.binary(40, B::StrictEqual, 0, 1);
                let other = c.unless(40);
                c.native(9, "selfError", &[]);
                c.native(40, "reject", &[0, 9]);
                drain(&mut c, 0);
                c.ret(3);
                c.patch(other, c.at());
                c.emit(I::Unary {
                    dst: 40,
                    op: JsUnaryOp::IsObject,
                    value: 1,
                });
                let primitive = c.unless(40);
                let failed = catch(&mut c, 23);
                get(&mut c, 9, 1, "then");
                c.emit(I::PopCatch);
                c.emit(I::Unary {
                    dst: 40,
                    op: JsUnaryOp::IsCallable,
                    value: 9,
                });
                let not_callable = c.unless(40);
                c.native(40, "thenable", &[0, 1, 9]);
                c.ret(3);
                patch_catch(&mut c, failed);
                c.native(40, "reject", &[0, 23]);
                drain(&mut c, 0);
                c.ret(3);
                c.patch(primitive, c.at());
                c.patch(not_callable, c.at());
                c.native(40, "fulfill", &[0, 1]);
                drain(&mut c, 0);
                c.ret(3);
            }
            "drain" => {
                drain(&mut c, 0);
                c.ret(3);
            }
            "thenable" => {
                c.native(9, "resolving", &[0]);
                cap_parts(&mut c, 9);
                let failed = catch(&mut c, 23);
                c.call(24, 4, 1, &[21, 22]);
                c.emit(I::PopCatch);
                c.ret(3);
                patch_catch(&mut c, failed);
                c.call(24, 22, 3, &[23]);
                c.ret(3);
            }
            "reaction" => {
                // a handler, b argument, c rejection flag, d capability or undefined.
                let failed = catch(&mut c, 23);
                c.binary(40, B::StrictEqual, 0, 3);
                let callable = c.unless(40);
                let fulfill = c.unless(4);
                c.emit(I::Throw { value: 1 });
                c.patch(fulfill, c.at());
                c.mov(24, 1);
                let handled = c.jump();
                c.patch(callable, c.at());
                c.call(24, 0, 3, &[1]);
                c.patch(handled, c.at());
                c.emit(I::PopCatch);
                c.binary(40, B::StrictEqual, 5, 3);
                let has_cap = c.unless(40);
                c.ret(3);
                c.patch(has_cap, c.at());
                c.native(21, "capResolve", &[5]);
                c.call(25, 21, 3, &[24]);
                c.ret(3);
                patch_catch(&mut c, failed);
                c.binary(40, B::StrictEqual, 5, 3);
                let has_reject = c.unless(40);
                c.emit(I::Throw { value: 23 });
                c.patch(has_reject, c.at());
                c.native(22, "capReject", &[5]);
                c.call(25, 22, 3, &[23]);
                c.ret(3);
            }
            "then" => {
                c.native(9, "brand", &[0]);
                c.native(10, "species", &[0]);
                c.native(11, "capability", &[10]);
                c.native(40, "perform", &[0, 1, 4, 11]);
                c.native(20, "capPromise", &[11]);
                c.ret(20);
            }
            "catch" => {
                get(&mut c, 9, 0, "then");
                c.call(10, 9, 0, &[3, 1]);
                c.ret(10);
            }
            "resolve" => {
                c.native(40, "object", &[0]);
                c.native(40, "isPromise", &[1]);
                let other = c.unless(40);
                get(&mut c, 9, 1, "constructor");
                c.binary(40, B::StrictEqual, 0, 9);
                let different = c.unless(40);
                c.ret(1);
                c.patch(other, c.at());
                c.patch(different, c.at());
                c.native(9, "capability", &[0]);
                cap_parts(&mut c, 9);
                c.call(24, 21, 3, &[1]);
                c.ret(20);
            }
            "reject" => {
                c.native(9, "capability", &[0]);
                cap_parts(&mut c, 9);
                c.call(24, 22, 3, &[1]);
                c.ret(20);
            }
            "withResolvers" => {
                c.native(9, "capability", &[0]);
                cap_parts(&mut c, 9);
                c.native(24, "capRecord", &[20, 21, 22]);
                c.ret(24);
            }
            "try" => {
                // b owns the original actual argument List until the terminal
                // call hands its exact buffer receipt to the callback.
                c.native(9, "capability", &[0]);
                cap_parts(&mut c, 9);
                let failed = catch(&mut c, 23);
                c.native(24, "tryCall", &[1]);
                c.emit(I::PopCatch);
                c.call(25, 21, 3, &[24]);
                c.ret(20);
                patch_catch(&mut c, failed);
                c.call(25, 22, 3, &[23]);
                c.ret(20);
            }
            _ => return Err(JsError::Verification("unknown Promise helper".into())),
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
