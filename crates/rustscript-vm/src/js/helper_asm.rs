//! A small register-allocating assembler for the bytecode helpers that run
//! observable specification algorithms (Proxy internal methods, the RegExp
//! symbol protocols) as ordinary, yieldable VM frames.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

/// Register-allocating assembler for hand-written bytecode helpers. Parameters
/// occupy the first registers; the last parameter is always the private
/// intrinsic that `op` calls.
pub(super) struct Asm {
    pub(super) code: Vec<I>,
    pub(super) next: u16,
    pub(super) undefined: u16,
    pub(super) intrinsic: u16,
    pub(super) operation: u16,
}
impl Asm {
    pub(super) fn new(params: &[&str]) -> Self {
        let mut code = Vec::new();
        for (dst, name) in params.iter().enumerate() {
            code.push(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        let count = params.len() as u16;
        code.push(I::Constant {
            dst: count,
            value: C::Undefined,
        });
        Self {
            code,
            next: count + 2,
            undefined: count,
            intrinsic: count - 1,
            operation: count + 1,
        }
    }
    pub(super) fn reg(&mut self) -> u16 {
        self.next += 1;
        self.next - 1
    }
    pub(super) fn constant(&mut self, value: C) -> u16 {
        let dst = self.reg();
        self.code.push(I::Constant { dst, value });
        dst
    }
    pub(super) fn string(&mut self, text: &str) -> u16 {
        self.constant(C::String(key(text).into()))
    }
    pub(super) fn boolean(&mut self, value: bool) -> u16 {
        self.constant(C::Boolean(value))
    }
    pub(super) fn number(&mut self, value: f64) -> u16 {
        self.constant(C::Number(value))
    }
    /// Calls one private operation; its name travels as the first argument.
    pub(super) fn op(&mut self, name: &str, args: &[u16]) -> u16 {
        let dst = self.reg();
        self.op_into(dst, name, args);
        dst
    }
    pub(super) fn op_into(&mut self, dst: u16, name: &str, args: &[u16]) {
        self.code.push(I::Constant {
            dst: self.operation,
            value: C::String(key(name).into()),
        });
        let mut inputs = vec![self.operation];
        inputs.extend_from_slice(args);
        self.code.push(I::Call {
            dst,
            callee: self.intrinsic,
            this: self.undefined,
            args: inputs,
        });
    }
    pub(super) fn get(&mut self, object: u16, key: u16) -> u16 {
        let dst = self.reg();
        self.code.push(I::GetProperty { dst, object, key });
        dst
    }
    pub(super) fn get_named(&mut self, object: u16, name: &str) -> u16 {
        let key = self.string(name);
        self.get(object, key)
    }
    pub(super) fn call(&mut self, callee: u16, this: u16, args: &[u16]) -> u16 {
        let dst = self.reg();
        self.code.push(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
        });
        dst
    }
    pub(super) fn not(&mut self, value: u16) -> u16 {
        let dst = self.reg();
        self.code.push(I::Unary {
            dst,
            op: JsUnaryOp::Not,
            value,
        });
        dst
    }
    pub(super) fn binary(&mut self, op: B, left: u16, right: u16) -> u16 {
        let dst = self.reg();
        self.code.push(I::Binary {
            dst,
            op,
            left,
            right,
        });
        dst
    }
    pub(super) fn mov(&mut self, dst: u16, src: u16) {
        self.code.push(I::Move { dst, src });
    }
    pub(super) fn at(&self) -> usize {
        self.code.len()
    }
    /// Emits a branch taken when `condition` is falsy; patch it with `land`.
    pub(super) fn unless(&mut self, condition: u16) -> usize {
        self.code.push(I::JumpIfFalse {
            condition,
            target: 0,
        });
        self.code.len() - 1
    }
    pub(super) fn jump(&mut self) -> usize {
        self.code.push(I::Jump { target: 0 });
        self.code.len() - 1
    }
    pub(super) fn jump_to(&mut self, target: usize) {
        self.code.push(I::Jump { target });
    }
    pub(super) fn land(&mut self, at: usize) {
        let here = self.code.len();
        match &mut self.code[at] {
            I::Jump { target } | I::JumpIfFalse { target, .. } => *target = here,
            _ => unreachable!("helper branch"),
        }
    }
    pub(super) fn ret(&mut self, value: u16) {
        self.code.push(I::Return { value });
    }
    pub(super) fn ret_bool(&mut self, value: bool) {
        let value = self.boolean(value);
        self.ret(value);
    }
    pub(super) fn throw(&mut self, message: &str) {
        self.code.push(I::ThrowTypeError {
            message: message.into(),
        });
    }
    /// Loads handler and target, then GetMethod(handler, name). The returned
    /// branch is taken when the trap is undefined or null.
    pub(super) fn trap(&mut self, proxy: u16, name: &str) -> (u16, u16, u16, usize) {
        let handler = self.op("handler", &[proxy]);
        let target = self.op("target", &[proxy]);
        let trap = self.get_named(handler, name);
        let present = self.op("trap", &[trap]);
        let absent = self.unless(present);
        (handler, target, trap, absent)
    }
    /// `for (index = 0; index < length(list); index++)` over a private list.
    /// Returns (index, item, loop start, exit branch).
    pub(super) fn each(&mut self, list: u16) -> (u16, u16, usize, usize) {
        let length = self.op("length", &[list]);
        let index = self.number(0.0);
        let start = self.at();
        let more = self.binary(B::Less, index, length);
        let exit = self.unless(more);
        let item = self.op("item", &[list, index]);
        (index, item, start, exit)
    }
    pub(super) fn next(&mut self, index: u16, start: usize, exit: usize) {
        let one = self.number(1.0);
        self.code.push(I::Binary {
            dst: index,
            op: B::Add,
            left: index,
            right: one,
        });
        self.jump_to(start);
        self.land(exit);
    }
}
