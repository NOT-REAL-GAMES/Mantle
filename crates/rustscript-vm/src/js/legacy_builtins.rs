//! Web legacy intrinsics, shared by ES5 Annex B and ECMAScript 2025.
//! https://262.ecma-international.org/16.0/#sec-escape-string
//! https://262.ecma-international.org/16.0/#sec-unescape-string
//! https://262.ecma-international.org/16.0/#sec-date.prototype.togmtstring
//! String coercion runs in guest VM frames; bounded UTF-16 chunks never call
//! guest code and retain no shared invocation state.
use super::*;

#[derive(Clone, Debug)]
pub(super) struct StringTransform {
    input: Arc<[u16]>,
    output: Vec<u16>,
    position: usize,
    escape: bool,
}
impl StringTransform {
    pub(super) fn heap_bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.input.len() * 2 + self.output.capacity() * 2
    }
    fn append(&mut self, vm: &mut JsRuntime, units: &[u16]) -> Result<(), Fault> {
        let required = self
            .output
            .len()
            .checked_add(units.len())
            .ok_or_else(|| JsError::Resource("legacy string capacity exhausted".into()))?;
        if required > self.output.capacity() {
            let capacity = self
                .output
                .capacity()
                .checked_mul(2)
                .ok_or_else(|| JsError::Resource("legacy string capacity exhausted".into()))?
                .max(64)
                .max(required);
            let bytes = (capacity - self.output.capacity())
                .checked_mul(2)
                .ok_or_else(|| JsError::Resource("legacy string capacity exhausted".into()))?;
            vm.charge_bytes(bytes)?;
            self.output
                .try_reserve_exact(capacity - self.output.len())
                .map_err(|_| JsError::Resource("legacy string allocation failed".into()))?;
            if self.output.capacity() > capacity {
                vm.charge_bytes((self.output.capacity() - capacity) * 2)?;
            }
        }
        self.output.extend_from_slice(units);
        Ok(())
    }
    fn step(&mut self, vm: &mut JsRuntime) -> Result<bool, Fault> {
        // At most 128 input positions, plus the final at-most-six-unit escape.
        let end = self.position.saturating_add(128).min(self.input.len());
        while self.position < end {
            let unit = self.input[self.position];
            if self.escape {
                let mut encoded = [0u16; 6];
                let count = if safe(unit) {
                    encoded[0] = unit;
                    1
                } else {
                    encoded[0] = 37;
                    let (offset, digits) = if unit <= 255 {
                        (1, 2)
                    } else {
                        encoded[1] = 117;
                        (2, 4)
                    };
                    for i in 0..digits {
                        let digit = (unit >> (4 * (digits - i - 1))) & 15;
                        encoded[offset + i] = if digit < 10 { 48 + digit } else { 55 + digit };
                    }
                    offset + digits
                };
                vm.charge_category(1 + count as u64, ChargeKind::String)?;
                self.append(vm, &encoded[..count])?;
                self.position += 1;
            } else {
                let tail = &self.input[self.position..];
                let decoded = if unit == 37 {
                    if tail.get(1) == Some(&117) {
                        tail.get(2..6).and_then(hex).map(|value| (value, 6))
                    } else {
                        None
                    }
                    .or_else(|| tail.get(1..3).and_then(hex).map(|value| (value, 3)))
                } else {
                    None
                };
                let (value, consumed) = decoded.unwrap_or((unit, 1));
                vm.charge_category(consumed as u64 + 1, ChargeKind::String)?;
                self.append(vm, &[value])?;
                self.position += consumed;
            }
        }
        Ok(self.position == self.input.len())
    }
}
fn safe(unit: u16) -> bool {
    matches!(unit, 48..=57 | 65..=90 | 97..=122 | 64 | 42 | 95 | 43 | 45 | 46 | 47)
}
fn hex(units: &[u16]) -> Option<u16> {
    units.iter().try_fold(0u16, |value, unit| {
        let digit = match unit {
            48..=57 => unit - 48,
            65..=70 => unit - 55,
            97..=102 => unit - 87,
            _ => return None,
        };
        Some((value << 4) | digit)
    })
}

impl JsRuntime {
    pub(super) fn install_legacy_builtins(&mut self) -> Result<(), JsError> {
        for name in ["escape", "unescape"] {
            let function = self.builtin(name)?;
            self.define_global(name, function);
        }
        let utc = self.builtin("Date.prototype.toUTCString")?;
        self.hidden(self.date_prototype, "toUTCString", utc.clone())?;
        self.hidden(self.date_prototype, "toGMTString", utc)?;
        // Annex B: trimLeft and trimRight are the trimStart and trimEnd
        // function objects themselves, not copies.
        for (alias, name) in [("trimLeft", "trimStart"), ("trimRight", "trimEnd")] {
            let function = self
                .descriptor(self.string_prototype, &pkey(name))?
                .ok_or_else(|| JsError::Verification("missing String trim intrinsic".into()))?
                .value;
            self.hidden(self.string_prototype, alias, function)?;
        }
        Ok(())
    }
    pub(super) fn is_legacy_builtin(name: &str) -> bool {
        matches!(
            name,
            "escape"
                | "unescape"
                | "Date.prototype.toUTCString"
                | "[[legacy.escapeInit]]"
                | "[[legacy.unescapeInit]]"
                | "[[legacy.step]]"
                | "[[legacy.finish]]"
        )
    }
    pub(super) fn call_legacy_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let input = args.first().cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "Date.prototype.toUTCString" => {
                let JsValue::Object(id) = this else {
                    return Err(JsException::type_error("Date receiver required").into());
                };
                let ObjectKind::Date(value) = self.get_object(id)?.kind else {
                    return Err(JsException::type_error("Date receiver required").into());
                };
                let text = super::super::date::utc(value);
                self.charge_bytes(text.len() * 2)?;
                JsValue::string(text)
            }
            "[[legacy.escapeInit]]" | "[[legacy.unescapeInit]]" => {
                let input = self.coerce_units(&input)?;
                self.object(
                    ObjectKind::LegacyString(Box::new(StringTransform {
                        input,
                        output: vec![],
                        position: 0,
                        escape: name == "[[legacy.escapeInit]]",
                    })),
                    None,
                )?
            }
            "[[legacy.step]]" => {
                let JsValue::Object(id) = input else {
                    return Err(JsError::Internal("legacy string state missing".into()).into());
                };
                let kind =
                    std::mem::replace(&mut self.get_object_mut(id)?.kind, ObjectKind::Ordinary);
                let ObjectKind::LegacyString(mut state) = kind else {
                    return Err(JsError::Internal("invalid legacy string state".into()).into());
                };
                let result = state.step(self);
                self.get_object_mut(id)?.kind = ObjectKind::LegacyString(state);
                JsValue::Boolean(result?)
            }
            "[[legacy.finish]]" => {
                let JsValue::Object(id) = input else {
                    return Err(JsError::Internal("legacy string state missing".into()).into());
                };
                let ObjectKind::LegacyString(state) = &mut self.get_object_mut(id)?.kind else {
                    return Err(JsError::Internal("invalid legacy string state".into()).into());
                };
                if state.position != state.input.len() {
                    return Err(
                        JsError::Internal("unfinished legacy string transform".into()).into(),
                    );
                }
                state.input = Arc::from([]);
                JsValue::utf16(std::mem::take(&mut state.output))
            }
            "escape" | "unescape" => {
                let helper = self.legacy_string_helper()?;
                let converter = self.primitive_function()?;
                let init = self.builtin(if name == "escape" {
                    "[[legacy.escapeInit]]"
                } else {
                    "[[legacy.unescapeInit]]"
                })?;
                let step = self.builtin("[[legacy.step]]")?;
                let finish = self.builtin("[[legacy.finish]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![input, converter, init, step, finish],
                    destination,
                    false,
                    host,
                );
            }
            _ => return Err(JsError::Internal("unknown legacy builtin".into()).into()),
        };
        Ok(InvocationResult::Value(value))
    }
    fn legacy_string_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[LegacyStringTransform]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        use JsInstruction as I;
        let mut code = vec![];
        for (i, name) in ["input", "converter", "init", "step", "finish"]
            .iter()
            .enumerate()
        {
            code.push(I::GetName {
                dst: i as u16,
                name: (*name).into(),
            });
        }
        code.extend([
            I::Constant {
                dst: 5,
                value: JsConstant::Undefined,
            },
            I::Constant {
                dst: 6,
                value: JsConstant::String(key("string").into()),
            },
            I::Call {
                dst: 0,
                callee: 1,
                this: 5,
                args: vec![0, 6],
            },
            I::Call {
                dst: 0,
                callee: 2,
                this: 5,
                args: vec![0],
            },
        ]);
        let next = code.len();
        code.extend([
            I::Call {
                dst: 7,
                callee: 3,
                this: 5,
                args: vec![0],
            },
            I::JumpIfFalse {
                condition: 7,
                target: next,
            },
            I::Call {
                dst: 0,
                callee: 4,
                this: 5,
                args: vec![0],
            },
            I::Return { value: 0 },
        ]);
        self.save_helper(
            name.into(),
            ["input", "converter", "init", "step", "finish"]
                .map(str::to_owned)
                .into(),
            code,
            8,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_utf16_units_roundtrip_in_bounded_chunks() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let original: Arc<[u16]> = (0u16..=u16::MAX).collect::<Vec<_>>().into();
        let mut escaped = StringTransform {
            input: original.clone(),
            output: vec![],
            position: 0,
            escape: true,
        };
        vm.charge_bytes(escaped.heap_bytes()).unwrap();
        loop {
            let before = escaped.position;
            let done = escaped.step(&mut vm).unwrap();
            assert!(escaped.position - before <= 128);
            if done {
                break;
            }
        }
        let mut decoded = StringTransform {
            input: escaped.output.into(),
            output: vec![],
            position: 0,
            escape: false,
        };
        vm.charge_bytes(decoded.heap_bytes()).unwrap();
        loop {
            let before = decoded.position;
            let done = decoded.step(&mut vm).unwrap();
            assert!(decoded.position - before <= 133);
            if done {
                break;
            }
        }
        assert_eq!(decoded.output, original.as_ref());
    }
    #[test]
    fn spare_capacity_is_admitted_before_legacy_string_growth() {
        let mut vm = JsRuntime::new(JsLimits::default());
        let mut state = StringTransform {
            input: Arc::from([]),
            output: vec![],
            position: 0,
            escape: true,
        };
        state.append(&mut vm, &[32; 128]).unwrap();
        vm.limits.heap_bytes = vm.stats.owned_heap_bytes + 255;
        assert!(matches!(
            state.append(&mut vm, &[32]),
            Err(Fault::Fatal(JsError::Resource(_)))
        ));
        assert_eq!(state.output.capacity(), 128);
        assert_eq!(state.output.len(), 128);
    }
}
