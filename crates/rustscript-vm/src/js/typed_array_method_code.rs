//! Trusted bytecode templates; every observable conversion/call is a VM edge.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

// Params:0 receiver,1 first,2 second,3 third,4 argc,5 intrinsic,6 length.
// Constants:7 undefined,8 zero,9 one. Results/locals10..59;60..63 temporary.
struct Code(Vec<I>);
impl Code {
    fn new() -> Self {
        let mut c = Self(Vec::new());
        for (dst, name) in [
            "receiver",
            "first",
            "second",
            "third",
            "argc",
            "intrinsic",
            "length",
        ]
        .iter()
        .enumerate()
        {
            c.emit(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        c.constant(7, C::Undefined);
        c.constant(8, C::Number(0.0));
        c.constant(9, C::Number(1.0));
        c
    }
    fn emit(&mut self, i: I) -> usize {
        let at = self.0.len();
        self.0.push(i);
        at
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: t } | I::JumpIfFalse { target: t, .. } => *t = target,
            _ => unreachable!("typed method jump"),
        }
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
            args: args.into(),
        });
    }
    fn native(&mut self, dst: u16, name: &str, args: &[u16]) {
        self.constant(60, C::String(key(name).into()));
        let mut inputs = vec![60];
        inputs.extend_from_slice(args);
        self.call(dst, 5, 7, &inputs);
    }
    fn get(&mut self, dst: u16, object: u16, key: u16) {
        self.emit(I::GetProperty { dst, object, key });
    }
    fn named(&mut self, dst: u16, object: u16, name: &str) {
        self.constant(61, C::String(key(name).into()));
        self.get(dst, object, 61);
    }
    fn set(&mut self, object: u16, key: u16, value: u16) {
        self.emit(I::SetProperty { object, key, value });
    }
    fn number(&mut self, dst: u16, value: u16) {
        self.emit(I::Unary {
            dst,
            op: JsUnaryOp::Plus,
            value,
        });
    }
    fn integer(&mut self, dst: u16, value: u16) {
        self.number(dst, value);
        self.native(dst, "integer", &[dst]);
    }
    fn relative(&mut self, dst: u16, value: u16) {
        self.number(dst, value);
        self.native(dst, "relative", &[dst, 6]);
    }
    fn end(&mut self, dst: u16, value: u16) {
        self.binary(62, B::StrictEqual, value, 7);
        let explicit = self.unless(62);
        self.mov(dst, 6);
        let done = self.jump();
        self.patch(explicit, self.at());
        self.relative(dst, value);
        self.patch(done, self.at());
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
    fn jump(&mut self) -> usize {
        self.emit(I::Jump { target: 0 })
    }
    fn unless(&mut self, condition: u16) -> usize {
        self.emit(I::JumpIfFalse {
            condition,
            target: 0,
        })
    }
    fn back(&mut self, target: usize) {
        self.emit(I::Jump { target });
    }
    fn inc(&mut self, index: u16) {
        self.binary(index, B::Add, index, 9);
    }
    fn dec(&mut self, index: u16) {
        self.binary(index, B::Subtract, index, 9);
    }
    fn less_loop(&mut self, index: u16, len: u16) -> (usize, usize) {
        let at = self.at();
        self.binary(62, B::Less, index, len);
        let end = self.unless(62);
        (at, end)
    }
    fn text(&mut self, state: u16, value: u16) {
        self.mov(56, 8);
        self.native(57, "textLength", &[value]);
        let (start, end) = self.less_loop(56, 57);
        self.native(56, "textChunk", &[state, value, 56]);
        self.back(start);
        self.patch(end, self.at());
    }
}

impl JsRuntime {
    pub(super) fn typed_method_helper(&mut self, method: &str) -> Result<JsValue, JsError> {
        let name = format!("[[typedMethod:{method}]]");
        if let Some(helper) = self.cached_helper(&name) {
            return Ok(helper);
        }
        let mut c = Code::new();
        match method {
            "every" | "some" | "forEach" | "map" | "filter" | "find" | "findIndex" | "findLast"
            | "findLastIndex" => self.typed_callback_code(&mut c, method),
            "reduce" | "reduceRight" => self.typed_reduce_code(&mut c, method == "reduceRight"),
            "includes" | "indexOf" | "lastIndexOf" => self.typed_search_code(&mut c, method),
            "join" | "toLocaleString" => self.typed_join_code(&mut c, method == "toLocaleString"),
            "at" => {
                c.integer(10, 1);
                c.native(10, "index", &[10, 6]);
                c.binary(62, B::GreaterEqual, 10, 8);
                let negative = c.unless(62);
                c.binary(62, B::Less, 10, 6);
                let outside = c.unless(62);
                c.get(11, 0, 10);
                c.ret(11);
                c.patch(negative, c.at());
                c.patch(outside, c.at());
                c.ret(7);
            }
            "fill" => {
                c.native(10, "convert", &[0, 1]);
                c.relative(11, 2);
                c.end(12, 3);
                c.native(13, "validate", &[0]);
                c.native(12, "min", &[12, 13]);
                let (start, done) = c.less_loop(11, 12);
                c.set(0, 11, 10);
                c.inc(11);
                c.back(start);
                c.patch(done, c.at());
                c.ret(0);
            }
            "copyWithin" => {
                c.relative(10, 1);
                c.relative(11, 2);
                c.end(12, 3);
                c.binary(12, B::Subtract, 12, 11);
                c.binary(13, B::Subtract, 6, 10);
                c.native(12, "min", &[12, 13]);
                c.binary(62, B::Greater, 12, 8);
                let empty = c.unless(62);
                c.native(13, "validate", &[0]);
                c.native(13, "byteCount", &[0, 12]);
                c.mov(14, 8);
                let (start, done) = c.less_loop(14, 13);
                c.native(14, "copyWithin", &[0, 10, 11, 12, 14]);
                c.back(start);
                c.patch(done, c.at());
                c.patch(empty, c.at());
                c.ret(0);
            }
            "reverse" => {
                c.mov(10, 8);
                c.binary(11, B::Subtract, 6, 9);
                let (start, done) = c.less_loop(10, 11);
                c.get(12, 0, 10);
                c.get(13, 0, 11);
                c.set(0, 10, 13);
                c.set(0, 11, 12);
                c.inc(10);
                c.dec(11);
                c.back(start);
                c.patch(done, c.at());
                c.ret(0);
            }
            "toReversed" | "with" => self.typed_copy_change_code(&mut c, method),
            "slice" => self.typed_slice_code(&mut c),
            "subarray" => self.typed_subarray_code(&mut c),
            "set" => self.typed_set_code(&mut c),
            "sort" | "toSorted" => self.typed_sort_code(&mut c, method == "toSorted"),
            _ => return Err(invalid()),
        }
        self.save_helper(
            name,
            [
                "receiver",
                "first",
                "second",
                "third",
                "argc",
                "intrinsic",
                "length",
            ]
            .iter()
            .map(|s| (*s).into())
            .collect(),
            c.0,
            64,
        )
    }
    fn typed_callback_code(&self, c: &mut Code, method: &str) {
        c.native(63, "callable", &[1]);
        if method == "map" {
            c.native(10, "species", &[0, 6]);
        }
        if method == "filter" {
            c.native(11, "scratch", &[]);
        }
        let right = matches!(method, "findLast" | "findLastIndex");
        if right {
            c.binary(12, B::Subtract, 6, 9);
        } else {
            c.mov(12, 8);
        }
        let start = c.at();
        c.binary(
            62,
            if right { B::GreaterEqual } else { B::Less },
            12,
            if right { 8 } else { 6 },
        );
        let done = c.unless(62);
        c.get(13, 0, 12);
        c.call(14, 1, 2, &[13, 12, 0]);
        match method {
            "map" => c.set(10, 12, 14),
            "filter" => {
                let skip = c.unless(14);
                c.native(63, "append", &[11, 13]);
                c.patch(skip, c.at());
            }
            "every" => {
                let stop = c.unless(14);
                let next = c.jump();
                c.patch(stop, c.at());
                c.constant(14, C::Boolean(false));
                c.ret(14);
                c.patch(next, c.at());
            }
            "some" => {
                let next = c.unless(14);
                c.constant(14, C::Boolean(true));
                c.ret(14);
                c.patch(next, c.at());
            }
            "find" | "findLast" | "findIndex" | "findLastIndex" => {
                let next = c.unless(14);
                c.ret(if method.ends_with("Index") { 12 } else { 13 });
                c.patch(next, c.at());
            }
            _ => {}
        }
        if right {
            c.dec(12);
        } else {
            c.inc(12);
        }
        c.back(start);
        c.patch(done, c.at());
        match method {
            "map" => c.ret(10),
            "filter" => {
                c.native(15, "count", &[11]);
                c.native(10, "species", &[0, 15]);
                c.mov(12, 8);
                let (start, done) = c.less_loop(12, 15);
                c.native(13, "read", &[11, 8, 12]);
                c.set(10, 12, 13);
                c.inc(12);
                c.back(start);
                c.patch(done, c.at());
                c.ret(10);
            }
            "every" | "some" => {
                c.constant(14, C::Boolean(method == "every"));
                c.ret(14);
            }
            "findIndex" | "findLastIndex" => {
                c.constant(14, C::Number(-1.0));
                c.ret(14);
            }
            _ => c.ret(7),
        }
    }
    fn typed_reduce_code(&self, c: &mut Code, right: bool) {
        c.native(63, "callable", &[1]);
        if right {
            c.binary(10, B::Subtract, 6, 9);
        } else {
            c.mov(10, 8);
        }
        c.binary(62, B::Greater, 4, 9);
        let no_initial = c.unless(62);
        c.mov(11, 2);
        let initialized = c.jump();
        c.patch(no_initial, c.at());
        c.binary(62, B::Greater, 6, 8);
        let empty = c.unless(62);
        c.get(11, 0, 10);
        if right {
            c.dec(10);
        } else {
            c.inc(10);
        }
        let initial_done = c.jump();
        c.patch(empty, c.at());
        c.native(63, "emptyReduce", &[]);
        c.patch(initialized, c.at());
        c.patch(initial_done, c.at());
        let start = c.at();
        c.binary(
            62,
            if right { B::GreaterEqual } else { B::Less },
            10,
            if right { 8 } else { 6 },
        );
        let done = c.unless(62);
        c.get(12, 0, 10);
        c.call(11, 1, 7, &[11, 12, 10, 0]);
        if right {
            c.dec(10);
        } else {
            c.inc(10);
        }
        c.back(start);
        c.patch(done, c.at());
        c.ret(11);
    }
    fn typed_search_code(&self, c: &mut Code, method: &str) {
        let right = method == "lastIndexOf";
        c.binary(62, B::Greater, 6, 8);
        let empty = c.unless(62);
        if right {
            c.constant(62, C::Number(2.0));
            c.binary(62, B::Less, 4, 62);
            let explicit = c.unless(62);
            c.binary(10, B::Subtract, 6, 9);
            let done = c.jump();
            c.patch(explicit, c.at());
            c.integer(10, 2);
            c.patch(done, c.at());
        } else {
            c.integer(10, 2);
        }
        c.binary(62, B::Less, 10, 8);
        let nonnegative = c.unless(62);
        c.binary(10, B::Add, 6, 10);
        if !right {
            c.native(10, "positive", &[10]);
        }
        let normalized = c.jump();
        c.patch(nonnegative, c.at());
        if right {
            c.binary(11, B::Subtract, 6, 9);
            c.native(10, "min", &[10, 11]);
        }
        c.patch(normalized, c.at());
        let start = c.at();
        c.binary(
            62,
            if right { B::GreaterEqual } else { B::Less },
            10,
            if right { 8 } else { 6 },
        );
        let done = c.unless(62);
        let hole = if method != "includes" {
            c.binary(62, B::In, 10, 0);
            Some(c.unless(62))
        } else {
            None
        };
        c.get(11, 0, 10);
        if method == "includes" {
            c.native(62, "equalZero", &[1, 11]);
        } else {
            c.binary(62, B::StrictEqual, 1, 11);
        }
        let different = c.unless(62);
        if method == "includes" {
            c.constant(11, C::Boolean(true));
            c.ret(11);
        } else {
            c.ret(10);
        }
        c.patch(different, c.at());
        if let Some(hole) = hole {
            c.patch(hole, c.at());
        }
        if right {
            c.dec(10);
        } else {
            c.inc(10);
        }
        c.back(start);
        c.patch(done, c.at());
        c.patch(empty, c.at());
        c.constant(
            11,
            if method == "includes" {
                C::Boolean(false)
            } else {
                C::Number(-1.0)
            },
        );
        c.ret(11);
    }
    fn typed_join_code(&self, c: &mut Code, locale: bool) {
        if locale {
            c.constant(10, C::String(key(",").into()));
        } else {
            c.binary(62, B::StrictEqual, 1, 7);
            let explicit = c.unless(62);
            c.constant(10, C::String(key(",").into()));
            let done = c.jump();
            c.patch(explicit, c.at());
            c.emit(I::ToString { dst: 10, value: 1 });
            c.patch(done, c.at());
        }
        c.native(11, "scratch", &[]);
        c.mov(12, 8);
        let (start, done) = c.less_loop(12, 6);
        c.binary(62, B::Greater, 12, 8);
        let first = c.unless(62);
        c.text(11, 10);
        c.patch(first, c.at());
        c.get(13, 0, 12);
        c.binary(62, B::StrictEqual, 13, 7);
        let present = c.unless(62);
        let empty = c.jump();
        c.patch(present, c.at());
        if locale {
            c.named(14, 13, "toLocaleString");
            c.call(13, 14, 13, &[]);
        }
        c.emit(I::ToString { dst: 13, value: 13 });
        c.text(11, 13);
        c.patch(empty, c.at());
        c.inc(12);
        c.back(start);
        c.patch(done, c.at());
        c.native(10, "textFinish", &[11]);
        c.ret(10);
    }
    fn typed_copy_change_code(&self, c: &mut Code, method: &str) {
        if method == "with" {
            c.integer(11, 1);
            c.native(11, "index", &[11, 6]);
            c.native(12, "convert", &[0, 2]);
            c.native(63, "checkIndex", &[0, 11]);
        }
        c.native(10, "sameType", &[0, 6]);
        c.mov(13, 8);
        let (start, done) = c.less_loop(13, 6);
        if method == "with" {
            c.binary(62, B::StrictEqual, 13, 11);
            let unchanged = c.unless(62);
            c.mov(14, 12);
            let value = c.jump();
            c.patch(unchanged, c.at());
            c.get(14, 0, 13);
            c.patch(value, c.at());
        } else {
            c.binary(14, B::Subtract, 6, 13);
            c.dec(14);
            c.get(14, 0, 14);
        }
        c.set(10, 13, 14);
        c.inc(13);
        c.back(start);
        c.patch(done, c.at());
        c.ret(10);
    }
    fn typed_slice_code(&self, c: &mut Code) {
        c.relative(11, 1);
        c.end(12, 2);
        c.binary(13, B::Subtract, 12, 11);
        c.native(13, "positive", &[13]);
        c.native(10, "species", &[0, 13]);
        c.binary(62, B::Greater, 13, 8);
        let empty = c.unless(62);
        c.native(14, "validate", &[0]);
        c.native(12, "min", &[12, 14]);
        c.binary(13, B::Subtract, 12, 11);
        c.native(13, "positive", &[13]);
        c.native(62, "sameElement", &[0, 10]);
        let converted = c.unless(62);
        c.native(14, "byteCount", &[0, 13]);
        c.mov(15, 8);
        let (start, done) = c.less_loop(15, 14);
        c.native(15, "rawForward", &[0, 10, 11, 13, 15]);
        c.back(start);
        c.patch(done, c.at());
        let copied = c.jump();
        c.patch(converted, c.at());
        c.mov(15, 8);
        let (start, done) = c.less_loop(15, 13);
        c.binary(16, B::Add, 11, 15);
        c.get(16, 0, 16);
        c.set(10, 15, 16);
        c.inc(15);
        c.back(start);
        c.patch(done, c.at());
        c.patch(copied, c.at());
        c.patch(empty, c.at());
        c.ret(10);
    }
    fn typed_subarray_code(&self, c: &mut Code) {
        c.relative(11, 1);
        c.native(62, "auto", &[0]);
        let fixed = c.unless(62);
        c.binary(62, B::StrictEqual, 2, 7);
        let end_supplied = c.unless(62);
        c.native(10, "subarray", &[0, 11, 7]);
        c.ret(10);
        c.patch(fixed, c.at());
        c.patch(end_supplied, c.at());
        c.end(12, 2);
        c.binary(12, B::Subtract, 12, 11);
        c.native(12, "positive", &[12]);
        c.native(10, "subarray", &[0, 11, 12]);
        c.ret(10);
    }
    fn typed_set_code(&self, c: &mut Code) {
        c.integer(10, 2);
        c.native(63, "negativeOffset", &[10]);
        c.native(6, "validate", &[0]);
        c.native(62, "typed", &[1]);
        let array_like = c.unless(62);
        c.native(12, "validate", &[1]);
        c.native(63, "growth", &[10, 12, 6]);
        // Range rejection precedes the content-type mismatch, which precedes
        // any overlap snapshot or element write (including an empty source).
        c.native(63, "sameContent", &[0, 1]);
        c.mov(11, 7);
        c.native(62, "sameBuffer", &[0, 1]);
        let no_snapshot = c.unless(62);
        c.native(11, "scratch", &[]);
        c.mov(13, 8);
        c.native(14, "byteCount", &[1, 12]);
        let (start, done) = c.less_loop(13, 14);
        c.native(13, "snapshot", &[11, 1, 13]);
        c.back(start);
        c.patch(done, c.at());
        c.patch(no_snapshot, c.at());
        c.mov(13, 8);
        let (start, done) = c.less_loop(13, 12);
        c.native(13, "setChunk", &[0, 1, 11, 10, 12, 13]);
        c.back(start);
        c.patch(done, c.at());
        c.ret(7);
        c.patch(array_like, c.at());
        c.native(11, "object", &[1]);
        c.named(12, 11, "length");
        c.number(12, 12);
        c.native(12, "length", &[12]);
        c.native(63, "growth", &[10, 12, 6]);
        c.mov(13, 8);
        let (start, done) = c.less_loop(13, 12);
        c.get(14, 11, 13);
        c.binary(15, B::Add, 10, 13);
        c.set(0, 15, 14);
        c.inc(13);
        c.back(start);
        c.patch(done, c.at());
        c.ret(7);
    }
    fn typed_sort_code(&self, c: &mut Code, copy: bool) {
        if copy {
            c.native(10, "sameType", &[0, 6]);
        } else {
            c.mov(10, 0);
        }
        c.native(11, "scratch", &[]);
        c.mov(12, 8);
        let (start, done) = c.less_loop(12, 6);
        c.get(13, 0, 12);
        c.native(63, "append", &[11, 13]);
        c.inc(12);
        c.back(start);
        c.patch(done, c.at());
        // Stable bottom-up merge sort. Only the right-greater decision invokes
        // the comparator; equality and NaN retain original left-to-right order.
        c.mov(14, 9);
        c.constant(15, C::Number(2.0));
        let (pass, sorted) = c.less_loop(14, 6);
        c.mov(16, 8);
        let (batch, pass_done) = c.less_loop(16, 6);
        c.binary(17, B::Add, 16, 14);
        c.native(17, "min", &[17, 6]);
        c.binary(18, B::Add, 17, 14);
        c.native(18, "min", &[18, 6]);
        c.mov(19, 16);
        c.mov(20, 17);
        c.mov(21, 16);
        let (merge, merged) = c.less_loop(21, 18);
        c.binary(62, B::Less, 19, 17);
        let no_left = c.unless(62);
        c.binary(62, B::Less, 20, 18);
        let no_right = c.unless(62);
        c.native(22, "read", &[11, 8, 19]);
        c.native(23, "read", &[11, 8, 20]);
        c.binary(62, B::StrictEqual, 1, 7);
        let custom = c.unless(62);
        c.native(24, "sortGreater", &[22, 23]);
        let compared = c.jump();
        c.patch(custom, c.at());
        c.call(24, 1, 7, &[22, 23]);
        c.number(24, 24);
        c.binary(24, B::Greater, 24, 8);
        c.patch(compared, c.at());
        let take_left = c.unless(24);
        c.patch(no_left, c.at());
        c.native(25, "read", &[11, 8, 20]);
        c.inc(20);
        let chosen = c.jump();
        c.patch(no_right, c.at());
        c.patch(take_left, c.at());
        c.native(25, "read", &[11, 8, 19]);
        c.inc(19);
        c.patch(chosen, c.at());
        c.native(63, "store", &[11, 9, 21, 25]);
        c.inc(21);
        c.back(merge);
        c.patch(merged, c.at());
        c.mov(16, 18);
        c.back(batch);
        c.patch(pass_done, c.at());
        c.native(63, "swap", &[11]);
        c.binary(14, B::Multiply, 14, 15);
        c.back(pass);
        c.patch(sorted, c.at());
        c.mov(12, 8);
        let (start, done) = c.less_loop(12, 6);
        c.native(13, "read", &[11, 8, 12]);
        c.set(10, 12, 13);
        c.inc(12);
        c.back(start);
        c.patch(done, c.at());
        c.ret(10);
    }
}
