//! Math arguments are converted in specification order through ordinary VM
//! frames. Private dense scratch arrays never inherit guest-controlled hooks.
use super::*;

impl JsRuntime {
    pub(super) fn is_math_builtin(name: &str) -> bool {
        math_arity(name, 0).is_some() || name == "[[math.finish]]"
    }

    pub(super) fn call_math_builtin(
        &mut self,
        name: &str,
        mut args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[math.finish]]" {
            let [JsValue::String(method), JsValue::Object(id)] = args.as_slice() else {
                return Err(JsError::Internal("Math conversion result is malformed".into()).into());
            };
            let name = String::from_utf16(method)
                .map_err(|_| JsError::Internal("Math method name is invalid".into()))?;
            let object = self.get_object(*id)?;
            let ObjectKind::Array(length) = object.kind else {
                return Err(JsError::Internal("Math conversion storage is invalid".into()).into());
            };
            let length = length as usize;
            if math_arity(&name, length) != Some(length)
                || object.prototype.is_some()
                || object.properties.len() != length + 1
            {
                return Err(JsError::Internal("Math conversion storage has changed".into()).into());
            }
            self.charge(length as u64)?;
            self.charge_bytes(length.saturating_mul(std::mem::size_of::<JsValue>()))?;
            let mut numbers = Vec::new();
            numbers
                .try_reserve_exact(length)
                .map_err(|_| JsError::Resource("Math result storage allocation failed".into()))?;
            for (index, property) in self.get_object(*id)?.properties.iter().skip(1).enumerate() {
                if property_index(&property.key) != Some(index as u32)
                    || property.accessor
                    || !matches!(property.value, JsValue::Number(_))
                {
                    return Err(JsError::Internal("Math argument was not converted".into()).into());
                }
                numbers.push(property.value.clone());
            }
            return self.math(&name, &numbers).map(InvocationResult::Value);
        }
        let count = math_arity(name, args.len())
            .ok_or_else(|| JsError::Internal("unknown Math conversion method".into()))?;
        // random has no numeric argument conversions at all. In particular,
        // ignored Symbols and throwing conversion hooks must remain untouched.
        if count == 0 {
            return self.math(name, &[]).map(InvocationResult::Value);
        }
        args.truncate(count);
        if args.len() < count {
            self.charge_bytes((count - args.len()) * std::mem::size_of::<JsValue>())?;
            args.resize(count, JsValue::Undefined);
        }
        self.charge(count as u64)?;
        if args.iter().all(|value| !is_object(value)) {
            // Normalize every consumed argument before checking for NaN. This
            // makes Math.min/max(NaN, Symbol()) throw as the specification says.
            for value in &mut args {
                *value = JsValue::Number(self.number_value(value)?);
            }
            return self.math(name, &args).map(InvocationResult::Value);
        }
        self.charge_bytes(count.saturating_mul(std::mem::size_of::<Option<JsValue>>()))?;
        let values = self.content_array(args.into_iter().map(Some).collect())?;
        let JsValue::Object(id) = values else {
            unreachable!()
        };
        self.get_object_mut(id)?.prototype = None;
        let helper = self.math_coercion_helper()?;
        let finish = self.builtin("[[math.finish]]")?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                JsValue::string(name),
                values,
                JsValue::Number(count as f64),
                finish,
            ],
            destination,
            false,
            host,
        )
    }

    fn math_coercion_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[MathToNumbers]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        use JsInstruction as I;
        self.save_helper(
            name.into(),
            vec![
                "method".into(),
                "values".into(),
                "length".into(),
                "finish".into(),
            ],
            vec![
                I::GetName {
                    dst: 0,
                    name: "method".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "values".into(),
                },
                I::GetName {
                    dst: 2,
                    name: "length".into(),
                },
                I::GetName {
                    dst: 3,
                    name: "finish".into(),
                },
                I::Constant {
                    dst: 4,
                    value: JsConstant::Number(0.0),
                },
                I::Constant {
                    dst: 5,
                    value: JsConstant::Undefined,
                },
                I::Constant {
                    dst: 8,
                    value: JsConstant::Number(1.0),
                },
                I::Binary {
                    dst: 6,
                    op: JsBinaryOp::Less,
                    left: 4,
                    right: 2,
                },
                I::JumpIfFalse {
                    condition: 6,
                    target: 14,
                },
                I::GetProperty {
                    dst: 7,
                    object: 1,
                    key: 4,
                },
                // UnaryPlus invokes the private ToPrimitive(number) continuation
                // for objects; it does not consult global Number or Math.
                I::Unary {
                    dst: 7,
                    op: JsUnaryOp::Plus,
                    value: 7,
                },
                I::SetProperty {
                    object: 1,
                    key: 4,
                    value: 7,
                },
                I::Binary {
                    dst: 4,
                    op: JsBinaryOp::Add,
                    left: 4,
                    right: 8,
                },
                I::Jump { target: 7 },
                I::Call {
                    dst: 7,
                    callee: 3,
                    this: 5,
                    args: vec![0, 1],
                },
                I::Return { value: 7 },
            ],
            9,
        )
    }
}

fn math_arity(name: &str, arguments: usize) -> Option<usize> {
    match name {
        "Math.random" => Some(0),
        "Math.min" | "Math.max" | "Math.hypot" => Some(arguments),
        "Math.pow" | "Math.atan2" | "Math.imul" => Some(2),
        "Math.abs" | "Math.floor" | "Math.ceil" | "Math.round" | "Math.trunc" | "Math.sqrt"
        | "Math.sin" | "Math.cos" | "Math.tan" | "Math.asin" | "Math.acos" | "Math.atan"
        | "Math.exp" | "Math.log" | "Math.log10" | "Math.sign" | "Math.acosh" | "Math.asinh"
        | "Math.atanh" | "Math.cbrt" | "Math.clz32" | "Math.cosh" | "Math.expm1"
        | "Math.f16round" | "Math.fround" | "Math.log1p" | "Math.log2" | "Math.sinh"
        | "Math.tanh" => Some(1),
        _ => None,
    }
}
