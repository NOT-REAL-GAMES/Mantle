//! Yieldable Array algorithms. All guest getters, coercions and callbacks execute
//! in ordinary VM frames; no builtin recursively enters the VM runner.
//! Merge comparisons and private dense scratch access are bounded efficiently.
//! Generic source lookup/writeback still use the VM's linear property vectors,
//! so total sorting work can remain quadratic for large ordinary objects.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

struct Code(Vec<I>);
impl Code {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn emit(&mut self, instruction: I) -> usize {
        let at = self.0.len();
        self.0.push(instruction);
        at
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: value } | I::JumpIfFalse { target: value, .. } => *value = target,
            _ => unreachable!("array helper branch"),
        }
    }
    fn name(&mut self, dst: u16, name: &str) {
        self.emit(I::GetName {
            dst,
            name: name.into(),
        });
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.emit(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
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
}

impl JsRuntime {
    pub(super) fn is_array_algorithm(name: &str) -> bool {
        matches!(
            name,
            "Array.prototype.reduce" | "Array.prototype.reduceRight" | "Array.prototype.sort"
        ) || name.starts_with("[[array.")
    }
    pub(super) fn call_array_algorithm(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        construct: bool,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if construct {
            return Err(JsException::type_error("array method is not a constructor").into());
        }
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "Array.prototype.reduce" | "Array.prototype.reduceRight" => {
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "array method receiver is null or undefined",
                    )
                    .into());
                }
                let object = self.box_value(this)?;
                let function = self.reduce_helper(name.ends_with("reduceRight"))?;
                let converter = self.primitive_function()?;
                let validate = self.builtin("[[array.reduceLength]]")?;
                let empty = self.builtin("[[array.emptyReduce]]")?;
                return self.invoke(
                    function,
                    JsValue::Undefined,
                    vec![
                        object,
                        arg(0),
                        arg(1),
                        JsValue::Boolean(args.len() > 1),
                        converter,
                        validate,
                        empty,
                    ],
                    destination,
                    false,
                    host,
                );
            }
            "Array.prototype.sort" => {
                // Reject before ToObject/Get(length), matching current ECMA-262.
                // ES5 leaves behavior with an inconsistent comparator unspecified.
                if !matches!(arg(0), JsValue::Undefined) && self.type_of(&arg(0)) != "function" {
                    return Err(JsException::type_error("array callback is not callable").into());
                }
                if matches!(this, JsValue::Null | JsValue::Undefined) {
                    return Err(JsException::type_error(
                        "array method receiver is null or undefined",
                    )
                    .into());
                }
                let object = self.box_value(this)?;
                let function = self.sort_helper()?;
                let converter = self.primitive_function()?;
                let validate = self.builtin("[[array.sortLength]]")?;
                let append = self.builtin("[[array.bufferAppend]]")?;
                let read = self.builtin("[[array.bufferRead]]")?;
                let write = self.builtin("[[array.bufferWrite]]")?;
                let compare = self.sort_compare_helper()?;
                let native_compare = self.builtin("[[array.sortCompare]]")?;
                return self.invoke(
                    function,
                    JsValue::Undefined,
                    vec![
                        object,
                        arg(0),
                        converter,
                        validate,
                        append,
                        read,
                        write,
                        compare,
                        native_compare,
                    ],
                    destination,
                    false,
                    host,
                );
            }
            "[[array.bufferAppend]]" => {
                let id = self.sort_buffer_id(&arg(0))?;
                let ObjectKind::Array(length) = self.get_object(id)?.kind else {
                    unreachable!()
                };
                self.sort_buffer_write(&arg(0), length as usize, arg(1))?;
                JsValue::Undefined
            }
            "[[array.bufferRead]]" => {
                let JsValue::Number(index) = arg(1) else {
                    return Err(
                        JsError::Internal("sort scratch index is not numeric".into()).into(),
                    );
                };
                self.sort_buffer_read(&arg(0), index as usize)?
            }
            "[[array.bufferWrite]]" => {
                let JsValue::Number(index) = arg(1) else {
                    return Err(
                        JsError::Internal("sort scratch index is not numeric".into()).into(),
                    );
                };
                self.sort_buffer_write(&arg(0), index as usize, arg(2))?;
                JsValue::Undefined
            }
            "[[array.sortCompare]]" => {
                if arg(2).is_truthy() {
                    let left = self.to_units(&arg(0))?;
                    let right = self.to_units(&arg(1))?;
                    self.charge_category((left.len() + right.len()) as u64, ChargeKind::String)?;
                    JsValue::Boolean(left > right)
                } else {
                    JsValue::Boolean(self.number_value(&arg(0))? > 0.0)
                }
            }
            "[[array.reduceLength]]" | "[[array.sortLength]]" => {
                // The helper has already performed ToPrimitive with number hint.
                // ES5 specifies ToUint32, rather than modern ToLength.
                let length = to_i32(self.number_value(&arg(0))?) as u32;
                if self.type_of(&arg(1)) != "function"
                    && !(name == "[[array.sortLength]]" && matches!(arg(1), JsValue::Undefined))
                {
                    return Err(JsException::type_error("array callback is not callable").into());
                }
                if u64::from(length) > self.limits.heap_bytes as u64 / 8 {
                    return Err(JsError::Resource(
                        "array-like length exceeds bounded iteration capacity".into(),
                    )
                    .into());
                }
                JsValue::Number(f64::from(length))
            }
            "[[array.emptyReduce]]" => {
                return Err(
                    JsException::type_error("reduce of empty array with no initial value").into(),
                );
            }
            _ => return Err(JsError::Internal("unknown array algorithm helper".into()).into()),
        };
        Ok(InvocationResult::Value(value))
    }
    fn reduce_helper(&mut self, right: bool) -> Result<JsValue, JsError> {
        let name = if right {
            "[[ArrayReduceRight]]"
        } else {
            "[[ArrayReduce]]"
        };
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let params = [
            "object",
            "callback",
            "accumulator",
            "seeded",
            "converter",
            "validate",
            "empty",
        ];
        let mut c = Code::new();
        for (index, param) in params.iter().enumerate() {
            c.name(index as u16, param);
        }
        c.constant(7, C::Undefined);
        c.constant(8, C::String(key("number")));
        c.constant(9, C::String(key("length")));
        c.constant(10, C::Number(0.0));
        c.constant(11, C::Number(1.0));
        c.emit(I::GetProperty {
            dst: 12,
            object: 0,
            key: 9,
        });
        c.call(12, 4, 7, &[12, 8]);
        c.call(12, 5, 7, &[12, 1]);
        if right {
            c.binary(13, B::Subtract, 12, 11);
        } else {
            c.emit(I::Move { dst: 13, src: 10 });
        }
        let start = c.at();
        if right {
            c.binary(14, B::GreaterEqual, 13, 10);
        } else {
            c.binary(14, B::Less, 13, 12);
        }
        let end = c.emit(I::JumpIfFalse {
            condition: 14,
            target: 0,
        });
        c.binary(14, B::In, 13, 0);
        let hole = c.emit(I::JumpIfFalse {
            condition: 14,
            target: 0,
        });
        c.emit(I::GetProperty {
            dst: 15,
            object: 0,
            key: 13,
        });
        let seed = c.emit(I::JumpIfFalse {
            condition: 3,
            target: 0,
        });
        c.call(2, 1, 7, &[2, 15, 13, 0]);
        let after_callback = c.emit(I::Jump { target: 0 });
        c.patch(seed, c.at());
        c.emit(I::Move { dst: 2, src: 15 });
        c.constant(3, C::Boolean(true));
        let next = c.at();
        c.patch(hole, next);
        c.patch(after_callback, next);
        c.binary(13, if right { B::Subtract } else { B::Add }, 13, 11);
        c.emit(I::Jump { target: start });
        c.patch(end, c.at());
        let empty = c.emit(I::JumpIfFalse {
            condition: 3,
            target: 0,
        });
        c.emit(I::Return { value: 2 });
        c.patch(empty, c.at());
        c.call(14, 6, 7, &[]);
        c.emit(I::Return { value: 14 });
        self.save_helper(
            name.into(),
            params.iter().map(|p| (*p).into()).collect(),
            c.0,
            16,
        )
    }
}

impl JsRuntime {
    fn sort_buffer_id(&self, value: &JsValue) -> Result<u64, JsError> {
        let JsValue::Object(id) = value else {
            return Err(JsError::Internal("sort scratch is not an object".into()));
        };
        if !matches!(self.get_object(*id)?.kind, ObjectKind::Array(_)) {
            return Err(JsError::Internal("sort scratch is not an array".into()));
        }
        Ok(*id)
    }
    fn sort_buffer_read(&self, value: &JsValue, index: usize) -> ResultValue {
        let id = self.sort_buffer_id(value)?;
        let object = self.get_object(id)?;
        let ObjectKind::Array(length) = object.kind else {
            unreachable!()
        };
        if index >= length as usize {
            return Err(JsError::Internal("sort scratch read is out of bounds".into()).into());
        }
        let property = object
            .properties
            .get(index + 1)
            .ok_or_else(|| JsError::Internal("sort scratch slot is absent".into()))?;
        if array_index(&property.key) != Some(index as u32) {
            return Err(JsError::Internal("sort scratch slot is not dense".into()).into());
        }
        Ok(property.value.clone())
    }
    fn sort_buffer_write(
        &mut self,
        value: &JsValue,
        index: usize,
        item: JsValue,
    ) -> Result<(), Fault> {
        let id = self.sort_buffer_id(value)?;
        let object = self.get_object(id)?;
        let ObjectKind::Array(length) = object.kind else {
            unreachable!()
        };
        if index > length as usize {
            return Err(JsError::Internal("sort scratch write is not dense".into()).into());
        }
        if index == length as usize {
            let name = key(&index.to_string());
            self.charge_bytes(name.len() * 2 + value_bytes(&item) + 128)?;
            let object = self.get_object_mut(id)?;
            object.properties.push(Property {
                key: name,
                value: item,
                getter: None,
                setter: None,
                accessor: false,
                writable: true,
                enumerable: true,
                configurable: true,
            });
            object.kind = ObjectKind::Array(length + 1);
            object.properties[0].value = JsValue::Number(f64::from(length) + 1.0);
        } else {
            let old = object
                .properties
                .get(index + 1)
                .ok_or_else(|| JsError::Internal("sort scratch slot is absent".into()))?;
            if array_index(&old.key) != Some(index as u32) {
                return Err(JsError::Internal("sort scratch slot is not dense".into()).into());
            }
            self.charge_bytes(value_bytes(&item).saturating_sub(value_bytes(&old.value)))?;
            self.get_object_mut(id)?.properties[index + 1].value = item;
        }
        Ok(())
    }
    fn sort_compare_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ArraySortCompare]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let params = ["left", "right", "compare", "converter", "nativeCompare"];
        let mut c = Code::new();
        for (i, p) in params.iter().enumerate() {
            c.name(i as u16, p);
        }
        c.constant(5, C::Undefined);
        c.constant(6, C::String(key("string")));
        c.constant(7, C::String(key("number")));
        c.binary(8, B::StrictEqual, 0, 5);
        let left_present = c.emit(I::JumpIfFalse {
            condition: 8,
            target: 0,
        });
        c.binary(8, B::StrictNotEqual, 1, 5);
        c.emit(I::Return { value: 8 });
        c.patch(left_present, c.at());
        c.binary(8, B::StrictEqual, 1, 5);
        let right_present = c.emit(I::JumpIfFalse {
            condition: 8,
            target: 0,
        });
        c.constant(8, C::Boolean(false));
        c.emit(I::Return { value: 8 });
        c.patch(right_present, c.at());
        c.binary(8, B::StrictEqual, 2, 5);
        let custom = c.emit(I::JumpIfFalse {
            condition: 8,
            target: 0,
        });
        c.call(0, 3, 5, &[0, 6]);
        c.call(1, 3, 5, &[1, 6]);
        c.constant(8, C::Boolean(true));
        c.call(8, 4, 5, &[0, 1, 8]);
        c.emit(I::Return { value: 8 });
        c.patch(custom, c.at());
        c.call(8, 2, 5, &[0, 1]);
        c.call(8, 3, 5, &[8, 7]);
        c.constant(9, C::Boolean(false));
        c.call(8, 4, 5, &[8, 5, 9]);
        c.emit(I::Return { value: 8 });
        self.save_helper(
            name.into(),
            params.iter().map(|p| (*p).into()).collect(),
            c.0,
            10,
        )
    }
    fn sort_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ArraySort]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let params = [
            "object",
            "callback",
            "converter",
            "validate",
            "append",
            "read",
            "write",
            "compare",
            "nativeCompare",
        ];
        let mut c = Code::new();
        for (i, p) in params.iter().enumerate() {
            c.name(i as u16, p);
        }
        c.constant(9, C::Undefined);
        c.constant(10, C::Number(0.0));
        c.constant(11, C::Number(1.0));
        c.constant(12, C::Number(2.0));
        c.constant(13, C::String(key("length")));
        c.constant(14, C::String(key("number")));
        c.emit(I::GetProperty {
            dst: 15,
            object: 0,
            key: 13,
        });
        c.call(15, 2, 9, &[15, 14]);
        c.call(15, 3, 9, &[15, 1]);
        c.emit(I::Array {
            dst: 16,
            items: vec![],
        });
        c.emit(I::Array {
            dst: 17,
            items: vec![],
        });
        c.emit(I::Move { dst: 18, src: 10 });
        c.emit(I::Move { dst: 19, src: 10 });
        let collect = c.at();
        c.binary(20, B::Less, 18, 15);
        let collected = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.binary(20, B::In, 18, 0);
        let hole = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.emit(I::GetProperty {
            dst: 21,
            object: 0,
            key: 18,
        });
        c.call(20, 4, 9, &[16, 21]);
        c.binary(19, B::Add, 19, 11);
        c.patch(hole, c.at());
        c.binary(18, B::Add, 18, 11);
        c.emit(I::Jump { target: collect });
        c.patch(collected, c.at());
        c.emit(I::Move { dst: 22, src: 11 });
        let pass = c.at();
        c.binary(20, B::Less, 22, 19);
        let sorted = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.emit(I::Move { dst: 23, src: 10 });
        let batch = c.at();
        c.binary(20, B::Less, 23, 19);
        let pass_end = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.binary(24, B::Add, 23, 22);
        c.binary(20, B::Greater, 24, 19);
        let middle_ok = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.emit(I::Move { dst: 24, src: 19 });
        c.patch(middle_ok, c.at());
        c.binary(25, B::Add, 24, 22);
        c.binary(20, B::Greater, 25, 19);
        let end_ok = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.emit(I::Move { dst: 25, src: 19 });
        c.patch(end_ok, c.at());
        c.emit(I::Move { dst: 26, src: 23 });
        c.emit(I::Move { dst: 27, src: 24 });
        c.emit(I::Move { dst: 28, src: 23 });
        let merge = c.at();
        c.binary(20, B::Less, 28, 25);
        let merged = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.binary(20, B::Less, 26, 24);
        let no_left = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.binary(20, B::Less, 27, 25);
        let no_right = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.call(29, 5, 9, &[16, 26]);
        c.call(30, 5, 9, &[16, 27]);
        c.call(31, 7, 9, &[29, 30, 1, 2, 8]);
        let take_left = c.emit(I::JumpIfFalse {
            condition: 31,
            target: 0,
        });
        c.patch(no_left, c.at());
        c.call(31, 5, 9, &[16, 27]);
        c.call(20, 6, 9, &[17, 28, 31]);
        c.binary(27, B::Add, 27, 11);
        let advanced = c.emit(I::Jump { target: 0 });
        c.patch(no_right, c.at());
        c.patch(take_left, c.at());
        c.call(31, 5, 9, &[16, 26]);
        c.call(20, 6, 9, &[17, 28, 31]);
        c.binary(26, B::Add, 26, 11);
        c.patch(advanced, c.at());
        c.binary(28, B::Add, 28, 11);
        c.emit(I::Jump { target: merge });
        c.patch(merged, c.at());
        c.emit(I::Move { dst: 23, src: 25 });
        c.emit(I::Jump { target: batch });
        c.patch(pass_end, c.at());
        c.emit(I::Move { dst: 31, src: 16 });
        c.emit(I::Move { dst: 16, src: 17 });
        c.emit(I::Move { dst: 17, src: 31 });
        c.binary(22, B::Multiply, 22, 12);
        c.emit(I::Jump { target: pass });
        c.patch(sorted, c.at());
        c.emit(I::Move { dst: 18, src: 10 });
        let write = c.at();
        c.binary(20, B::Less, 18, 19);
        let written = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.call(21, 5, 9, &[16, 18]);
        c.emit(I::SetProperty {
            object: 0,
            key: 18,
            value: 21,
        });
        c.binary(18, B::Add, 18, 11);
        c.emit(I::Jump { target: write });
        c.patch(written, c.at());
        let delete = c.at();
        c.binary(20, B::Less, 18, 15);
        let done = c.emit(I::JumpIfFalse {
            condition: 20,
            target: 0,
        });
        c.emit(I::DeleteProperty {
            dst: 20,
            object: 0,
            key: 18,
        });
        c.binary(18, B::Add, 18, 11);
        c.emit(I::Jump { target: delete });
        c.patch(done, c.at());
        c.emit(I::Return { value: 0 });
        self.save_helper(
            name.into(),
            params.iter().map(|p| (*p).into()).collect(),
            c.0,
            32,
        )
    }
}
