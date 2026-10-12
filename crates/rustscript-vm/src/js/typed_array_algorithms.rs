//! Shared edition-16 typed-array creation and static algorithms. All observable
//! Get/Call/Construct operations run in verified frames. Collected values have
//! the same frame-owned List lifetime as typed-array constructor input.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

struct Code(Vec<I>);
impl Code {
    fn emit(&mut self, op: I) -> usize {
        let n = self.0.len();
        self.0.push(op);
        n
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.0[at] {
            I::Jump { target: t } | I::JumpIfFalse { target: t, .. } => *t = target,
            _ => unreachable!(),
        }
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn native(&mut self, dst: u16, operation: &str, args: &[u16]) {
        self.constant(30, C::String(key(operation).into()));
        let mut values = vec![30];
        values.extend_from_slice(args);
        self.emit(I::Call {
            dst,
            callee: 5,
            this: 6,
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
    fn binary(&mut self, dst: u16, op: B, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op,
            left,
            right,
        });
    }
    fn unless(&mut self, value: u16) -> usize {
        self.emit(I::JumpIfFalse {
            condition: value,
            target: 0,
        })
    }
    fn jump(&mut self) -> usize {
        self.emit(I::Jump { target: 0 })
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
    fn construct_length(&mut self, constructor: u16, length: u16, result: u16) {
        self.emit(I::Construct {
            dst: result,
            callee: constructor,
            args: vec![length],
        });
        self.native(result, "result", &[result, 7, length]);
    }
}

impl JsRuntime {
    pub(super) fn typed_validate(
        &self,
        value: &JsValue,
    ) -> Result<(u64, typed_arrays::TypedView, u64), Fault> {
        let JsValue::Object(id) = value else {
            return Err(JsException::type_error("receiver is not a typed array").into());
        };
        let view = self
            .typed_view(*id)?
            .ok_or_else(|| JsException::type_error("receiver is not a typed array"))?;
        let length = self
            .typed_length(view)?
            .ok_or_else(|| JsException::type_error("typed array is detached or out of bounds"))?;
        Ok((*id, view, length))
    }
    pub(super) fn typed_algorithm_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.typed_intrinsics[typed_arrays::TYPED_ALGORITHM_SLOT] == 0 {
            let JsValue::Object(id) = self.builtin("[[typedAlgorithms]]")? else {
                unreachable!()
            };
            self.typed_intrinsics[typed_arrays::TYPED_ALGORITHM_SLOT] = id;
        }
        Ok(JsValue::Object(
            self.typed_intrinsics[typed_arrays::TYPED_ALGORITHM_SLOT],
        ))
    }
    pub(super) fn typed_methods_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.typed_intrinsics[typed_arrays::TYPED_METHOD_SLOT] == 0 {
            let JsValue::Object(id) = self.builtin("[[typedMethods]]")? else {
                unreachable!()
            };
            self.typed_intrinsics[typed_arrays::TYPED_METHOD_SLOT] = id;
        }
        Ok(JsValue::Object(
            self.typed_intrinsics[typed_arrays::TYPED_METHOD_SLOT],
        ))
    }
    pub(super) fn initialize_typed_algorithms(&mut self) -> Result<(), JsError> {
        let constructor = self.typed_intrinsics[0];
        let prototype = self.typed_intrinsics[1];
        for name in ["from", "of"] {
            self.method(constructor, name, &format!("TypedArray.{name}"))?;
        }
        for name in [
            "entries",
            "keys",
            "values",
            "at",
            "copyWithin",
            "every",
            "fill",
            "filter",
            "find",
            "findIndex",
            "findLast",
            "findLastIndex",
            "forEach",
            "includes",
            "indexOf",
            "join",
            "lastIndexOf",
            "map",
            "reduce",
            "reduceRight",
            "reverse",
            "set",
            "slice",
            "some",
            "sort",
            "subarray",
            "toLocaleString",
            "toReversed",
            "toSorted",
            "with",
        ] {
            self.method(prototype, name, &format!("TypedArray.prototype.{name}"))?;
        }
        let to_string = self
            .own_descriptor(self.array_prototype, &pkey("toString"))?
            .ok_or_else(|| JsError::Internal("missing Array toString intrinsic".into()))?
            .value;
        self.hidden(prototype, "toString", to_string)?;
        let values = self
            .own_descriptor(prototype, &pkey("values"))?
            .ok_or_else(|| JsError::Internal("missing typed-array values intrinsic".into()))?
            .value;
        let key = Key::Symbol(JsWellKnownSymbol::Iterator.symbol());
        self.own_set(prototype, key.clone(), values)?;
        self.get_object_mut(prototype)?
            .properties
            .iter_mut()
            .find(|p| p.key == key)
            .expect("iterator alias")
            .enumerable = false;
        Ok(())
    }
    fn typed_algorithm_call(
        &mut self,
        operation: &str,
        receiver: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if args.len() > 3 {
            return Err(JsError::Verification(
                "typed creation argument count exceeds trusted schema".into(),
            )
            .into());
        }
        let helper = self.typed_algorithm_helper(operation)?;
        let intrinsic = self.typed_algorithm_intrinsic()?;
        let count = args.len();
        let mut values = vec![receiver];
        values.extend(args);
        values.resize(4, JsValue::Undefined);
        values.push(JsValue::Number(count as f64));
        values.push(intrinsic);
        self.invoke(helper, JsValue::Undefined, values, destination, false, host)
    }
    pub(super) fn typed_species_create(
        &mut self,
        exemplar: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.typed_algorithm_call("species", exemplar, args, destination, host)
    }
    pub(super) fn typed_same_type_create(
        &mut self,
        exemplar: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        self.typed_algorithm_call("same", exemplar, args, destination, host)
    }
    pub(super) fn call_typed_static(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        // Validate before reading the source's iterator or an optional mapper.
        if !self.array_from_is_constructor(this.clone())? {
            return Err(JsException::type_error(
                "typed-array static receiver is not a constructor",
            )
            .into());
        }
        if name == "TypedArray.from" {
            return self.typed_algorithm_call(
                "from",
                this,
                args.into_iter().take(3).collect(),
                destination,
                host,
            );
        }
        let helper = self.typed_algorithm_helper("of")?;
        let intrinsic = self.typed_algorithm_intrinsic()?;
        let length = args.len();
        // The invocation receipt already owns the exact input Vec/payload.
        // Move it into a frame-owned List without scanning or duplicating values.
        let list = self.arguments_adopt(args)?;
        let result = self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                this,
                list.clone(),
                JsValue::Number(length as f64),
                JsValue::Undefined,
                JsValue::Number(2.0),
                intrinsic,
            ],
            destination,
            false,
            host,
        );
        match result {
            Ok(InvocationResult::Frame) => {
                let JsValue::Object(id) = list else {
                    unreachable!()
                };
                self.frames
                    .last_mut()
                    .expect("new static helper frame")
                    .typed_list = Some(id);
                Ok(InvocationResult::Frame)
            }
            Ok(InvocationResult::Value(_)) => {
                self.arguments_drop(&list)?;
                Err(
                    JsError::Verification("static typed-array helper did not suspend".into())
                        .into(),
                )
            }
            Err(error) => {
                self.arguments_drop(&list)?;
                Err(error)
            }
        }
    }
    pub(super) fn call_typed_algorithm_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(op) = arg(0) else {
            return Err(JsError::Verification("invalid typed algorithm operation".into()).into());
        };
        let value = match String::from_utf16(&op)
            .map_err(|_| JsError::Verification("invalid operation text".into()))?
            .as_str()
        {
            "default" => {
                let JsValue::Object(id) = arg(1) else {
                    return Err(JsException::type_error("typed-array exemplar required").into());
                };
                let view = self
                    .typed_view(id)?
                    .ok_or_else(|| JsException::type_error("typed-array exemplar required"))?;
                JsValue::Object(self.typed_intrinsics[2 + view.element as usize * 2])
            }
            "constructorObject" => {
                if !is_object(&arg(1)) {
                    return Err(JsException::type_error(
                        "typed-array constructor property is not an object",
                    )
                    .into());
                }
                arg(1)
            }
            "constructor" => {
                if !self.array_from_is_constructor(arg(1))? {
                    return Err(JsException::type_error(
                        "typed-array species is not a constructor",
                    )
                    .into());
                }
                arg(1)
            }
            "mapper" => {
                let value = arg(1);
                if value != JsValue::Undefined && !self.is_callable(&value) {
                    return Err(
                        JsException::type_error("typed-array mapper is not callable").into(),
                    );
                }
                JsValue::Boolean(value != JsValue::Undefined)
            }
            "method" => match arg(1) {
                JsValue::Null | JsValue::Undefined => JsValue::Undefined,
                value if self.is_callable(&value) => value,
                _ => return Err(JsException::type_error("iterator method is not callable").into()),
            },
            "object" => self.box_value(arg(1))?,
            "length" => JsValue::Number(array_like::to_length(self.number_value(&arg(1))?) as f64),
            "sameContent" => {
                let JsValue::Object(exemplar) = arg(1) else {
                    return Err(JsException::type_error("typed-array exemplar required").into());
                };
                let view = self
                    .typed_view(exemplar)?
                    .ok_or_else(|| JsException::type_error("typed-array exemplar required"))?;
                let (_, result, _) = self.typed_validate(&arg(2))?;
                self.typed_same_content(view, result)?;
                arg(2)
            }
            "result" => {
                let result = arg(1);
                let (_, _, length) = self.typed_validate(&result)?;
                if arg(2) == JsValue::Number(1.0)
                    && let JsValue::Number(required) = arg(3)
                    && (length as f64) < required
                {
                    return Err(JsException::type_error(
                        "typed-array constructor returned a short result",
                    )
                    .into());
                }
                result
            }
            "newList" => self.new_typed_list()?,
            "listLength" => JsValue::Number(self.arguments_length(&arg(1))? as f64),
            "listValue" => {
                let JsValue::Number(index) = arg(2) else {
                    return Err(JsError::Verification("invalid list index".into()).into());
                };
                if !index.is_finite()
                    || index < 0.0
                    || index.fract() != 0.0
                    || index > usize::MAX as f64
                {
                    return Err(JsError::Verification("invalid list index".into()).into());
                }
                self.arguments_value(&arg(1), index as usize)?
            }
            _ => {
                return Err(
                    JsError::Verification("unknown typed-array shared operation".into()).into(),
                );
            }
        };
        // No native host operation is implemented by this intrinsic.
        let _ = host;
        Ok(InvocationResult::Value(value))
    }
    fn typed_algorithm_helper(&mut self, operation: &str) -> Result<JsValue, JsError> {
        let name = format!("[[typedAlgorithm:{operation}]]");
        if let Some(helper) = self.cached_helper(&name) {
            return Ok(helper);
        }
        let params = ["receiver", "first", "second", "third", "count", "intrinsic"];
        let mut c = Code(Vec::new());
        for (i, param) in params.iter().enumerate() {
            c.emit(I::GetName {
                dst: i as u16,
                name: (*param).into(),
            });
        }
        c.constant(6, C::Undefined);
        c.constant(7, C::Number(1.0));
        c.constant(8, C::Number(0.0));
        if operation == "species" || operation == "same" {
            c.native(9, "default", &[0]);
            if operation == "species" {
                c.get(10, 0, "constructor");
                c.binary(11, B::StrictEqual, 10, 6);
                let present = c.unless(11);
                let use_default = c.jump();
                c.patch(present, c.at());
                c.native(10, "constructorObject", &[10]);
                c.emit(I::WellKnownSymbol {
                    dst: 11,
                    symbol: JsWellKnownSymbol::Species,
                });
                c.emit(I::GetProperty {
                    dst: 10,
                    object: 10,
                    key: 11,
                });
                c.constant(11, C::Null);
                c.binary(11, B::StrictEqual, 10, 11);
                let not_null = c.unless(11);
                let default_null = c.jump();
                c.patch(not_null, c.at());
                c.binary(11, B::StrictEqual, 10, 6);
                let has_species = c.unless(11);
                let default_undefined = c.jump();
                c.patch(has_species, c.at());
                c.native(9, "constructor", &[10]);
                c.patch(use_default, c.at());
                c.patch(default_null, c.at());
                c.patch(default_undefined, c.at());
            }
            let mut done = Vec::new();
            for count in 0..3 {
                c.constant(10, C::Number(count as f64));
                c.binary(11, B::StrictEqual, 4, 10);
                let next = c.unless(11);
                c.emit(I::Construct {
                    dst: 12,
                    callee: 9,
                    args: (1..=count).map(|n| n as u16).collect(),
                });
                done.push(c.jump());
                c.patch(next, c.at());
            }
            c.emit(I::Construct {
                dst: 12,
                callee: 9,
                args: vec![1, 2, 3],
            });
            for jump in done {
                c.patch(jump, c.at());
            }
            c.native(12, "result", &[12, 4, 1]);
            if operation == "species" {
                // Species content validation is after Construct + result bounds,
                // even for zero length; the exemplar itself may now be detached.
                c.native(12, "sameContent", &[0, 12]);
            }
            c.ret(12);
        } else if operation == "of" {
            c.construct_length(0, 2, 12);
            c.constant(13, C::Number(0.0));
            let top = c.at();
            c.binary(14, B::Less, 13, 2);
            let done = c.unless(14);
            c.native(15, "listValue", &[1, 13]);
            c.emit(I::SetProperty {
                object: 12,
                key: 13,
                value: 15,
            });
            c.binary(13, B::Add, 13, 7);
            c.emit(I::Jump { target: top });
            c.patch(done, c.at());
            c.ret(12);
        } else if operation == "from" {
            c.native(9, "mapper", &[2]);
            c.emit(I::WellKnownSymbol {
                dst: 10,
                symbol: JsWellKnownSymbol::Iterator,
            });
            c.emit(I::GetProperty {
                dst: 10,
                object: 1,
                key: 10,
            });
            c.native(10, "method", &[10]);
            c.binary(11, B::StrictEqual, 10, 6);
            let iterable = c.unless(11);
            c.native(1, "object", &[1]);
            c.get(11, 1, "length");
            c.emit(I::Unary {
                dst: 11,
                op: JsUnaryOp::Plus,
                value: 11,
            });
            c.native(11, "length", &[11]);
            c.construct_length(0, 11, 12);
            c.constant(13, C::Number(0.0));
            let array_top = c.at();
            c.binary(14, B::Less, 13, 11);
            let array_done = c.unless(14);
            c.emit(I::GetProperty {
                dst: 15,
                object: 1,
                key: 13,
            });
            let unmapped = c.unless(9);
            c.emit(I::Call {
                dst: 15,
                callee: 2,
                this: 3,
                args: vec![15, 13],
            });
            c.patch(unmapped, c.at());
            c.emit(I::SetProperty {
                object: 12,
                key: 13,
                value: 15,
            });
            c.binary(13, B::Add, 13, 7);
            c.emit(I::Jump { target: array_top });
            c.patch(array_done, c.at());
            c.ret(12);
            c.patch(iterable, c.at());
            c.emit(I::GetIteratorFromMethod {
                dst: 16,
                value: 1,
                method: 10,
            });
            c.native(17, "newList", &[]);
            let collect = c.at();
            c.emit(I::IteratorStep {
                dst: 14,
                iterator: 16,
            });
            let collected = c.unless(14);
            c.emit(I::IteratorValue {
                dst: 15,
                iterator: 16,
            });
            c.emit(I::ArgumentsAppend {
                list: 17,
                value: 15,
            });
            c.emit(I::Jump { target: collect });
            c.patch(collected, c.at());
            c.native(11, "listLength", &[17]);
            c.construct_length(0, 11, 12);
            c.constant(13, C::Number(0.0));
            let list_top = c.at();
            c.binary(14, B::Less, 13, 11);
            let list_done = c.unless(14);
            c.native(15, "listValue", &[17, 13]);
            let unmapped = c.unless(9);
            c.emit(I::Call {
                dst: 15,
                callee: 2,
                this: 3,
                args: vec![15, 13],
            });
            c.patch(unmapped, c.at());
            c.emit(I::SetProperty {
                object: 12,
                key: 13,
                value: 15,
            });
            c.binary(13, B::Add, 13, 7);
            c.emit(I::Jump { target: list_top });
            c.patch(list_done, c.at());
            c.ret(12);
        } else {
            return Err(JsError::Verification(
                "unknown typed-array algorithm helper".into(),
            ));
        }
        self.save_helper(
            name,
            params.into_iter().map(String::from).collect(),
            c.0,
            32,
        )
    }
}

#[cfg(test)]
#[path = "typed_array_algorithm_tests.rs"]
mod tests;
