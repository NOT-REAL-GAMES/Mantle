use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

// 30..33 are builder temporaries; all persistent algorithm state is in 0..29.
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
        for (i, n) in params.iter().enumerate() {
            c.emit(I::GetName {
                dst: i as u16,
                name: (*n).into(),
            });
        }
        c.constant(30, C::Undefined);
        c
    }
    fn emit(&mut self, i: I) -> usize {
        let n = self.code.len();
        self.code.push(i);
        n
    }
    fn at(&self) -> usize {
        self.code.len()
    }
    fn patch(&mut self, n: usize) {
        let t = self.at();
        match &mut self.code[n] {
            I::Jump { target } | I::JumpIfFalse { target, .. } | I::PushCatch { target, .. } => {
                *target = t
            }
            _ => unreachable!("Iterator branch"),
        }
    }
    fn jump(&mut self) -> usize {
        self.emit(I::Jump { target: 0 })
    }
    fn back(&mut self, target: usize) {
        self.emit(I::Jump { target });
    }
    fn unless(&mut self, condition: u16) -> usize {
        self.emit(I::JumpIfFalse {
            condition,
            target: 0,
        })
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn mov(&mut self, dst: u16, src: u16) {
        self.emit(I::Move { dst, src });
    }
    fn binary(&mut self, dst: u16, op: B, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op,
            left,
            right,
        });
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
        self.constant(31, C::Number(op.into()));
        let mut a = vec![31];
        a.extend_from_slice(args);
        self.call(dst, self.native, 30, &a);
    }
    fn get(&mut self, dst: u16, object: u16, name: &str) {
        self.constant(32, C::String(key(name).into()));
        self.emit(I::GetProperty {
            dst,
            object,
            key: 32,
        });
    }
    fn absent(&mut self, value: u16) -> usize {
        self.constant(32, C::Null);
        self.binary(33, B::StrictEqual, value, 32);
        self.binary(32, B::StrictEqual, value, 30);
        self.binary(33, B::BitOr, 33, 32);
        self.unless(33)
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
    fn close(&mut self, record: u16, throwing: bool) {
        self.constant(28, C::Boolean(throwing));
        self.op(29, 13, &[record, 28]);
    }
    fn read(&mut self, dst: u16, record: u16, slot: u8) {
        self.constant(27, C::Number(slot.into()));
        self.op(dst, 14, &[record, 27]);
    }
    fn state(&mut self, dst: u16, slot: u8) {
        self.constant(27, C::Number(slot.into()));
        self.op(dst, 6, &[0, 27]);
    }
    fn step(&mut self, record: u16, dst: u16, value: bool) {
        self.emit(if value {
            I::IteratorStep {
                dst,
                iterator: record,
            }
        } else {
            I::IteratorSkip {
                dst,
                iterator: record,
            }
        });
    }
    fn value(&mut self, dst: u16, record: u16) {
        self.emit(I::IteratorValue {
            dst,
            iterator: record,
        });
    }
    fn catch(&mut self, reg: u16) -> usize {
        self.emit(I::PushCatch {
            target: 0,
            register: reg,
        })
    }
    fn pop(&mut self) {
        self.emit(I::PopCatch);
    }
    fn throw(&mut self, value: u16) {
        self.emit(I::Rethrow { value });
    }
    fn add(&mut self, reg: u16) {
        self.constant(27, C::Number(1.0));
        self.binary(reg, B::Add, reg, 27);
    }
}
impl JsRuntime {
    pub(super) fn iterator_constructor_code(&mut self) -> Result<JsValue, JsError> {
        let name = "[[IteratorConstructor]]";
        if let Some(f) = self.cached_helper(name) {
            return Ok(f);
        }
        let mut c = Code::new(&["target", "native"], 1);
        c.get(2, 0, "prototype");
        c.op(2, 21, &[2, 0]);
        c.ret(2);
        self.save_helper(
            name.into(),
            vec!["target".into(), "native".into()],
            c.code,
            34,
        )
    }
    pub(super) fn iterator_flattenable_code(&mut self) -> Result<JsValue, JsError> {
        let name = "[[IteratorFlattenable]]";
        if let Some(f) = self.cached_helper(name) {
            return Ok(f);
        }
        let mut c = Code::new(&["value", "allowString", "native"], 2);
        c.op(0, 0, &[0, 1]);
        c.emit(I::WellKnownSymbol {
            dst: 32,
            symbol: JsWellKnownSymbol::Iterator,
        });
        c.emit(I::GetProperty {
            dst: 3,
            object: 0,
            key: 32,
        });
        let present = c.absent(3);
        c.mov(4, 0);
        let join = c.jump();
        c.patch(present);
        c.call(4, 3, 0, &[]);
        c.patch(join);
        c.op(4, 0, &[4, 30]);
        c.get(5, 4, "next");
        c.op(6, 1, &[4, 5]);
        c.ret(6);
        self.save_helper(
            name.into(),
            vec!["value".into(), "allowString".into(), "native".into()],
            c.code,
            34,
        )
    }
    pub(super) fn iterator_public_code(&mut self, operation: &str) -> Result<JsValue, JsError> {
        let name = format!("[[IteratorOperation:{operation}]]");
        if let Some(f) = self.cached_helper(&name) {
            return Ok(f);
        }
        let params = ["receiver", "first", "second", "present", "native"];
        let mut c = Code::new(&params, 4);
        match operation {
            "from" => {
                c.constant(6, C::Boolean(true));
                c.op(5, 17, &[1, 6]);
                c.op(5, 15, &[5]);
                c.ret(5);
            }
            "wrapperNext" | "wrapperReturn" => {
                c.op(5, 16, &[0]);
                c.read(6, 5, 1);
                if operation == "wrapperNext" {
                    c.read(7, 5, 2);
                    c.call(8, 7, 6, &[]);
                    c.ret(8);
                } else {
                    c.get(7, 6, "return");
                    let present = c.absent(7);
                    c.op(8, 23, &[]);
                    c.ret(8);
                    c.patch(present);
                    c.call(8, 7, 6, &[]);
                    c.ret(8);
                }
            }
            "setConstructor" | "setTag" => {
                let tag = operation == "setTag";
                c.constant(5, C::Boolean(tag));
                c.op(6, 22, &[0, 5, 1]);
                let absent = c.unless(6);
                if tag {
                    c.emit(I::WellKnownSymbol {
                        dst: 32,
                        symbol: JsWellKnownSymbol::ToStringTag,
                    });
                } else {
                    c.constant(32, C::String(key("constructor").into()));
                }
                c.emit(I::SetProperty {
                    object: 0,
                    key: 32,
                    value: 1,
                });
                c.patch(absent);
                c.ret(30);
            }
            "helperReturn" => {
                helper_return(&mut c);
            }
            "nextMap" | "nextFilter" | "nextTake" | "nextDrop" | "nextFlatMap" => {
                helper_next(&mut c, operation);
            }
            "map" | "filter" | "take" | "drop" | "flatMap" | "reduce" | "forEach" | "some"
            | "every" | "find" | "toArray" => {
                public_method(&mut c, operation);
            }
            _ => return Err(invalid()),
        }
        self.save_helper(
            name,
            params.iter().map(|x| (*x).into()).collect(),
            c.code,
            34,
        )
    }
}
fn public_method(c: &mut Code, op: &str) {
    c.op(0, 0, &[0, 30]);
    c.op(5, 1, &[0, 30]);
    if op != "toArray" {
        let catch = c.catch(11);
        if matches!(op, "take" | "drop") {
            c.emit(I::Unary {
                dst: 1,
                op: JsUnaryOp::Plus,
                value: 1,
            });
            c.op(1, 3, &[1]);
        } else {
            c.op(1, 2, &[1]);
        }
        c.pop();
        let valid = c.jump();
        c.patch(catch);
        c.close(5, true);
        c.throw(11);
        c.patch(valid);
    }
    // Capture next only after required callback/limit validation and closing.
    c.get(6, 0, "next");
    c.op(5, 1, &[0, 6]);
    let kind = match op {
        "map" => Some(0),
        "filter" => Some(1),
        "take" => Some(2),
        "drop" => Some(3),
        "flatMap" => Some(4),
        _ => None,
    };
    if let Some(kind) = kind {
        c.constant(6, C::Number(kind as f64));
        if matches!(op, "take" | "drop") {
            c.op(7, 4, &[5, 6, 30, 1]);
        } else {
            c.op(7, 4, &[5, 6, 1, 30]);
        }
        c.ret(7);
        return;
    }
    c.constant(9, C::Number(0.0));
    if op == "toArray" {
        c.op(10, 19, &[]);
    }
    if op == "reduce" {
        c.mov(10, 2);
        let missing = c.unless(3);
        let ready = c.jump();
        c.patch(missing);
        c.step(5, 6, true);
        let empty = c.unless(6);
        c.value(10, 5);
        c.constant(9, C::Number(1.0));
        let has = c.jump();
        c.patch(empty);
        c.op(10, 20, &[]);
        c.patch(has);
        c.patch(ready);
    }
    let loop_at = c.at();
    c.step(5, 6, true);
    let done = c.unless(6);
    c.value(7, 5);
    if op == "toArray" {
        c.op(6, 18, &[10, 9, 7]);
    } else {
        let catch = c.catch(11);
        if op == "reduce" {
            c.call(8, 1, 30, &[10, 7, 9]);
        } else {
            c.call(8, 1, 30, &[7, 9]);
        }
        c.pop();
        let valid = c.jump();
        c.patch(catch);
        c.close(5, true);
        c.throw(11);
        c.patch(valid);
        if op == "reduce" {
            c.mov(10, 8);
        }
        if matches!(op, "some" | "every" | "find") {
            let proceed = if op == "every" {
                c.emit(I::Unary {
                    dst: 6,
                    op: JsUnaryOp::Not,
                    value: 8,
                });
                c.unless(6)
            } else {
                c.unless(8)
            };
            c.close(5, false);
            if op == "find" {
                c.ret(7);
            } else {
                c.constant(8, C::Boolean(op == "some"));
                c.ret(8);
            }
            c.patch(proceed);
        }
    }
    c.add(9);
    c.back(loop_at);
    c.patch(done);
    match op {
        "toArray" | "reduce" => c.ret(10),
        "some" | "every" => {
            c.constant(8, C::Boolean(op == "every"));
            c.ret(8);
        }
        _ => c.ret(30),
    }
}
fn helper_return(c: &mut Code) {
    c.op(6, 24, &[0]);
    let cleanup = c.catch(11);
    c.state(5, 0);
    c.state(12, 1);
    let inner = c.absent(12);
    let no_inner = c.jump();
    c.patch(inner);
    let inner_error = c.catch(14);
    c.close(12, false);
    c.pop();
    let inner_ok = c.jump();
    c.patch(inner_error);
    c.close(5, true);
    c.throw(14);
    c.patch(inner_ok);
    c.patch(no_inner);
    c.close(5, false);
    c.pop();
    c.op(7, 11, &[0]);
    c.ret(7);
    c.patch(cleanup);
    c.op(6, 12, &[0]);
    c.throw(11);
}
fn helper_next(c: &mut Code, op: &str) {
    c.op(6, 5, &[0]);
    let cleanup = c.catch(11);
    c.state(5, 0);
    let loop_at = c.at();
    if op == "nextFlatMap" {
        c.state(12, 1);
        let inner = c.absent(12);
        let no_inner = c.jump();
        c.patch(inner);
        let inner_error = c.catch(14);
        c.step(12, 6, true);
        c.pop();
        let inner_ok = c.jump();
        c.patch(inner_error);
        c.close(5, true);
        c.throw(14);
        c.patch(inner_ok);
        let exhausted = c.unless(6);
        c.value(7, 12);
        c.pop();
        c.op(8, 10, &[0, 7]);
        c.ret(8);
        c.patch(exhausted);
        c.op(6, 9, &[0, 30]);
        c.op(6, 7, &[0]);
        c.patch(no_inner);
    }
    if op == "nextDrop" {
        let drop_loop = c.at();
        c.state(6, 4);
        c.constant(27, C::Number(0.0));
        c.binary(8, B::Greater, 6, 27);
        let dropped = c.unless(8);
        c.op(6, 8, &[0]);
        c.step(5, 6, false);
        let exhausted = c.unless(6);
        c.back(drop_loop);
        c.patch(exhausted);
        c.pop();
        c.op(7, 11, &[0]);
        c.ret(7);
        c.patch(dropped);
    }
    if op == "nextTake" {
        c.state(6, 4);
        c.constant(27, C::Number(0.0));
        c.binary(8, B::StrictEqual, 6, 27);
        let remaining = c.unless(8);
        c.close(5, false);
        c.pop();
        c.op(7, 11, &[0]);
        c.ret(7);
        c.patch(remaining);
        c.op(6, 8, &[0]);
    }
    c.step(5, 6, true);
    let exhausted = c.unless(6);
    c.value(7, 5);
    if matches!(op, "nextMap" | "nextFilter" | "nextFlatMap") {
        c.state(13, 2);
        c.state(9, 3);
        let callback_error = c.catch(14);
        c.call(8, 13, 30, &[7, 9]);
        if op == "nextFlatMap" {
            c.op(12, 17, &[8, 30]);
            c.op(6, 9, &[0, 12]);
        }
        c.pop();
        let callback_ok = c.jump();
        c.patch(callback_error);
        c.close(5, true);
        c.throw(14);
        c.patch(callback_ok);
        if op == "nextFlatMap" {
            c.back(loop_at);
        } else {
            c.op(6, 7, &[0]);
            if op == "nextFilter" {
                let rejected = c.unless(8);
                let selected = c.jump();
                c.patch(rejected);
                c.back(loop_at);
                c.patch(selected);
            } else {
                c.mov(7, 8);
            }
        }
    }
    c.pop();
    c.op(8, 10, &[0, 7]);
    c.ret(8);
    c.patch(exhausted);
    c.pop();
    c.op(7, 11, &[0]);
    c.ret(7);
    c.patch(cleanup);
    c.op(6, 12, &[0]);
    c.throw(11);
}
