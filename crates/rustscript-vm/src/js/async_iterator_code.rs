use super::*;
use JsConstant as C;
use JsInstruction as I;

struct Code {
    code: Vec<I>,
    native: u16,
}
impl Code {
    fn new(params: &[&str], native: u16) -> Self {
        let mut c = Self {
            code: vec![],
            native,
        };
        for (dst, name) in params.iter().enumerate() {
            c.emit(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        c.constant(30, C::Undefined);
        c
    }
    fn at(&self) -> usize {
        self.code.len()
    }
    fn emit(&mut self, instruction: I) -> usize {
        let at = self.at();
        self.code.push(instruction);
        at
    }
    fn patch(&mut self, at: usize) {
        let target = self.at();
        match &mut self.code[at] {
            I::Jump { target: slot }
            | I::JumpIfFalse { target: slot, .. }
            | I::PushCatch { target: slot, .. }
            | I::PushFinally { target: slot } => *slot = target,
            I::RunFinally { resume } => *resume = target,
            _ => unreachable!("async iterator branch"),
        }
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.to_vec(),
        });
    }
    fn op(&mut self, dst: u16, op: u8, args: &[u16]) {
        self.constant(31, C::Number(f64::from(op)));
        let mut operands = vec![31];
        operands.extend_from_slice(args);
        self.call(dst, self.native, 30, &operands);
    }
    fn get(&mut self, dst: u16, object: u16, name: &str) {
        self.constant(32, C::String(key(name).into()));
        self.emit(I::GetProperty {
            dst,
            object,
            key: 32,
        });
    }
    fn read(&mut self, dst: u16, record: u16, slot: u8) {
        self.constant(32, C::Number(f64::from(slot)));
        self.op(dst, 5, &[record, 32]);
    }
    fn absent(&mut self, value: u16) {
        self.emit(I::Binary {
            dst: 29,
            op: JsBinaryOp::StrictEqual,
            left: value,
            right: 30,
        });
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
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
    fn await_value(&mut self, value: u16) {
        self.emit(I::Await { dst: value, value });
    }
    fn optional_call(&mut self, dst: u16, method: u16, receiver: u16) {
        let absent = self.unless(2);
        self.call(dst, method, receiver, &[1]);
        let end = self.jump();
        self.patch(absent);
        self.call(dst, method, receiver, &[]);
        self.patch(end);
    }
    fn finish_record(&mut self, record: u16) {
        self.constant(28, C::Boolean(true));
        self.op(28, 6, &[record, 28, 30]);
    }
    fn close_sync(&mut self, record: u16, error: Option<u16>) {
        self.op(20, 8, &[record]);
        let handler = self.emit(I::PushFinally { target: 0 });
        let resume = if let Some(error) = error {
            self.emit(I::Rethrow { value: error });
            None
        } else {
            Some(self.emit(I::RunFinally { resume: 0 }))
        };
        self.patch(handler);
        self.emit(I::IteratorClose { iterator: 20 });
        self.emit(I::EndFinally);
        if let Some(resume) = resume {
            self.patch(resume);
        }
    }
}
impl JsRuntime {
    pub(in crate::js::runtime::async_iterators) fn async_iterator_helper(
        &mut self,
        operation: &str,
    ) -> Result<JsValue, JsError> {
        let name = format!("[[Async iterator {operation}]]");
        if let Some(helper) = self.cached_helper(&name) {
            return Ok(helper);
        }
        let (params, mut c) = match operation {
            "get" | "step" => {
                let params = ["value", "native"];
                (params.to_vec(), Code::new(&params, 1))
            }
            "close" => {
                let params = ["record", "throwing", "native"];
                (params.to_vec(), Code::new(&params, 2))
            }
            "next" | "return" | "throw" => {
                let params = ["receiver", "value", "present", "native"];
                (params.to_vec(), Code::new(&params, 3))
            }
            _ => return Err(invalid()),
        };
        match operation {
            "get" => {
                c.emit(I::WellKnownSymbol {
                    dst: 32,
                    symbol: JsWellKnownSymbol::AsyncIterator,
                });
                c.emit(I::GetProperty {
                    dst: 4,
                    object: 0,
                    key: 32,
                });
                c.op(4, 1, &[4]);
                c.absent(4);
                let async_method = c.unless(29);
                c.emit(I::GetIterator { dst: 5, value: 0 });
                c.op(6, 3, &[5]);
                // CreateAsyncFromSyncIterator performs an ordinary Get(next).
                c.get(7, 6, "next");
                c.op(8, 2, &[6, 7]);
                c.ret(8);
                c.patch(async_method);
                c.call(6, 4, 0, &[]);
                c.op(6, 0, &[6]);
                c.get(7, 6, "next");
                c.op(8, 2, &[6, 7]);
                c.ret(8);
            }
            "step" => {
                c.read(4, 0, 0);
                let active = c.unless(4);
                c.constant(4, C::Boolean(false));
                c.ret(4);
                c.patch(active);
                c.read(5, 0, 1);
                c.read(6, 0, 2);
                let catch = c.emit(I::PushCatch {
                    target: 0,
                    register: 15,
                });
                c.call(7, 6, 5, &[]);
                c.await_value(7);
                c.op(7, 0, &[7]);
                c.get(8, 7, "done");
                let value = c.unless(8);
                c.emit(I::PopCatch);
                c.finish_record(0);
                c.constant(4, C::Boolean(false));
                c.ret(4);
                c.patch(value);
                c.get(9, 7, "value");
                c.emit(I::PopCatch);
                c.constant(8, C::Boolean(false));
                c.op(4, 6, &[0, 8, 9]);
                c.ret(4);
                c.patch(catch);
                c.finish_record(0);
                c.emit(I::Rethrow { value: 15 });
            }
            "close" => {
                c.read(4, 0, 0);
                let active = c.unless(4);
                c.ret(30);
                c.patch(active);
                c.read(5, 0, 1);
                c.finish_record(0);
                let catch = c.emit(I::PushCatch {
                    target: 0,
                    register: 15,
                });
                c.get(6, 5, "return");
                c.op(6, 1, &[6]);
                c.absent(6);
                let present = c.unless(29);
                c.emit(I::PopCatch);
                c.ret(30);
                c.patch(present);
                c.call(7, 6, 5, &[]);
                c.await_value(7);
                // Await precedes the original-throw precedence test.
                let validate = c.unless(1);
                c.emit(I::PopCatch);
                c.ret(30);
                c.patch(validate);
                c.op(7, 0, &[7]);
                c.emit(I::PopCatch);
                c.ret(30);
                c.patch(catch);
                let rethrow = c.unless(1);
                c.ret(30);
                c.patch(rethrow);
                c.emit(I::Rethrow { value: 15 });
            }
            "next" | "return" | "throw" => {
                // This is an ordinary async helper: its intrinsic capability is
                // allocated before receiver validation and all observable Gets.
                c.op(4, 4, &[0]);
                c.read(5, 4, 1);
                if operation == "next" {
                    c.read(6, 4, 2);
                } else {
                    c.get(6, 5, operation);
                    c.op(6, 1, &[6]);
                    c.absent(6);
                    let present = c.unless(29);
                    if operation == "return" {
                        c.constant(8, C::Boolean(true));
                        c.op(9, 7, &[1, 8]);
                        c.ret(9);
                    } else {
                        c.close_sync(4, None);
                        c.emit(I::ThrowTypeError {
                            message: "synchronous iterator has no throw method".into(),
                        });
                    }
                    c.patch(present);
                }
                c.optional_call(7, 6, 5);
                c.op(7, 0, &[7]);
                // These two getters are outside the rejection-close handler.
                c.get(8, 7, "done");
                c.emit(I::Unary {
                    dst: 8,
                    op: JsUnaryOp::Not,
                    value: 8,
                });
                c.emit(I::Unary {
                    dst: 8,
                    op: JsUnaryOp::Not,
                    value: 8,
                });
                c.get(9, 7, "value");
                if operation == "return" {
                    c.await_value(9);
                } else {
                    let needs_close = c.unless(8);
                    c.await_value(9);
                    let finished = c.jump();
                    c.patch(needs_close);
                    let catch = c.emit(I::PushCatch {
                        target: 0,
                        register: 15,
                    });
                    c.await_value(9);
                    c.emit(I::PopCatch);
                    let success = c.jump();
                    c.patch(catch);
                    c.close_sync(4, Some(15));
                    c.patch(success);
                    c.patch(finished);
                }
                c.op(10, 7, &[9, 8]);
                c.ret(10);
            }
            _ => unreachable!(),
        }
        let params = params.into_iter().map(str::to_owned).collect();
        if matches!(operation, "next" | "return" | "throw") {
            self.save_async_helper(name, params, c.code, 33)
        } else {
            self.save_helper(name, params, c.code, 33)
        }
    }
}
