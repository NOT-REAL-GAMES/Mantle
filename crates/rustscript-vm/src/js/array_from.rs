//! Array.from, edition 16: all observable operations run in resumable VM frames.
//! Iterator acquisition/stepping and the final length Set lie outside cleanup;
//! mapper and result-definition failures close the unfinished iterator.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

struct Code(Vec<I>);
impl Code {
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
            I::Jump { target: slot }
            | I::JumpIfFalse { target: slot, .. }
            | I::PushFinally { target: slot } => *slot = target,
            _ => unreachable!("Array.from helper branch"),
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
            args: args.to_vec(),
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
    pub(super) fn is_array_from_builtin(name: &str) -> bool {
        name == "Array.from" || name.starts_with("[[arrayFrom.")
    }
    pub(super) fn call_array_from_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "Array.from" => {
                let mapper = arg(1);
                let mapping = !matches!(mapper, JsValue::Undefined);
                // Class constructors are callable for IsCallable, even though
                // their [[Call]] later throws. Do not invoke the mapper here.
                if mapping && !self.is_callable(&mapper) {
                    return Err(JsException::type_error("Array.from mapper is not callable").into());
                }
                let helper = self.array_from_helper()?;
                let constructor = self.builtin("[[arrayFrom.isConstructor]]")?;
                let create = self.builtin("[[arrayFrom.create]]")?;
                let length = self.iterator_intrinsic("[[iterator.length]]")?;
                let define = self.builtin("[[arrayFrom.define]]")?;
                let to_object = self.builtin("[[arrayFrom.object]]")?;
                let method = self.builtin("[[arrayFrom.method]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![
                        arg(0),
                        mapper,
                        arg(2),
                        this,
                        JsValue::Boolean(mapping),
                        constructor,
                        create,
                        length,
                        define,
                        to_object,
                        method,
                    ],
                    destination,
                    false,
                    host,
                );
            }
            "[[arrayFrom.method]]" => match arg(0) {
                JsValue::Null | JsValue::Undefined => JsValue::Undefined,
                value if self.is_callable(&value) => value,
                _ => return Err(JsException::type_error("iterator method is not callable").into()),
            },
            "[[arrayFrom.object]]" => {
                let value = arg(0);
                if matches!(value, JsValue::Null | JsValue::Undefined) {
                    return Err(
                        JsException::type_error("Array.from input is null or undefined").into(),
                    );
                }
                self.box_value(value)?
            }
            "[[arrayFrom.isConstructor]]" => {
                JsValue::Boolean(self.array_from_is_constructor(arg(0))?)
            }
            "[[arrayFrom.create]]" => {
                let JsValue::Number(length) = arg(0) else {
                    return Err(JsError::Verification(
                        "Array.from length is not normalized".into(),
                    )
                    .into());
                };
                if !(0.0..=f64::from(u32::MAX)).contains(&length) || length.fract() != 0.0 {
                    return Err(JsException::new("RangeError", "invalid array length").into());
                }
                // ArrayCreate allocates a sparse object, never length slots.
                self.object(ObjectKind::Array(length as u32), Some(self.array_prototype))?
            }
            "[[arrayFrom.define]]" => {
                let JsValue::Number(index) = arg(1) else {
                    return Err(
                        JsError::Verification("Array.from index is not normalized".into()).into(),
                    );
                };
                if !(0.0..9_007_199_254_740_991.0).contains(&index) || index.fract() != 0.0 {
                    return Err(JsError::Verification("Array.from index is invalid".into()).into());
                }
                let name = pkey(&number_string(index));
                if let Some(result) =
                    self.typed_create_data(arg(0), &name, arg(2), destination, host)?
                {
                    return Ok(result);
                }
                self.array_from_define(arg(0), name, arg(2))?;
                JsValue::Undefined
            }
            _ => return Err(JsError::Internal("unknown Array.from intrinsic".into()).into()),
        };
        Ok(InvocationResult::Value(value))
    }

    pub(super) fn array_from_is_constructor(&mut self, mut value: JsValue) -> Result<bool, Fault> {
        for _ in 0..128 {
            self.charge(1)?;
            match value {
                JsValue::Object(id) => match &self.get_object(id)?.kind {
                    ObjectKind::Function { constructible, .. } => return Ok(*constructible),
                    ObjectKind::Builtin(name) => return Ok(builtin_metadata::is_constructor(name)),
                    ObjectKind::Bound { target, .. } => value = target.clone(),
                    ObjectKind::Proxy(data) => return Ok(data.constructor),
                    _ => return Ok(false),
                },
                JsValue::HostFunction(_) => {
                    return Err(JsException::unsupported(
                        "native function constructor capability metadata is not implemented",
                    )
                    .into());
                }
                _ => return Ok(false),
            }
        }
        Err(JsError::Resource("bound constructor depth exceeded".into()).into())
    }

    pub(super) fn array_from_define(
        &mut self,
        target: JsValue,
        name: Key,
        value: JsValue,
    ) -> Result<(), Fault> {
        let id = match target {
            JsValue::Object(id) => id,
            JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                return Err(JsException::unsupported(
                    "CreateDataProperty on a native object is not implemented",
                )
                .into());
            }
            _ => {
                return Err(
                    JsError::Verification("Array.from result is not an object".into()).into(),
                );
            }
        };
        // Own-descriptor validation, array length admission and definition scan
        // the retained property vector. Charge that real work proportionally.
        self.charge(
            (self.get_object(id)?.properties.len() as u64)
                .saturating_mul(4)
                .saturating_add(1),
        )?;
        // CreateDataProperty requests all three attributes true. An existing
        // configurable readonly/accessor property is replaceable; even a
        // writable nonconfigurable property must reject this request.
        match self.own_descriptor(id, &name)? {
            Some(property) if !property.configurable => {
                return Err(JsException::type_error(
                    "cannot redefine a non-configurable result property",
                )
                .into());
            }
            None if !self.get_object(id)?.extensible => {
                return Err(JsException::type_error("result object is not extensible").into());
            }
            _ => {}
        }
        self.array_index_writable(id, &name, true)?;
        let mapping = if let ObjectKind::Arguments {
            environment,
            mapped,
        } = &self.get_object(id)?.kind
        {
            property_index(&name)
                .and_then(|index| mapped.get(&index))
                .map(|binding| (*environment, binding.clone()))
        } else {
            None
        };
        if let Some((environment, binding)) = mapping {
            self.set_name(environment, binding, value.clone())?;
        }
        // Validation precedes mutation. This direct definition neither invokes
        // nor rejects any inherited setter/readonly property.
        self.literal_data(id, name, value, true)?;
        Ok(())
    }

    fn array_from_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ArrayFrom]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let mut c = Code(Vec::new());
        for (register, name) in [
            "items",
            "mapper",
            "thisArg",
            "constructor",
            "mapping",
            "isConstructor",
            "create",
            "length",
            "define",
            "toObject",
            "method",
        ]
        .into_iter()
        .enumerate()
        {
            c.name(register as u16, name);
        }
        // 11 undefined, 12 captured method, 13 condition, 14 result,
        // 15 record/object, 16 index, 17 zero, 18 one, 19 max, 20 value,
        // 21 array-like length, 22 temporary, 23 length key.
        c.constant(11, C::Undefined);
        c.constant(17, C::Number(0.0));
        c.constant(18, C::Number(1.0));
        c.constant(19, C::Number(9_007_199_254_740_991.0));
        c.constant(23, C::String(key("length").into()));
        c.emit(I::WellKnownSymbol {
            dst: 12,
            symbol: JsWellKnownSymbol::Iterator,
        });
        c.emit(I::GetProperty {
            dst: 12,
            object: 0,
            key: 12,
        });
        c.call(12, 10, 11, &[12]);
        c.binary(13, B::StrictEqual, 12, 11);
        let iterable = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });

        // Array-like length is observed/coerced before construction.
        c.call(15, 9, 11, &[0]);
        c.emit(I::GetProperty {
            dst: 21,
            object: 15,
            key: 23,
        });
        c.emit(I::Unary {
            dst: 21,
            op: JsUnaryOp::Plus,
            value: 21,
        });
        c.call(21, 7, 11, &[21]);
        c.call(13, 5, 11, &[3]);
        let ordinary = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });
        c.emit(I::Construct {
            dst: 14,
            callee: 3,
            args: vec![21],
        });
        let created = c.emit(I::Jump { target: 0 });
        c.patch(ordinary, c.at());
        c.call(14, 6, 11, &[21]);
        c.patch(created, c.at());
        c.emit(I::Move { dst: 16, src: 17 });
        let array_loop = c.at();
        c.binary(13, B::Less, 16, 21);
        let array_done = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });
        c.emit(I::GetProperty {
            dst: 20,
            object: 15,
            key: 16,
        });
        let array_unmapped = c.emit(I::JumpIfFalse {
            condition: 4,
            target: 0,
        });
        c.call(20, 1, 2, &[20, 16]);
        c.patch(array_unmapped, c.at());
        c.call(22, 8, 11, &[14, 16, 20]);
        c.binary(16, B::Add, 16, 18);
        c.emit(I::Jump { target: array_loop });
        c.patch(array_done, c.at());
        c.emit(I::SetProperty {
            object: 14,
            key: 23,
            value: 21,
        });
        c.emit(I::Return { value: 14 });

        // Iterable construction precedes calling the already captured method.
        c.patch(iterable, c.at());
        c.call(13, 5, 11, &[3]);
        let ordinary = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });
        c.emit(I::Construct {
            dst: 14,
            callee: 3,
            args: vec![],
        });
        let created = c.emit(I::Jump { target: 0 });
        c.patch(ordinary, c.at());
        c.call(14, 6, 11, &[17]);
        c.patch(created, c.at());
        c.emit(I::GetIteratorFromMethod {
            dst: 15,
            value: 0,
            method: 12,
        });
        c.emit(I::Move { dst: 16, src: 17 });
        let iterator_loop = c.at();
        c.binary(13, B::Less, 16, 19);
        let too_long = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });
        // Abrupt next/done/value propagation never crosses the close handler.
        c.emit(I::IteratorStep {
            dst: 13,
            iterator: 15,
        });
        let exhausted = c.emit(I::JumpIfFalse {
            condition: 13,
            target: 0,
        });
        c.emit(I::IteratorValue {
            dst: 20,
            iterator: 15,
        });
        let close_mapping = c.emit(I::PushFinally { target: 0 });
        let unmapped = c.emit(I::JumpIfFalse {
            condition: 4,
            target: 0,
        });
        c.call(20, 1, 2, &[20, 16]);
        c.patch(unmapped, c.at());
        c.call(22, 8, 11, &[14, 16, 20]);
        c.emit(I::PopFinally);
        c.binary(16, B::Add, 16, 18);
        c.emit(I::Jump {
            target: iterator_loop,
        });
        c.patch(exhausted, c.at());
        c.emit(I::SetProperty {
            object: 14,
            key: 23,
            value: 16,
        });
        c.emit(I::Return { value: 14 });
        c.patch(too_long, c.at());
        let close_limit = c.emit(I::PushFinally { target: 0 });
        c.emit(I::ThrowTypeError {
            message: "Array.from exceeds the maximum safe index".into(),
        });
        c.patch(close_mapping, c.at());
        c.patch(close_limit, c.at());
        c.emit(I::IteratorClose { iterator: 15 });
        c.emit(I::EndFinally);
        self.save_helper(
            name.into(),
            vec![
                "items".into(),
                "mapper".into(),
                "thisArg".into(),
                "constructor".into(),
                "mapping".into(),
                "isConstructor".into(),
                "create".into(),
                "length".into(),
                "define".into(),
                "toObject".into(),
                "method".into(),
            ],
            c.0,
            24,
        )
    }
}
