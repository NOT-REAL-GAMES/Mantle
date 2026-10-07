//! Date setters preserve their original [[DateValue]] while ToNumber executes
//! ordinary, yielding guest code. ECMA-262 edition 16, 21.4.4.20–34 and B.2.3.2.
use super::*;

const SETTERS: [(&str, usize); 16] = [
    ("setYear", 1),
    ("setTime", 1),
    ("setFullYear", 3),
    ("setUTCFullYear", 3),
    ("setMonth", 2),
    ("setUTCMonth", 2),
    ("setDate", 1),
    ("setUTCDate", 1),
    ("setHours", 4),
    ("setUTCHours", 4),
    ("setMinutes", 3),
    ("setUTCMinutes", 3),
    ("setSeconds", 2),
    ("setUTCSeconds", 2),
    ("setMilliseconds", 1),
    ("setUTCMilliseconds", 1),
];

impl JsRuntime {
    pub(super) fn is_date_setter_builtin(name: &str) -> bool {
        matches!(name, "[[date.prepare]]" | "[[date.apply]]")
            || name
                .strip_prefix("Date.prototype.")
                .is_some_and(|field| SETTERS.iter().any(|(candidate, _)| *candidate == field))
    }

    pub(super) fn call_date_setter_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if let Some(field) = name.strip_prefix("Date.prototype.") {
            // RequireInternalSlot happens before touching even the first arg.
            let JsValue::Object(id) = this else {
                return Err(JsException::type_error("Date method receiver").into());
            };
            let ObjectKind::Date(original) = self.get_object(id)?.kind else {
                return Err(JsException::type_error("Date method receiver").into());
            };
            let index = SETTERS
                .iter()
                .position(|(name, _)| *name == field)
                .ok_or_else(|| JsError::Internal("unknown Date setter".into()))?;
            let count = args.len().min(SETTERS[index].1).max(1);
            let helper = self.date_setter_helper(count)?;
            let prepare = self.builtin("[[date.prepare]]")?;
            let apply = self.builtin("[[date.apply]]")?;
            // setTime only checks the brand; it does not use the old DateValue.
            // setUTCFullYear replaces captured NaN with +0 before conversion.
            let snapshot = if field == "setTime" || (field == "setUTCFullYear" && original.is_nan())
            {
                0.0
            } else {
                original
            };
            let mut parameters = vec![
                this,
                JsValue::Number(snapshot),
                JsValue::Number(index as f64),
                prepare,
                apply,
            ];
            parameters.extend(
                (0..count).map(|index| args.get(index).cloned().unwrap_or(JsValue::Undefined)),
            );
            return self.invoke(
                helper,
                JsValue::Undefined,
                parameters,
                destination,
                false,
                host,
            );
        }
        // These private callbacks only receive verified helper registers, not
        // guest-selected property names or scratch storage on an exposed object.
        let Some(JsValue::Number(index)) = args.first() else {
            return Err(JsError::Internal("Date setter method missing".into()).into());
        };
        let Some(&(field, _)) = SETTERS.get(*index as usize) else {
            return Err(JsError::Internal("Date setter method invalid".into()).into());
        };
        let Some(JsValue::Number(snapshot)) = args.get(1) else {
            return Err(JsError::Internal("Date setter snapshot missing".into()).into());
        };
        let result = match name {
            "[[date.prepare]]" => {
                // This conversion belongs between year and optional arguments.
                // Other setters apply LocalTime only after all consumed args.
                if field == "setFullYear" {
                    super::super::date::full_year_base(*snapshot)?
                } else {
                    *snapshot
                }
            }
            "[[date.apply]]" => {
                let Some(JsValue::Object(id)) = args.get(2) else {
                    return Err(JsError::Internal("Date setter receiver missing".into()).into());
                };
                // Invalid-date ordinary setters return without assigning. A
                // valueOf may have repaired the receiver; preserve that mutation.
                if snapshot.is_nan()
                    && !matches!(
                        field,
                        "setYear" | "setFullYear" | "setUTCFullYear" | "setTime"
                    )
                {
                    return Ok(InvocationResult::Value(JsValue::Number(f64::NAN)));
                }
                let mut numbers = [0.0; 4];
                let values = &args[3..];
                if values.is_empty() || values.len() > numbers.len() {
                    return Err(JsError::Internal("Date setter arity invalid".into()).into());
                }
                for (target, value) in numbers.iter_mut().zip(values) {
                    let JsValue::Number(number) = value else {
                        return Err(JsError::Internal(
                            "Date setter argument was not converted".into(),
                        )
                        .into());
                    };
                    *target = *number;
                }
                let numbers = &numbers[..values.len()];
                let value = if field == "setFullYear" {
                    super::super::date::set_full_year_prepared(*snapshot, numbers)?
                } else {
                    super::super::date::set(*snapshot, field, numbers)?
                };
                self.get_object_mut(*id)?.kind = ObjectKind::Date(value);
                value
            }
            _ => return Err(JsError::Internal("unknown Date setter helper".into()).into()),
        };
        Ok(InvocationResult::Value(JsValue::Number(result)))
    }

    fn date_setter_helper(&mut self, count: usize) -> Result<JsValue, JsError> {
        let name = format!("[[DateSetter:{count}]]");
        if let Some(value) = self.cached_helper(&name) {
            return Ok(value);
        }
        use JsInstruction as I;
        let mut params: Vec<String> = ["receiver", "snapshot", "method", "prepare", "apply"]
            .map(str::to_owned)
            .into();
        params.extend((0..count).map(|index| format!("argument{index}")));
        let mut code: Vec<_> = params
            .iter()
            .enumerate()
            .map(|(index, name)| I::GetName {
                dst: index as u16,
                name: name.clone(),
            })
            .collect();
        code.push(I::Constant {
            dst: 9,
            value: JsConstant::Undefined,
        });
        // Unary Plus is intrinsic ToNumber: objects suspend through the existing
        // ToPrimitive(number) helper; it never reads mutable global Number.
        code.push(I::Unary {
            dst: 5,
            op: JsUnaryOp::Plus,
            value: 5,
        });
        code.push(I::Call {
            dst: 1,
            callee: 3,
            this: 9,
            args: vec![2, 1],
        });
        for index in 1..count {
            let register = 5 + index as u16;
            code.push(I::Unary {
                dst: register,
                op: JsUnaryOp::Plus,
                value: register,
            });
        }
        let mut arguments = vec![2, 1, 0];
        arguments.extend((0..count).map(|index| 5 + index as u16));
        code.push(I::Call {
            dst: 10,
            callee: 4,
            this: 9,
            args: arguments,
        });
        code.push(I::Return { value: 10 });
        self.save_helper(name, params, code, 11)
    }
}
