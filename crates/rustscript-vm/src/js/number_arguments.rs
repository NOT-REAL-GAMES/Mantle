//! Builtins whose leading arguments are converted with ToNumber before
//! anything else happens to them. When such an argument is an object, its
//! conversion may reach guest code (a `Symbol.toPrimitive`, `valueOf` or
//! `toString`, also through an element of a nested array), so the arguments
//! are converted in specification order through an ordinary VM frame and the
//! builtin then runs on the resulting numbers.
use super::helper_asm::Asm;
use super::*;
use JsBinaryOp as B;
use JsInstruction as I;

const FINISH: &str = "[[numbers.finish]]";
const CODE_POINT: &str = "[[numbers.codePoint]]";

/// How many leading arguments `name` converts with ToNumber, each completely
/// before the next, when it is called with `count` arguments.
fn consumed(name: &str, count: usize) -> Option<usize> {
    match name {
        "isNaN" | "isFinite" => Some(1),
        "Date.UTC" => Some(count.min(7)),
        "String.fromCharCode" | "String.fromCodePoint" => Some(count),
        "Number.prototype.toString"
        | "Number.prototype.toFixed"
        | "Number.prototype.toExponential"
        | "Number.prototype.toPrecision" => Some(1),
        _ => None,
    }
}
/// String.fromCodePoint rejects each code point before it converts the next.
pub(super) fn valid_code_point(number: f64) -> bool {
    number.is_finite() && (0.0..=f64::from(0x10ffff_u32)).contains(&number) && number.fract() == 0.0
}

impl JsRuntime {
    pub(super) fn is_number_arguments_builtin(name: &str) -> bool {
        name == FINISH || name == CODE_POINT
    }

    /// Starts the yielding conversion when `name` converts leading arguments
    /// to numbers and one of them is an object. None leaves the call to the
    /// synchronous implementation.
    pub(super) fn convert_number_arguments(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<Option<InvocationResult>, Fault> {
        let Some(count) = consumed(name, args.len()) else {
            return Ok(None);
        };
        let count = count.min(args.len());
        if !args[..count].iter().any(is_object) {
            return Ok(None);
        }
        // thisNumberValue precedes the argument conversion.
        if name.starts_with("Number.prototype.") {
            self.branded_primitive(this, "number")?;
        }
        self.charge(count as u64)?;
        self.charge_bytes(count.saturating_mul(std::mem::size_of::<Option<JsValue>>()))?;
        let values = self.content_array(args[..count].iter().cloned().map(Some).collect())?;
        let JsValue::Object(id) = values else {
            unreachable!("fresh array")
        };
        // A private list: no guest-controlled prototype takes part in it.
        self.get_object_mut(id)?.prototype = None;
        let helper = self.number_arguments_helper()?;
        let check = if name == "String.fromCodePoint" {
            self.builtin(CODE_POINT)?
        } else {
            JsValue::Undefined
        };
        let finish = self.builtin(FINISH)?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                JsValue::string(name),
                this.clone(),
                values,
                JsValue::Number(count as f64),
                check,
                finish,
            ],
            destination,
            false,
            host,
        )
        .map(Some)
    }

    pub(super) fn call_number_arguments_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let invalid = || JsError::Internal("number argument conversion is malformed".into());
        if name == CODE_POINT {
            let [_, JsValue::Number(number)] = args.as_slice() else {
                return Err(invalid().into());
            };
            if !valid_code_point(*number) {
                return Err(JsException::new("RangeError", "invalid code point").into());
            }
            return Ok(InvocationResult::Value(JsValue::Undefined));
        }
        let [JsValue::String(method), JsValue::Object(id)] = args.as_slice() else {
            return Err(invalid().into());
        };
        let method = String::from_utf16(method).map_err(|_| invalid())?;
        let object = self.get_object(*id)?;
        let ObjectKind::Array(length) = object.kind else {
            return Err(invalid().into());
        };
        let length = length as usize;
        if consumed(&method, length) != Some(length)
            || object.prototype.is_some()
            || object.properties.len() != length + 1
        {
            return Err(invalid().into());
        }
        self.charge(length as u64)?;
        self.charge_bytes(length.saturating_mul(std::mem::size_of::<JsValue>()))?;
        let mut numbers = Vec::new();
        numbers
            .try_reserve_exact(length)
            .map_err(|_| JsError::Resource("number argument storage allocation failed".into()))?;
        for (index, property) in self.get_object(*id)?.properties.iter().skip(1).enumerate() {
            if property_index(&property.key) != Some(index as u32)
                || property.accessor
                || !matches!(property.value, JsValue::Number(_))
            {
                return Err(invalid().into());
            }
            numbers.push(property.value.clone());
        }
        // Every consumed argument is a Number now, so this takes the
        // synchronous implementation.
        self.call_builtin(&method, this, numbers, destination, false, host)
    }

    fn number_arguments_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[NumberArguments]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let params = ["method", "receiver", "values", "length", "check", "finish"];
        let mut a = Asm::new(&params);
        let (method, receiver, values, length, check, finish) = (0, 1, 2, 3, 4, 5);
        let index = a.number(0.0);
        let one = a.number(1.0);
        let start = a.at();
        let more = a.binary(B::Less, index, length);
        let exit = a.unless(more);
        let value = a.get(values, index);
        // Unary plus is ToNumber: it runs the private ToPrimitive(number)
        // continuation for objects and consults no global.
        a.code.push(I::Unary {
            dst: value,
            op: JsUnaryOp::Plus,
            value,
        });
        a.code.push(I::SetProperty {
            object: values,
            key: index,
            value,
        });
        let checked = a.binary(B::StrictNotEqual, check, a.undefined);
        let unchecked = a.unless(checked);
        a.call(check, a.undefined, &[method, value]);
        a.land(unchecked);
        a.code.push(I::Binary {
            dst: index,
            op: B::Add,
            left: index,
            right: one,
        });
        a.jump_to(start);
        a.land(exit);
        let result = a.call(finish, receiver, &[method, values]);
        a.ret(result);
        self.save_helper(
            name.into(),
            params.map(str::to_owned).into(),
            a.code,
            a.next + 1,
        )
    }
}
