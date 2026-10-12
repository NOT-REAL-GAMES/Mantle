//! Resumable construction and indexed numeric conversion. Private Lists remain
//! frame-rooted and are dropped on ordinary abrupt completion; fatal/cancel
//! unwinds frames without executing guest iterator cleanup.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
struct Code(Vec<I>);
impl Code {
    fn emit(&mut self, i: I) -> usize {
        let n = self.0.len();
        self.0.push(i);
        n
    }
    fn here(&self) -> usize {
        self.0.len()
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn patch(&mut self, at: usize, to: usize) {
        match &mut self.0[at] {
            I::Jump { target } | I::JumpIfFalse { target, .. } | I::PushFinally { target } => {
                *target = to
            }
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
    fn native(&mut self, dst: u16, name: &str, args: &[u16]) {
        self.constant(30, C::String(key(name).into()));
        let mut values = vec![30];
        values.extend_from_slice(args);
        self.emit(I::Call {
            dst,
            callee: 6,
            this: 7,
            args: values,
        });
    }
    fn get(&mut self, dst: u16, object: u16, name: &str) {
        self.constant(31, C::String(key(name).into()));
        self.emit(I::GetProperty {
            dst,
            object,
            key: 31,
        });
    }
    fn convert(&mut self, dst: u16, value: u16, op: &str) {
        self.emit(I::Call {
            dst,
            callee: 5,
            this: 7,
            args: vec![value, 8],
        });
        self.native(dst, op, &[dst]);
    }
    fn eq(&mut self, dst: u16, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op: B::StrictEqual,
            left,
            right,
        });
    }
    fn binary(&mut self, dst: u16, op: B, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op,
            left,
            right,
        });
    }
    fn allocate(&mut self) {
        self.native(12, "allocate", &[9, 11]);
        let head = self.here();
        self.native(20, "fill", &[12]);
        let repeat = self.unless(20);
        let done = self.jump();
        self.patch(repeat, head);
        self.patch(done, self.here());
    }
    fn finish(&mut self) {
        self.native(9, "publish", &[9]);
        self.emit(I::Return { value: 9 });
    }
    fn create(&mut self) {
        self.get(10, 4, "prototype");
        self.native(9, "create", &[0, 10]);
    }
}
impl JsRuntime {
    pub(super) fn typed_helper_call(
        &mut self,
        operation: &str,
        this: JsValue,
        args: Vec<JsValue>,
        target: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.typed_helper(operation)?;
        if self.typed_intrinsics[TYPED_HELPER_SLOT] == 0 {
            let JsValue::Object(id) = self.builtin("[[typedArray]]")? else {
                return Err(invalid().into());
            };
            self.typed_intrinsics[TYPED_HELPER_SLOT] = id;
        }
        let primitive = self.primitive_function()?;
        let mut values = vec![this];
        values.extend((0..3).map(|i| args.get(i).cloned().unwrap_or(JsValue::Undefined)));
        values.extend([
            target,
            primitive,
            JsValue::Object(self.typed_intrinsics[TYPED_HELPER_SLOT]),
        ]);
        self.invoke(helper, JsValue::Undefined, values, destination, false, host)
    }
    fn typed_helper(&mut self, operation: &str) -> Result<JsValue, JsError> {
        let name = format!("[[typed:{operation}]]");
        if let Some(helper) = self.cached_helper(&name) {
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
        ];
        let mut c = Code(Vec::new());
        for (i, name) in params.iter().enumerate() {
            c.emit(I::GetName {
                dst: i as u16,
                name: (*name).into(),
            });
        }
        c.constant(7, C::Undefined);
        c.constant(8, C::String(key("number").into()));
        c.constant(26, C::Number(1.0));
        if operation == "set" || operation == "convert" {
            let input = if operation == "set" { 2 } else { 1 };
            c.native(20, "bigint", &[0]);
            let number = c.unless(20);
            c.emit(I::Unary {
                dst: 11,
                op: JsUnaryOp::ToBigInt,
                value: input,
            });
            let converted = c.jump();
            c.patch(number, c.here());
            c.convert(11, input, "number");
            c.patch(converted, c.here());
            if operation == "set" {
                c.native(0, "write", &[0, 1, 11]);
                c.emit(I::Return { value: 0 });
            } else {
                c.emit(I::Return { value: 11 });
            }
        } else if operation == "construct" {
            c.native(20, "isObject", &[1]);
            let primitive = c.unless(20);
            c.create();
            c.native(20, "sourceKind", &[1]);
            c.constant(21, C::Number(1.0));
            c.eq(20, 20, 21);
            let not_buffer = c.unless(20);
            c.convert(13, 2, "index");
            c.native(20, "aligned", &[9, 13]);
            c.constant(11, C::Undefined);
            c.eq(20, 3, 7);
            let explicit = c.unless(20);
            let omitted = c.jump();
            c.patch(explicit, c.here());
            c.convert(11, 3, "index");
            c.patch(omitted, c.here());
            c.native(9, "attach", &[9, 1, 13, 11]);
            c.finish();
            c.patch(not_buffer, c.here());
            c.native(20, "sourceKind", &[1]);
            c.constant(21, C::Number(2.0));
            c.eq(20, 20, 21);
            let generic = c.unless(20);
            c.native(11, "sourceLength", &[1]);
            c.allocate();
            // InitializeTypedArrayFromTypedArray allocates before checking the
            // content type, including empty arrays and cross-kind copies.
            c.native(20, "sameContent", &[9, 1]);
            c.constant(13, C::Number(0.0));
            let copy = c.here();
            c.binary(20, B::Less, 13, 11);
            let copied = c.unless(20);
            c.native(13, "copy", &[9, 1, 13, 11]);
            c.emit(I::Jump { target: copy });
            c.patch(copied, c.here());
            c.finish();
            c.patch(generic, c.here());
            c.emit(I::WellKnownSymbol {
                dst: 15,
                symbol: JsWellKnownSymbol::Iterator,
            });
            c.emit(I::GetProperty {
                dst: 15,
                object: 1,
                key: 15,
            });
            c.native(15, "method", &[15]);
            c.eq(20, 15, 7);
            let iterable = c.unless(20);
            // Array-like: snapshot ToLength, allocate before fetching index 0.
            c.get(11, 1, "length");
            c.convert(11, 11, "length");
            c.allocate();
            c.constant(13, C::Number(0.0));
            let array_loop = c.here();
            c.binary(20, B::Less, 13, 11);
            let array_done = c.unless(20);
            c.emit(I::GetProperty {
                dst: 14,
                object: 1,
                key: 13,
            });
            c.emit(I::SetProperty {
                object: 9,
                key: 13,
                value: 14,
            });
            c.binary(13, B::Add, 13, 26);
            c.emit(I::Jump { target: array_loop });
            c.patch(array_done, c.here());
            c.finish();
            c.patch(iterable, c.here());
            c.emit(I::GetIteratorFromMethod {
                dst: 16,
                value: 1,
                method: 15,
            });
            c.native(17, "newList", &[]);
            let cleanup = c.emit(I::PushFinally { target: 0 });
            let collect = c.here();
            c.emit(I::IteratorStep {
                dst: 20,
                iterator: 16,
            });
            let collected = c.unless(20);
            c.emit(I::IteratorValue {
                dst: 14,
                iterator: 16,
            });
            c.emit(I::ArgumentsAppend {
                list: 17,
                value: 14,
            });
            c.emit(I::Jump { target: collect });
            c.patch(collected, c.here());
            c.native(11, "listLength", &[17]);
            c.allocate();
            c.constant(13, C::Number(0.0));
            let values = c.here();
            c.binary(20, B::Less, 13, 11);
            let values_done = c.unless(20);
            c.native(14, "listValue", &[17, 13]);
            c.emit(I::SetProperty {
                object: 9,
                key: 13,
                value: 14,
            });
            c.binary(13, B::Add, 13, 26);
            c.emit(I::Jump { target: values });
            c.patch(values_done, c.here());
            c.emit(I::PopFinally);
            c.native(20, "dropList", &[17]);
            c.finish();
            c.patch(cleanup, c.here());
            c.native(20, "dropList", &[17]);
            c.emit(I::EndFinally);
            c.patch(primitive, c.here());
            c.convert(11, 1, "index");
            c.create();
            c.allocate();
            c.finish();
        } else {
            return Err(invalid());
        }
        self.save_helper(
            name,
            params.into_iter().map(String::from).collect(),
            c.0,
            32,
        )
    }
    pub(super) fn typed_operation(
        &mut self,
        args: Vec<JsValue>,
        _destination: Option<u16>,
        _host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(operation) = arg(0) else {
            return Err(invalid().into());
        };
        let operation = String::from_utf16(&operation).map_err(|_| invalid())?;
        let value = match operation.as_str() {
            "number" => JsValue::Number(self.number_value(&arg(1))?),
            "bigint" => JsValue::Boolean(
                self.typed_view(id(&arg(1))?)?
                    .ok_or_else(invalid)?
                    .element
                    .is_bigint(),
            ),
            "sameContent" => {
                self.typed_same_content(
                    self.typed_view(id(&arg(1))?)?.ok_or_else(invalid)?,
                    self.typed_view(id(&arg(2))?)?.ok_or_else(invalid)?,
                )?;
                JsValue::Undefined
            }
            "index" => {
                let n = self.number_value(&arg(1))?;
                let n = number_builtins::to_integer_or_infinity(n);
                if !(0.0..=array_like::MAX_LENGTH as f64).contains(&n) {
                    return Err(range("invalid typed-array index"));
                }
                JsValue::Number(n)
            }
            "length" => JsValue::Number(array_like::to_length(self.number_value(&arg(1))?) as f64),
            "isObject" => JsValue::Boolean(is_object(&arg(1))),
            "sourceKind" => JsValue::Number(match arg(1) {
                JsValue::Object(id) => match self.get_object(id)?.kind {
                    ObjectKind::ArrayBuffer(_) => 1.0,
                    ObjectKind::TypedArray(_) => 2.0,
                    _ => 0.0,
                },
                _ => 0.0,
            }),
            "method" => match arg(1) {
                JsValue::Null | JsValue::Undefined => JsValue::Undefined,
                value if self.is_callable(&value) => value,
                _ => return Err(JsException::type_error("iterator method is not callable").into()),
            },
            "create" => {
                let kind = index(&arg(1))?;
                let element = *Element::ALL.get(kind as usize).ok_or_else(invalid)?;
                let proto =
                    self.binary_prototype(arg(2), self.typed_intrinsics[3 + element as usize * 2])?;
                self.object(
                    ObjectKind::TypedArray(TypedView {
                        buffer: 0,
                        offset: 0,
                        length: Some(0),
                        element,
                    }),
                    Some(proto),
                )?
            }
            "allocate" => {
                let target = id(&arg(1))?;
                let view = self.typed_view(target)?.ok_or_else(invalid)?;
                if view.buffer != 0 {
                    return Err(invalid().into());
                }
                let length = index(&arg(2))?;
                let bytes = length
                    .checked_mul(view.element.width() as u64)
                    .ok_or_else(|| range("typed-array byte length overflow"))?;
                let buffer = self.new_buffer(bytes, None, self.buffer_prototype)?;
                let buffer = self.claim_binary_scratch(buffer)?;
                let buffer_id = id(&buffer)?;
                let ObjectKind::TypedArray(view) = &mut self.get_object_mut(target)?.kind else {
                    return Err(invalid().into());
                };
                view.buffer = buffer_id;
                view.length = Some(length);
                buffer
            }
            "fill" => JsValue::Boolean(self.fill_buffer_chunk(id(&arg(1))?)?),
            "publish" => {
                let target = id(&arg(1))?;
                let view = self.typed_view(target)?.ok_or_else(invalid)?;
                if view.buffer == 0 || self.buffer(view.buffer)?.pending.is_some() {
                    return Err(invalid().into());
                }
                if self
                    .frames
                    .last()
                    .is_some_and(|f| f.binary_scratch == Some(view.buffer))
                {
                    self.publish_binary_scratch(view.buffer)?;
                }
                arg(1)
            }
            "aligned" => {
                let view = self.typed_view(id(&arg(1))?)?.ok_or_else(invalid)?;
                if index(&arg(2))? % view.element.width() as u64 != 0 {
                    return Err(range("typed-array byteOffset is not aligned"));
                }
                JsValue::Undefined
            }
            "attach" => {
                let target = id(&arg(1))?;
                let mut view = self.typed_view(target)?.ok_or_else(invalid)?;
                let buffer = id(&arg(2))?;
                let offset = index(&arg(3))?;
                let len = self.attached_length(buffer)?;
                let size = view.element.width() as u64;
                let length = if matches!(arg(4), JsValue::Undefined) {
                    if self.buffer(buffer)?.max.is_some() {
                        if offset > len {
                            return Err(range("typed-array offset exceeds buffer"));
                        }
                        None
                    } else {
                        if len % size != 0 || offset > len {
                            return Err(range("typed-array buffer size is not aligned"));
                        }
                        Some((len - offset) / size)
                    }
                } else {
                    let n = index(&arg(4))?;
                    if offset > len || n > (len - offset) / size {
                        return Err(range("typed-array range exceeds buffer"));
                    }
                    Some(n)
                };
                view.buffer = buffer;
                view.offset = offset;
                view.length = length;
                self.get_object_mut(target)?.kind = ObjectKind::TypedArray(view);
                arg(1)
            }
            "sourceLength" => {
                let view = self.typed_view(id(&arg(1))?)?.ok_or_else(invalid)?;
                JsValue::Number(
                    self.typed_length(view)?.ok_or_else(|| {
                        JsException::type_error("source typed array is out of bounds")
                    })? as f64,
                )
            }
            "copy" => {
                let target = self.typed_view(id(&arg(1))?)?.ok_or_else(invalid)?;
                let source = self.typed_view(id(&arg(2))?)?.ok_or_else(invalid)?;
                let start = index(&arg(3))?;
                let length = index(&arg(4))?;
                if self.typed_length(source)?.is_none_or(|n| n < length)
                    || self.typed_length(target)?.is_none_or(|n| n < length)
                {
                    return Err(
                        JsException::type_error("typed-array copy became out of bounds").into(),
                    );
                }
                if start > length {
                    return Err(invalid().into());
                }
                let count = (length - start).min(512);
                self.charge(count * (source.element.width() + target.element.width()) as u64 + 1)?;
                if source.element == target.element {
                    let size = source.element.width();
                    let mut scratch = [0u8; 4096];
                    let at = (source.offset + start * size as u64) as usize;
                    let bytes = count as usize * size;
                    scratch[..bytes].copy_from_slice(
                        &self
                            .buffer(source.buffer)?
                            .data
                            .as_ref()
                            .ok_or_else(invalid)?[at..at + bytes],
                    );
                    let at = (target.offset + start * size as u64) as usize;
                    self.buffer_mut(target.buffer)?
                        .data
                        .as_mut()
                        .ok_or_else(invalid)?[at..at + bytes]
                        .copy_from_slice(&scratch[..bytes]);
                } else {
                    for i in start..start + count {
                        let number = self.typed_read_value(source, i)?;
                        self.typed_write_value(id(&arg(1))?, i as f64, &number)?;
                    }
                }
                JsValue::Number((start + count) as f64)
            }
            "write" => {
                let JsValue::Number(n) = arg(2) else {
                    return Err(invalid().into());
                };
                self.typed_write_value(id(&arg(1))?, n, &arg(3))?;
                arg(1)
            }
            "newList" => self.new_typed_list()?,
            "dropList" => {
                let list = id(&arg(1))?;
                let frame = self.frames.last_mut().ok_or_else(invalid)?;
                if frame.typed_list != Some(list) {
                    return Err(invalid().into());
                }
                frame.typed_list = None;
                self.arguments_drop(&JsValue::Object(list))?;
                JsValue::Undefined
            }
            "listLength" => JsValue::Number(self.arguments_length(&arg(1))? as f64),
            "listValue" => self.arguments_value(
                &arg(1),
                usize::try_from(index(&arg(2))?).map_err(|_| invalid())?,
            )?,
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }
}
