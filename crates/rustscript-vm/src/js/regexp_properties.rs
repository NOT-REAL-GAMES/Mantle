//! ES2025 RegExp slot accessors and generic, resumable flags/toString methods.
//! Matcher source stays unescaped internally; presentation never changes it.
use super::*;
use JsConstant as C;
use JsInstruction as I;

const FLAG_PROPERTIES: [(&str, u16); 8] = [
    ("hasIndices", 100),
    ("global", 103),
    ("ignoreCase", 105),
    ("multiline", 109),
    ("dotAll", 115),
    ("unicode", 117),
    ("unicodeSets", 118),
    ("sticky", 121),
];
const ACCESSORS: [(&str, &str); 10] = [
    ("source", "RegExp.prototype.get source"),
    ("flags", "RegExp.prototype.get flags"),
    ("global", "RegExp.prototype.get global"),
    ("ignoreCase", "RegExp.prototype.get ignoreCase"),
    ("multiline", "RegExp.prototype.get multiline"),
    ("sticky", "RegExp.prototype.get sticky"),
    ("dotAll", "RegExp.prototype.get dotAll"),
    ("hasIndices", "RegExp.prototype.get hasIndices"),
    ("unicode", "RegExp.prototype.get unicode"),
    ("unicodeSets", "RegExp.prototype.get unicodeSets"),
];
fn storage_error() -> JsError {
    JsError::Resource("regular expression presentation storage exhausted".into())
}

impl JsRuntime {
    pub(super) fn initialize_regexp_properties(&mut self) -> Result<(), JsError> {
        for (name, builtin) in ACCESSORS {
            let getter = self.builtin(builtin)?;
            self.define_accessor(self.regex_prototype, key(name), Some(getter), None)?;
            let property = self
                .get_object_mut(self.regex_prototype)?
                .properties
                .iter_mut()
                .find(|property| property.key == key(name))
                .ok_or_else(|| JsError::Internal("RegExp accessor installation failed".into()))?;
            property.enumerable = false;
            property.configurable = true;
        }
        Ok(())
    }
    pub(super) fn call_regexp_property(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[regexp.toStringJoin]]" {
            let (Some(JsValue::String(source)), Some(JsValue::String(flags))) =
                (args.first(), args.get(1))
            else {
                return Err(JsError::Verification(
                    "RegExp formatting requires normalized strings".into(),
                )
                .into());
            };
            let count = source
                .len()
                .checked_add(flags.len())
                .and_then(|len| len.checked_add(2))
                .ok_or_else(storage_error)?;
            self.charge_category(count as u64, ChargeKind::String)?;
            let mut output = self.regexp_presentation_buffer(count)?;
            output.push(47);
            output.extend_from_slice(source);
            output.push(47);
            output.extend_from_slice(flags);
            return Ok(InvocationResult::Value(JsValue::utf16(output)));
        }
        if name == "RegExp.prototype.get flags" || name == "RegExp.prototype.toString" {
            if !is_object(&this) {
                return Err(JsException::type_error(
                    "RegExp generic property requires an object receiver",
                )
                .into());
            }
            let helper = if name == "RegExp.prototype.get flags" {
                self.regexp_flags_helper()?
            } else {
                self.regexp_to_string_helper()?
            };
            let values = if name == "RegExp.prototype.get flags" {
                vec![this]
            } else {
                let finish = self.regexp_to_string_intrinsic()?;
                vec![this, finish]
            };
            return self.invoke(helper, JsValue::Undefined, values, destination, false, host);
        }
        let JsValue::Object(id) = this else {
            return Err(JsException::type_error("RegExp internal-slot receiver required").into());
        };
        if id == self.regex_prototype {
            return Ok(InvocationResult::Value(
                if name == "RegExp.prototype.get source" {
                    JsValue::string("(?:)")
                } else {
                    JsValue::Undefined
                },
            ));
        }
        let ObjectKind::RegExp(regex) = &self.get_object(id)?.kind else {
            return Err(JsException::type_error("RegExp internal-slot receiver required").into());
        };
        if name == "RegExp.prototype.get source" {
            let units = regex.source.len();
            // Both passes inspect each code unit, without cloning the matcher.
            self.charge_category(
                (units as u64).saturating_mul(2).saturating_add(1),
                ChargeKind::Regex,
            )?;
            let ObjectKind::RegExp(regex) = &self.get_object(id)?.kind else {
                unreachable!()
            };
            let mut count = 0usize;
            walk_display_source(&regex.source, |_| {
                count += 1;
            });
            self.charge_category(count as u64, ChargeKind::String)?;
            let mut output = self.regexp_presentation_buffer(count)?;
            let ObjectKind::RegExp(regex) = &self.get_object(id)?.kind else {
                unreachable!()
            };
            walk_display_source(&regex.source, |unit| output.push(unit));
            return Ok(InvocationResult::Value(JsValue::utf16(output)));
        }
        let flag = match name {
            "RegExp.prototype.get global" => regex.global,
            "RegExp.prototype.get ignoreCase" => regex.ignore_case,
            "RegExp.prototype.get multiline" => regex.multiline,
            "RegExp.prototype.get sticky" => regex.sticky,
            "RegExp.prototype.get dotAll" => regex.dot_all(),
            // These modes remain rejected by Regex::new. Their real accessors
            // expose the admitted instance's slots; installing them adds no dialect.
            "RegExp.prototype.get hasIndices"
            | "RegExp.prototype.get unicode"
            | "RegExp.prototype.get unicodeSets" => false,
            _ => return Err(JsError::Verification("unknown RegExp slot accessor".into()).into()),
        };
        Ok(InvocationResult::Value(JsValue::Boolean(flag)))
    }
    fn regexp_presentation_buffer(&mut self, count: usize) -> Result<Vec<u16>, JsError> {
        // Vec and eventual immutable Arc may overlap during conversion. Admit
        // both buffers and the Arc header before allocating either payload.
        let bytes = count
            .checked_mul(4)
            .and_then(|n| n.checked_add(2 * std::mem::size_of::<usize>()))
            .ok_or_else(storage_error)?;
        self.charge_bytes(bytes)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(count)
            .map_err(|_| storage_error())?;
        let extra = output
            .capacity()
            .checked_sub(count)
            .and_then(|n| n.checked_mul(2))
            .ok_or_else(storage_error)?;
        self.charge_bytes(extra)?;
        Ok(output)
    }
    fn regexp_to_string_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.regexp_to_string_join != 0 {
            return Ok(JsValue::Object(self.regexp_to_string_join));
        }
        let value = self.builtin("[[regexp.toStringJoin]]")?;
        let JsValue::Object(id) = value else {
            return Err(JsError::Internal(
                "RegExp formatter is not a function".into(),
            ));
        };
        self.regexp_to_string_join = id;
        Ok(value)
    }
    fn regexp_flags_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[RegExpFlags]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut code = vec![
            I::GetName {
                dst: 0,
                name: "target".into(),
            },
            I::Constant {
                dst: 1,
                value: C::String(Vec::new().into()),
            },
        ];
        for (property, flag) in FLAG_PROPERTIES {
            let at = code.len();
            code.extend([
                I::Constant {
                    dst: 2,
                    value: C::String(key(property).into()),
                },
                I::GetProperty {
                    dst: 3,
                    object: 0,
                    key: 2,
                },
                I::JumpIfFalse {
                    condition: 3,
                    target: at + 5,
                },
                I::Constant {
                    dst: 4,
                    value: C::String(vec![flag].into()),
                },
                I::Binary {
                    dst: 1,
                    op: JsBinaryOp::Add,
                    left: 1,
                    right: 4,
                },
            ]);
        }
        code.push(I::Return { value: 1 });
        self.save_helper(name.into(), vec!["target".into()], code, 5)
    }
    fn regexp_to_string_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[RegExpToString]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        self.save_helper(
            name.into(),
            vec!["target".into(), "finish".into()],
            vec![
                I::GetName {
                    dst: 0,
                    name: "target".into(),
                },
                I::GetName {
                    dst: 1,
                    name: "finish".into(),
                },
                I::Constant {
                    dst: 2,
                    value: C::Undefined,
                },
                I::Constant {
                    dst: 3,
                    value: C::String(key("source").into()),
                },
                I::Constant {
                    dst: 4,
                    value: C::String(key("flags").into()),
                },
                I::GetProperty {
                    dst: 5,
                    object: 0,
                    key: 3,
                },
                I::ToString { dst: 5, value: 5 },
                I::GetProperty {
                    dst: 6,
                    object: 0,
                    key: 4,
                },
                I::ToString { dst: 6, value: 6 },
                I::Call {
                    dst: 7,
                    callee: 1,
                    this: 2,
                    args: vec![5, 6],
                },
                I::Return { value: 7 },
            ],
            8,
        )
    }
}

/// EscapeRegExpPattern for the already-admitted non-Unicode dialect. Delay a
/// backslash until its next unit so escaped literal line terminators can use a
/// single valid escape, rather than retaining a raw line break or doubling it.
fn walk_display_source(source: &[u16], mut emit: impl FnMut(u16)) {
    if source.is_empty() {
        for unit in [40, 63, 58, 41] {
            emit(unit);
        }
        return;
    }
    let mut escaped = false;
    let mut class = false;
    for &unit in source {
        if matches!(unit, 10 | 13 | 0x2028 | 0x2029) {
            emit(92);
            match unit {
                10 => emit(110),
                13 => emit(114),
                0x2028 | 0x2029 => {
                    for digit in [117, 50, 48, 50, if unit == 0x2028 { 56 } else { 57 }] {
                        emit(digit);
                    }
                }
                _ => unreachable!(),
            }
            escaped = false;
            continue;
        }
        if escaped {
            emit(92);
            emit(unit);
            escaped = false;
            continue;
        }
        match unit {
            92 => {
                escaped = true;
                continue;
            }
            91 => class = true,
            93 => class = false,
            47 if !class => emit(92),
            _ => {}
        }
        emit(unit);
    }
    if escaped {
        emit(92);
    }
}

#[cfg(test)]
#[path = "regexp_properties_tests.rs"]
mod tests;
