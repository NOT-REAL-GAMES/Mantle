//! Trusted binary-data continuations; guest conversions/Get/Construct use VM
//! frames, while byte initialization/copies advance in 4096-byte chunks.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

struct Code(Vec<I>);
impl Code {
    fn emit(&mut self, op: I) -> usize {
        let i = self.0.len();
        self.0.push(op);
        i
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: t } | I::JumpIfFalse { target: t, .. } => *t = target,
            _ => unreachable!(),
        }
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
    fn here(&self) -> usize {
        self.0.len()
    }
    fn equals(&mut self, dst: u16, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op: B::StrictEqual,
            left,
            right,
        });
    }
    fn native(&mut self, dst: u16, name: &str, args: &[u16]) {
        self.constant(28, C::String(key(name).into()));
        let mut values = vec![28];
        values.extend_from_slice(args);
        self.emit(I::Call {
            dst,
            callee: 6,
            this: 29,
            args: values,
        });
    }
    fn convert(&mut self, dst: u16, source: u16, name: &str) {
        self.emit(I::Call {
            dst,
            callee: 5,
            this: 29,
            args: vec![source, 30],
        });
        self.native(dst, name, &[dst]);
    }
    fn get(&mut self, dst: u16, object: u16, name: &str) {
        self.constant(31, C::String(key(name).into()));
        self.emit(I::GetProperty {
            dst,
            object,
            key: 31,
        });
    }
    fn fill(&mut self, buffer: u16) {
        let head = self.here();
        self.native(19, "fill", &[buffer]);
        let done = self.unless(19);
        let end = self.jump();
        self.patch(done, head);
        self.patch(end, self.here());
    }
    fn copy(&mut self, source: u16, target: u16, start: u16, count: u16) {
        self.constant(21, C::Number(0.0));
        let head = self.here();
        self.emit(I::Binary {
            dst: 19,
            op: B::Less,
            left: 21,
            right: count,
        });
        let done = self.unless(19);
        self.native(21, "copy", &[source, target, start, count, 21]);
        self.emit(I::Jump { target: head });
        self.patch(done, self.here());
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
    fn fail(&mut self, message: &str) {
        self.emit(I::ThrowTypeError {
            message: message.into(),
        });
    }
}
impl JsRuntime {
    pub(super) fn binary_helper_call(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        new_target: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.binary_helper(name)?;
        let primitive = self.primitive_function()?;
        if self.binary_intrinsic == 0 {
            let JsValue::Object(id) = self.builtin("[[binaryData]]")? else {
                return Err(invalid().into());
            };
            self.binary_intrinsic = id;
        }
        let mut values = vec![this];
        values.extend((0..3).map(|i| args.get(i).cloned().unwrap_or(JsValue::Undefined)));
        values.extend([
            new_target,
            primitive,
            JsValue::Object(self.binary_intrinsic),
            JsValue::Object(self.buffer_constructor),
        ]);
        self.invoke(helper, JsValue::Undefined, values, destination, false, host)
    }
    pub(super) fn binary_helper(&mut self, name: &str) -> Result<JsValue, JsError> {
        let helper_name = format!("[[binary:{name}]]");
        if let Some(helper) = self.cached_helper(&helper_name) {
            return Ok(helper);
        }
        let params = [
            "receiver",
            "first",
            "second",
            "third",
            "newTarget",
            "primitive",
            "intrinsic",
            "defaultBuffer",
        ];
        let mut c = Code(Vec::new());
        for (index, name) in params.iter().enumerate() {
            c.emit(I::GetName {
                dst: if index == 7 { 27 } else { index as u16 },
                name: (*name).into(),
            });
        }
        c.constant(29, C::Undefined);
        c.constant(30, C::String(key("number").into()));
        match name {
            "ArrayBuffer" => {
                c.convert(7, 1, "index");
                c.constant(8, C::Undefined);
                c.native(19, "isObject", &[2]);
                let no_options = c.unless(19);
                c.get(8, 2, "maxByteLength");
                c.equals(19, 8, 29);
                let convert = c.unless(19);
                let skip = c.jump();
                c.patch(convert, c.here());
                c.convert(8, 8, "index");
                c.patch(skip, c.here());
                c.patch(no_options, c.here());
                c.native(20, "checkMax", &[7, 8]);
                c.get(9, 4, "prototype");
                c.native(13, "newBuffer", &[7, 8, 9, 4]);
                c.fill(13);
                c.native(13, "publish", &[13]);
                c.ret(13);
            }
            "DataView" => {
                c.native(20, "brandBuffer", &[1]);
                c.convert(10, 2, "index");
                c.native(12, "viewStart", &[1, 10]);
                c.constant(11, C::Undefined);
                c.equals(19, 3, 29);
                let convert = c.unless(19);
                let skip = c.jump();
                c.patch(convert, c.here());
                c.convert(11, 3, "index");
                c.patch(skip, c.here());
                c.native(11, "viewLength", &[1, 10, 11, 12]);
                c.get(9, 4, "prototype");
                c.native(13, "newView", &[1, 10, 11, 9, 4]);
                c.ret(13);
            }
            "ArrayBuffer.prototype.resize" => {
                c.native(20, "arrayBuffer", &[0]);
                c.native(20, "resizeBrand", &[0]);
                c.convert(7, 1, "index");
                c.native(13, "resizeStart", &[0, 7]);
                c.equals(19, 13, 29);
                let resize = c.unless(19);
                c.ret(29);
                c.patch(resize, c.here());
                c.fill(13);
                c.native(14, "copyLength", &[0, 13]);
                c.constant(15, C::Number(0.0));
                c.copy(0, 13, 15, 14);
                c.native(25, "resizeCommit", &[0, 13]);
                c.ret(25);
            }
            "ArrayBuffer.prototype.transfer" | "ArrayBuffer.prototype.transferToFixedLength" => {
                c.native(7, "arrayBuffer", &[0]);
                c.native(7, "brandBuffer", &[0]);
                c.equals(19, 1, 29);
                let convert = c.unless(19);
                let skip = c.jump();
                c.patch(convert, c.here());
                c.convert(7, 1, "index");
                c.patch(skip, c.here());
                c.constant(8, C::Boolean(name.ends_with(".transfer")));
                c.native(13, "transferStart", &[0, 7, 8]);
                c.fill(13);
                c.native(14, "copyLength", &[0, 13]);
                c.constant(15, C::Number(0.0));
                c.copy(0, 13, 15, 14);
                c.native(25, "transferCommit", &[0, 13]);
                c.ret(25);
            }
            "ArrayBuffer.prototype.slice" => {
                c.native(7, "arrayBuffer", &[0]);
                c.native(7, "attached", &[0]);
                c.convert(15, 1, "integer");
                c.native(15, "clamp", &[7, 15]);
                c.emit(I::Move { dst: 16, src: 7 });
                c.equals(19, 2, 29);
                let convert = c.unless(19);
                let skip = c.jump();
                c.patch(convert, c.here());
                c.convert(16, 2, "integer");
                c.native(16, "clamp", &[7, 16]);
                c.patch(skip, c.here());
                c.native(14, "count", &[15, 16]);
                c.get(17, 0, "constructor");
                c.equals(19, 17, 29);
                let has_constructor = c.unless(19);
                let use_default = c.jump();
                c.patch(has_constructor, c.here());
                c.native(19, "isObject", &[17]);
                let bad_object = c.unless(19);
                c.emit(I::WellKnownSymbol {
                    dst: 31,
                    symbol: JsWellKnownSymbol::Species,
                });
                c.emit(I::GetProperty {
                    dst: 17,
                    object: 17,
                    key: 31,
                });
                c.constant(20, C::Null);
                c.equals(19, 17, 20);
                let not_null = c.unless(19);
                let null_default = c.jump();
                c.patch(not_null, c.here());
                c.equals(19, 17, 29);
                let custom = c.unless(19);
                c.patch(use_default, c.here());
                c.patch(null_default, c.here());
                c.emit(I::Move { dst: 17, src: 27 });
                let construct = c.jump();
                c.patch(custom, c.here());
                c.native(19, "isConstructor", &[17]);
                let bad_constructor = c.unless(19);
                c.patch(construct, c.here());
                c.emit(I::Construct {
                    dst: 13,
                    callee: 17,
                    args: vec![14],
                });
                c.native(14, "sliceLength", &[0, 13, 15, 14]);
                c.copy(0, 13, 15, 14);
                c.ret(13);
                c.patch(bad_object, c.here());
                c.patch(bad_constructor, c.here());
                c.fail("ArrayBuffer species is not a constructor");
            }
            _ => {
                let method = name
                    .strip_prefix("DataView.prototype.")
                    .ok_or_else(invalid)?;
                let (write, kind) = if let Some(kind) = method.strip_prefix("get") {
                    (false, kind)
                } else if let Some(kind) = method.strip_prefix("set") {
                    (true, kind)
                } else {
                    return Err(invalid());
                };
                let kind = TYPES
                    .iter()
                    .position(|name| *name == kind)
                    .ok_or_else(invalid)?;
                c.native(20, "brandView", &[0]);
                c.convert(10, 1, "index");
                if write {
                    if ViewElement::ALL[kind].is_bigint() {
                        c.emit(I::Unary {
                            dst: 24,
                            op: JsUnaryOp::ToBigInt,
                            value: 2,
                        });
                    } else {
                        c.convert(24, 2, "number");
                    }
                }
                c.constant(22, C::Number(kind as f64));
                if write {
                    c.native(25, "set", &[0, 10, 22, 3, 24]);
                } else {
                    c.native(25, "get", &[0, 10, 22, 2]);
                }
                c.ret(25);
            }
        }
        self.save_helper(
            helper_name,
            params.into_iter().map(str::to_owned).collect(),
            c.0,
            32,
        )
    }
}
