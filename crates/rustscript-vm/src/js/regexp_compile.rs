//! Legacy web RegExp recompilation (ECMA-262 2025 B.2.4.1).
//! Argument conversion uses ordinary, yieldable VM frames. The existing bounded
//! UTF-16 regexp parser defines supported syntax/flags; this adds no new dialect.
use super::*;
use JsConstant as C;
use JsInstruction as I;

impl JsRuntime {
    pub(super) fn is_regexp_compile_builtin(name: &str) -> bool {
        matches!(name, "RegExp.prototype.compile" | "[[regexp.compileApply]]")
    }

    pub(super) fn call_regexp_compile_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        if name == "[[regexp.compileApply]]" {
            let target = arg(0);
            let id = self.regexp_compile_receiver(&target)?;
            let (JsValue::String(source), JsValue::String(flags)) = (arg(1), arg(2)) else {
                return Err(
                    JsError::Internal("regexp compile inputs are not strings".into()).into(),
                );
            };
            if source.len() > crate::js::regexp::MAX_SOURCE_UNITS {
                return Err(
                    JsError::Resource("regular expression source limit exceeded".into()).into(),
                );
            }
            self.charge_category((source.len() + flags.len()) as u64, ChargeKind::Regex)?;
            // Admit a complete replacement before parsing or mutating slots.
            // The old matcher remains conservatively charged until collection.
            self.charge_bytes(source.len() * 16 + 4096)?;
            let regex = self.build_regex(source.to_vec(), &flags)?;
            self.charge_bytes(regex.heap_bytes() - (source.len() * 16 + 4096))?;
            self.get_object_mut(id)?.kind = ObjectKind::RegExp(regex);
            // RegExpInitialize commits the new matcher BEFORE this strict Set.
            // A frozen/read-only lastIndex therefore throws after recompilation,
            // even if its old value already equals zero. No guest accessor is
            // possible: creation installs a nonconfigurable own data property.
            self.set_with_throw(&target, key("lastIndex"), JsValue::Number(0.0), host, true)?;
            return Ok(InvocationResult::Value(target));
        }

        // Validate the actual internal brand before touching either argument.
        self.regexp_compile_receiver(&this)?;
        let mut pattern = arg(0);
        let mut flags = arg(1);
        if let JsValue::Object(id) = pattern
            && let ObjectKind::RegExp(regex) = &self.get_object(id)?.kind
        {
            if !matches!(flags, JsValue::Undefined) {
                return Err(JsException::type_error(
                    "flags must be undefined when recompiling from a RegExp",
                )
                .into());
            }
            let length = regex.source.len();
            self.charge_category(length as u64, ChargeKind::Regex)?;
            self.charge_bytes(length * 2 + 64)?;
            let ObjectKind::RegExp(regex) = &self.get_object(id)?.kind else {
                unreachable!()
            };
            pattern = JsValue::utf16(regex.source.clone());
            flags = JsValue::string(regex.flags());
        }
        if matches!(pattern, JsValue::Undefined) {
            pattern = JsValue::utf16(Vec::new());
        }
        if matches!(flags, JsValue::Undefined) {
            flags = JsValue::utf16(Vec::new());
        }
        let function = self.regexp_compile_helper()?;
        let converter = self.primitive_function()?;
        let apply = self.builtin("[[regexp.compileApply]]")?;
        self.invoke(
            function,
            JsValue::Undefined,
            vec![this, pattern, flags, converter, apply],
            destination,
            false,
            host,
        )
    }

    fn regexp_compile_receiver(&self, value: &JsValue) -> Result<u64, Fault> {
        if let JsValue::Object(id) = value
            && matches!(self.get_object(*id)?.kind, ObjectKind::RegExp(_))
        {
            return Ok(*id);
        }
        Err(JsException::type_error("RegExp receiver required").into())
    }

    fn regexp_compile_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[RegExpCompile]]";
        if let Some(value) = self.cached_helper(name) {
            return Ok(value);
        }
        let params = ["target", "pattern", "flags", "converter", "apply"];
        let mut code: Vec<I> = params
            .iter()
            .enumerate()
            .map(|(i, name)| I::GetName {
                dst: i as u16,
                name: (*name).into(),
            })
            .collect();
        code.extend([
            I::Constant {
                dst: 5,
                value: C::Undefined,
            },
            I::Constant {
                dst: 6,
                value: C::String(key("string").into()),
            },
            I::Call {
                dst: 1,
                callee: 3,
                this: 5,
                args: vec![1, 6],
            },
            I::PrimitiveToString { dst: 1, value: 1 },
            I::Call {
                dst: 2,
                callee: 3,
                this: 5,
                args: vec![2, 6],
            },
            I::PrimitiveToString { dst: 2, value: 2 },
            I::Call {
                dst: 0,
                callee: 4,
                this: 5,
                args: vec![0, 1, 2],
            },
            I::Return { value: 0 },
        ]);
        self.save_helper(
            name.into(),
            params.iter().map(|p| (*p).into()).collect(),
            code,
            7,
        )
    }
}
