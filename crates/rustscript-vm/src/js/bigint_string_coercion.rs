//! Yielding string normalization for existing generic String/RegExp operations.
//! Conversion runs in ordinary VM frames; terminals receive only normalized
//! strings. No public global or mutable prototype method supplies an intrinsic.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Receiver,
    Index,
    Range,
    Search,
    Compare,
    Normalize,
    Input,
    Exec,
    Test,
    Concat,
}
impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Receiver => "[[StringNormalize.receiver]]",
            Self::Index => "[[StringNormalize.index]]",
            Self::Range => "[[StringNormalize.range]]",
            Self::Search => "[[StringNormalize.search]]",
            Self::Compare => "[[StringNormalize.compare]]",
            Self::Normalize => "[[StringNormalize.normalize]]",
            Self::Input => "[[StringNormalize.input]]",
            Self::Exec => "[[StringNormalize.exec]]",
            Self::Test => "[[StringNormalize.test]]",
            Self::Concat => "[[StringNormalize.concat]]",
        }
    }
}
fn mode(name: &str) -> Option<Mode> {
    Some(match name {
        "String.prototype.charAt"
        | "String.prototype.charCodeAt"
        | "String.prototype.codePointAt"
        | "String.prototype.repeat"
        | "String.prototype.at" => Mode::Index,
        "String.prototype.slice" | "String.prototype.substring" | "String.prototype.substr" => {
            Mode::Range
        }
        "String.prototype.indexOf"
        | "String.prototype.lastIndexOf"
        | "String.prototype.includes"
        | "String.prototype.startsWith"
        | "String.prototype.endsWith" => Mode::Search,
        "String.prototype.localeCompare" => Mode::Compare,
        "String.prototype.normalize" => Mode::Normalize,
        "String.prototype.toLowerCase"
        | "String.prototype.toUpperCase"
        | "String.prototype.toLocaleLowerCase"
        | "String.prototype.toLocaleUpperCase"
        | "String.prototype.isWellFormed"
        | "String.prototype.toWellFormed"
        | "String.prototype.trim"
        | "String.prototype.trimStart"
        | "String.prototype.trimEnd" => Mode::Receiver,
        "String.prototype.concat" => Mode::Concat,
        "RegExp.prototype.exec" => Mode::Exec,
        "RegExp.prototype.test" => Mode::Test,
        "encodeURI" | "decodeURI" | "encodeURIComponent" | "decodeURIComponent" | "escape"
        | "unescape" | "Date.parse" => Mode::Input,
        _ => return None,
    })
}
fn invalid() -> JsError {
    JsError::Verification("invalid string normalization continuation".into())
}
fn index(value: &JsValue) -> Result<usize, JsError> {
    if let JsValue::Number(n) = value
        && n.is_finite()
        && *n >= 0.0
        && n.fract() == 0.0
        && *n < usize::MAX as f64
    {
        return Ok(*n as usize);
    }
    Err(invalid())
}

impl JsRuntime {
    /// Normalized recursive calls bypass this entry. Branded String valueOf and
    /// toString intentionally never enter: they must reject BigInt receivers.
    pub(super) fn needs_bigint_string_coercion(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
    ) -> Result<bool, JsError> {
        if name == "[[string.coerce]]" {
            return Ok(true);
        }
        let undefined = JsValue::Undefined;
        let a = args.first().unwrap_or(&undefined);
        let b = args.get(1).unwrap_or(&undefined);
        Ok(match mode(name) {
            Some(Mode::Exec) => !matches!(a, JsValue::String(_)),
            Some(Mode::Test) => {
                !matches!(a, JsValue::String(_)) || !self.string_intrinsic_exec(this)?
            }
            Some(Mode::Concat) => true,
            Some(Mode::Input) => !matches!(a, JsValue::String(_)),
            Some(Mode::Receiver) => !matches!(this, JsValue::String(_)),
            Some(Mode::Index) => !matches!(this, JsValue::String(_)) || is_object(a),
            Some(Mode::Range) => {
                !matches!(this, JsValue::String(_)) || is_object(a) || is_object(b)
            }
            Some(Mode::Compare) => {
                !matches!(this, JsValue::String(_)) || !matches!(a, JsValue::String(_))
            }
            Some(Mode::Normalize) => {
                !matches!(this, JsValue::String(_))
                    || !matches!(a, JsValue::String(_) | JsValue::Undefined)
            }
            Some(Mode::Search) => {
                !matches!(this, JsValue::String(_))
                    || !matches!(a, JsValue::String(_))
                    || is_object(b)
            }
            None => false,
        })
    }

    // RegExpExec's Get can be discharged without a helper only by proving the
    // current descriptor is the exact intrinsic data method. No user code runs,
    // no descriptor/value is copied, and nothing is cached across a callback.
    fn string_intrinsic_exec(&mut self, this: &JsValue) -> Result<bool, JsError> {
        let JsValue::Object(id) = this else {
            return Ok(false);
        };
        if !matches!(self.get_object(*id)?.kind, ObjectKind::RegExp(_)) {
            return Ok(false);
        }
        let mut current = Some(*id);
        for _ in 0..128 {
            let Some(id) = current else {
                return Ok(false);
            };
            self.charge(self.get_object(id)?.properties.len() as u64 + 1)?;
            let work = self.get_object(id)?.properties.iter().fold(1u64, |n, p| {
                n.saturating_add(match &p.key {
                    Key::String(text) if text.len() == 4 => 5,
                    _ => 1,
                })
            });
            self.charge(work)?;
            let object = self.get_object(id)?;
            if let Some(property) = object.properties.iter().find(
                |p| matches!(&p.key, Key::String(text) if text.as_slice() == [101,120,101,99]),
            ) {
                if property.accessor {
                    return Ok(false);
                }
                return Ok(
                    matches!(&property.value, JsValue::Object(method) if self.get_object(*method).is_ok_and(|object| matches!(&object.kind, ObjectKind::Builtin(name) if name == "RegExp.prototype.exec"))),
                );
            }
            current = object.prototype;
        }
        Ok(false)
    }

    pub(super) fn call_bigint_string_coercion(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == "[[string.coerce]]" {
            return self.string_normalization_terminal(args, host);
        }
        let mode = mode(name).ok_or_else(invalid)?;
        if mode == Mode::Exec {
            self.string_regex_receiver(&this)?;
        } else if mode == Mode::Test {
            if !is_object(&this) {
                return Err(
                    JsException::type_error("RegExp test receiver is not an object").into(),
                );
            }
        } else if mode != Mode::Input && matches!(this, JsValue::Null | JsValue::Undefined) {
            return Err(JsException::type_error("string receiver is null or undefined").into());
        }
        let helper = self.string_normalization_helper(mode)?;
        let private = self.builtin("[[string.coerce]]")?;
        if mode == Mode::Concat {
            let count = args.len();
            let text = self.typed_methods_intrinsic()?;
            let list = self.arguments_adopt(args)?;
            let invoked = self.invoke(
                helper,
                JsValue::Undefined,
                vec![
                    this,
                    list.clone(),
                    JsValue::Number(count as f64),
                    text,
                    private,
                ],
                destination,
                false,
                host,
            );
            return self.claim_constructor_list(invoked, list);
        }
        let callee = if matches!(mode, Mode::Exec | Mode::Test) {
            JsValue::Undefined
        } else {
            self.builtin(name)?
        };
        let mut args = args.into_iter();
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                this,
                args.next().unwrap_or(JsValue::Undefined),
                args.next().unwrap_or(JsValue::Undefined),
                callee,
                private,
                JsValue::string(name),
            ],
            destination,
            false,
            host,
        )
    }

    fn string_regex_receiver(&self, value: &JsValue) -> Result<(), Fault> {
        if let JsValue::Object(id) = value
            && matches!(self.get_object(*id)?.kind, ObjectKind::RegExp(_))
        {
            return Ok(());
        }
        Err(JsException::type_error("RegExp receiver required").into())
    }

    fn string_normalization_terminal(
        &mut self,
        args: Vec<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).unwrap_or(&JsValue::Undefined);
        let Some(JsValue::Number(operation)) = args.first() else {
            return Err(invalid().into());
        };
        let value = match *operation as u8 {
            0 => {
                let JsValue::String(name) = arg(3) else {
                    return Err(invalid().into());
                };
                let name = match name.as_ref() {
                    [
                        83,
                        116,
                        114,
                        105,
                        110,
                        103,
                        46,
                        112,
                        114,
                        111,
                        116,
                        111,
                        116,
                        121,
                        112,
                        101,
                        46,
                        115,
                        116,
                        97,
                        114,
                        116,
                        115,
                        87,
                        105,
                        116,
                        104,
                    ] => "String.prototype.startsWith",
                    [
                        83,
                        116,
                        114,
                        105,
                        110,
                        103,
                        46,
                        112,
                        114,
                        111,
                        116,
                        111,
                        116,
                        121,
                        112,
                        101,
                        46,
                        101,
                        110,
                        100,
                        115,
                        87,
                        105,
                        116,
                        104,
                    ] => "String.prototype.endsWith",
                    [
                        83,
                        116,
                        114,
                        105,
                        110,
                        103,
                        46,
                        112,
                        114,
                        111,
                        116,
                        111,
                        116,
                        121,
                        112,
                        101,
                        46,
                        105,
                        110,
                        99,
                        108,
                        117,
                        100,
                        101,
                        115,
                    ] => "String.prototype.includes",
                    _ => return Ok(InvocationResult::Value(JsValue::Undefined)),
                };
                // The receiver string was obtained first. Missing @@match
                // execution remains an explicit capability boundary.
                self.guard_symbol_builtin(name, arg(1), args.get(2..3).ok_or_else(invalid)?, host)?;
                if let JsValue::Object(id) = arg(2)
                    && matches!(self.get_object(*id)?.kind, ObjectKind::RegExp(_))
                {
                    return Err(JsException::type_error(
                        "regular expression is not a string search argument",
                    )
                    .into());
                }
                JsValue::Undefined
            }
            1 => {
                let target = arg(1);
                self.string_regex_receiver(target)?;
                let JsValue::String(text) = arg(2) else {
                    return Err(invalid().into());
                };
                let matched = self.regex_exec(target, text)?;
                if arg(3).is_truthy() {
                    JsValue::Boolean(matched.is_some())
                } else {
                    self.match_array(matched, text, target)?
                }
            }
            2 => {
                let result = arg(1);
                if matches!(result, JsValue::Null) {
                    JsValue::Boolean(false)
                } else if is_object(result) {
                    JsValue::Boolean(true)
                } else {
                    return Err(JsException::type_error(
                        "RegExp exec returned neither an object nor null",
                    )
                    .into());
                }
            }
            3 => {
                let list = arg(1);
                let position = index(args.get(2).ok_or_else(invalid)?)?;
                let value = self.arguments_value_ref(list, position)?;
                let work = if let JsValue::HostFunction(name) = value {
                    name.len() as u64 + 1
                } else {
                    1
                };
                let bytes = value_bytes(value);
                self.charge(work)?;
                self.charge_bytes(bytes)?;
                self.arguments_value_ref(list, position)?.clone()
            }
            4 => {
                let list = arg(1);
                let JsValue::Object(id) = list else {
                    return Err(invalid().into());
                };
                if self
                    .frames
                    .last()
                    .is_none_or(|frame| frame.typed_list != Some(*id))
                {
                    return Err(invalid().into());
                }
                self.arguments_drop(list)?;
                self.frames
                    .last_mut()
                    .expect("validated list owner")
                    .typed_list = None;
                JsValue::Undefined
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }

    fn string_normalization_helper(&mut self, mode: Mode) -> Result<JsValue, JsError> {
        if let Some(helper) = self.cached_helper(mode.name()) {
            return Ok(helper);
        }
        let mut c = Code::new();
        for (dst, name) in ["receiver", "a", "b", "callee", "private", "method"]
            .into_iter()
            .enumerate()
        {
            c.0.push(I::GetName {
                dst: dst as u16,
                name: name.into(),
            });
        }
        c.constant(6, C::Undefined);
        match mode {
            Mode::Input => {
                c.text(1);
                c.call(0, 3, 6, &[1]);
            }
            Mode::Exec => {
                c.text(1);
                c.constant(7, C::Boolean(false));
                c.native(0, 1, &[0, 1, 7]);
            }
            Mode::Test => {
                c.text(1);
                c.constant(7, C::String(key("exec").into()));
                c.0.push(I::GetProperty {
                    dst: 7,
                    object: 0,
                    key: 7,
                });
                c.0.push(I::Unary {
                    dst: 8,
                    op: JsUnaryOp::IsCallable,
                    value: 7,
                });
                let fallback = c.unless(8);
                c.call(0, 7, 0, &[1]);
                c.native(0, 2, &[0]);
                c.0.push(I::Return { value: 0 });
                c.patch(fallback);
                c.constant(7, C::Boolean(true));
                c.native(0, 1, &[0, 1, 7]);
            }
            Mode::Concat => {
                c.text(0);
                c.constant(7, C::Number(0.0));
                c.constant(8, C::Number(1.0));
                c.typed(9, "scratch", &[]);
                c.append(9, 0);
                c.0.push(I::Move { dst: 10, src: 7 });
                let start = c.0.len();
                c.0.push(I::Binary {
                    dst: 11,
                    op: B::Less,
                    left: 10,
                    right: 2,
                });
                let done = c.unless(11);
                c.native(0, 3, &[1, 10]);
                c.text(0);
                c.append(9, 0);
                c.0.push(I::Binary {
                    dst: 10,
                    op: B::Add,
                    left: 10,
                    right: 8,
                });
                c.0.push(I::Jump { target: start });
                c.patch(done);
                c.typed(0, "textFinish", &[9]);
                c.native(11, 4, &[1]);
            }
            _ => {
                c.text(0);
                if mode == Mode::Search {
                    c.native(7, 0, &[0, 1, 5]);
                    c.text(1);
                } else if matches!(mode, Mode::Index | Mode::Range) {
                    c.number(1);
                } else if mode == Mode::Compare {
                    c.text(1);
                } else if mode == Mode::Normalize {
                    // An undefined form selects NFC and is never converted.
                    c.0.push(I::Binary {
                        dst: 7,
                        op: B::StrictEqual,
                        left: 1,
                        right: 6,
                    });
                    let convert = c.unless(7);
                    let skip = c.jump();
                    c.patch(convert);
                    c.text(1);
                    c.patch(skip);
                }
                if matches!(mode, Mode::Range | Mode::Search) {
                    c.0.push(I::Binary {
                        dst: 7,
                        op: B::StrictEqual,
                        left: 2,
                        right: 6,
                    });
                    let convert = c.unless(7);
                    let skip = c.jump();
                    c.patch(convert);
                    c.number(2);
                    c.patch(skip);
                }
                c.call(0, 3, 0, &[1, 2]);
            }
        }
        c.0.push(I::Return { value: 0 });
        self.save_helper(
            mode.name().into(),
            ["receiver", "a", "b", "callee", "private", "method"]
                .map(str::to_owned)
                .into(),
            c.0,
            16,
        )
    }
}

struct Code(Vec<I>);
impl Code {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.0.push(I::Constant { dst, value });
    }
    fn text(&mut self, value: u16) {
        self.0.push(I::ToString { dst: value, value });
    }
    fn number(&mut self, value: u16) {
        self.0.push(I::Unary {
            dst: value,
            op: JsUnaryOp::Plus,
            value,
        });
    }
    fn call(&mut self, dst: u16, callee: u16, this: u16, args: &[u16]) {
        self.0.push(I::Call {
            dst,
            callee,
            this,
            args: args.to_vec(),
        });
    }
    fn native(&mut self, dst: u16, op: u8, args: &[u16]) {
        self.constant(15, C::Number(f64::from(op)));
        let mut parameters = vec![15];
        parameters.extend_from_slice(args);
        self.call(dst, 4, 6, &parameters);
    }
    fn typed(&mut self, dst: u16, op: &str, args: &[u16]) {
        self.constant(15, C::String(key(op).into()));
        let mut parameters = vec![15];
        parameters.extend_from_slice(args);
        self.call(dst, 3, 6, &parameters);
    }
    fn unless(&mut self, condition: u16) -> usize {
        let at = self.0.len();
        self.0.push(I::JumpIfFalse {
            condition,
            target: 0,
        });
        at
    }
    fn jump(&mut self) -> usize {
        let at = self.0.len();
        self.0.push(I::Jump { target: 0 });
        at
    }
    fn patch(&mut self, at: usize) {
        let target = self.0.len();
        match &mut self.0[at] {
            I::Jump { target: old } | I::JumpIfFalse { target: old, .. } => *old = target,
            _ => unreachable!(),
        }
    }
    fn append(&mut self, state: u16, text: u16) {
        self.0.push(I::Move { dst: 12, src: 7 });
        self.typed(13, "textLength", &[text]);
        let start = self.0.len();
        self.0.push(I::Binary {
            dst: 14,
            op: B::Less,
            left: 12,
            right: 13,
        });
        let done = self.unless(14);
        self.typed(12, "textChunk", &[state, text, 12]);
        self.0.push(I::Jump { target: start });
        self.patch(done);
    }
}

#[cfg(test)]
#[path = "bigint_string_coercion_tests.rs"]
mod tests;
