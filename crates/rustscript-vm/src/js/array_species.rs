//! ECMA-262 edition 16 ArraySpeciesCreate and IsConcatSpreadable.
//! Observable Gets and construction run in ordinary, rooted helper frames.
//! A runtime owns one isolated realm: foreign IDs are rejected, and native
//! constructor capability / Proxy / cross-realm transfer remain unsupported.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

struct Code(Vec<I>);
impl Code {
    fn emit(&mut self, op: I) -> usize {
        let i = self.0.len();
        self.0.push(op);
        i
    }
    fn at(&self) -> usize {
        self.0.len()
    }
    fn patch(&mut self, i: usize, target: usize) {
        match &mut self.0[i] {
            I::Jump { target: t }
            | I::JumpIfFalse { target: t, .. }
            | I::PushFinally { target: t } => *t = target,
            _ => unreachable!("species helper branch"),
        }
    }
    fn constant(&mut self, dst: u16, value: C) {
        self.emit(I::Constant { dst, value });
    }
    fn name(&mut self, dst: u16, name: &str) {
        self.emit(I::GetName {
            dst,
            name: name.into(),
        });
    }
    fn native(&mut self, dst: u16, operation: &str, args: &[u16]) {
        self.constant(10, C::String(key(operation).into()));
        let mut inputs = vec![10];
        inputs.extend_from_slice(args);
        self.emit(I::Call {
            dst,
            callee: 2,
            this: 3,
            args: inputs,
        });
    }
    fn equal(&mut self, dst: u16, left: u16, right: u16) {
        self.emit(I::Binary {
            dst,
            op: B::StrictEqual,
            left,
            right,
        });
    }
    fn unless(&mut self, condition: u16) -> usize {
        self.emit(I::JumpIfFalse {
            condition,
            target: 0,
        })
    }
    fn ret(&mut self, value: u16) {
        self.emit(I::Return { value });
    }
}

impl JsRuntime {
    pub(super) fn initialize_array_species(&mut self) -> Result<(), JsError> {
        // Capture before guest code can replace the global or prototype link.
        let JsValue::Object(constructor) = self.get_global("Array") else {
            return Err(JsError::Internal(
                "missing intrinsic Array constructor".into(),
            ));
        };
        self.array_constructor = constructor;
        let getter = self.builtin("Array.get [Symbol.species]")?;
        let name = Key::Symbol(JsWellKnownSymbol::Species.symbol());
        self.define_accessor(constructor, name.clone(), Some(getter), None)?;
        let property = self
            .get_object_mut(constructor)?
            .properties
            .iter_mut()
            .find(|p| p.key == name)
            .ok_or_else(|| {
                JsError::Internal("Array species accessor installation failed".into())
            })?;
        property.enumerable = false;
        property.configurable = true;
        Ok(())
    }
    pub(super) fn array_species_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.array_species_intrinsic == 0 {
            let JsValue::Object(id) = self.builtin("[[arraySpecies]]")? else {
                return Err(JsError::Internal(
                    "species intrinsic is not a function".into(),
                ));
            };
            self.array_species_intrinsic = id;
        }
        Ok(JsValue::Object(self.array_species_intrinsic))
    }
    pub(super) fn call_array_species_intrinsic(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |i: usize| args.get(i).cloned().unwrap_or(JsValue::Undefined);
        let JsValue::String(operation) = arg(0) else {
            return Err(JsError::Verification("missing species operation".into()).into());
        };
        let operation = String::from_utf16(&operation)
            .map_err(|_| JsError::Verification("invalid species operation".into()))?;
        let result = match operation.as_str() {
            "species" => return self.array_species_create(arg(1), arg(2), destination, host),
            "spreadable" => return self.array_concat_spreadable(arg(1), destination, host),
            "isArray" => self.proxy_is_array(arg(1))?,
            "isObject" => JsValue::Boolean(is_object(&arg(1))),
            "isConstructor" => JsValue::Boolean(self.array_from_is_constructor(arg(1))?),
            "foreignArray" => JsValue::Boolean(matches!(arg(1), JsValue::Object(id)
                if id != self.array_constructor
                    && self.is_intrinsic_of_any_realm(self.array_constructor, id))),
            "create" => self.species_default_array(arg(1))?,
            "define" => {
                let JsValue::Number(index) = arg(2) else {
                    return Err(
                        JsError::Verification("species index is not normalized".into()).into(),
                    );
                };
                if !(0.0..=array_like::MAX_LENGTH as f64).contains(&index) || index.fract() != 0.0 {
                    return Err(JsError::Verification("species index is invalid".into()).into());
                }
                let name = pkey(&number_string(index));
                if let Some(result) =
                    self.typed_create_data(arg(1), &name, arg(3), destination, host)?
                {
                    return Ok(result);
                }
                self.array_from_define(arg(1), name, arg(3))?;
                JsValue::Undefined
            }
            "constructList" => {
                let values = self.consume_constructor_list(&arg(1))?;
                return self.invoke(
                    JsValue::Object(self.array_constructor),
                    JsValue::Undefined,
                    values,
                    destination,
                    false,
                    host,
                );
            }
            "prototype" => {
                let JsValue::Object(id) = arg(1) else {
                    return Err(JsError::Verification(
                        "Array construction result is not an object".into(),
                    )
                    .into());
                };
                if !matches!(self.get_object(id)?.kind, ObjectKind::Array(_)) {
                    return Err(JsError::Verification(
                        "Array construction result has wrong brand".into(),
                    )
                    .into());
                }
                let prototype = match arg(2) {
                    JsValue::Object(prototype) => {
                        self.get_object(prototype)?;
                        prototype
                    }
                    JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                        return Err(JsException::unsupported(
                            "native Array prototype objects are not implemented",
                        )
                        .into());
                    }
                    _ => self.fallback_prototype(&arg(3), self.array_prototype)?,
                };
                self.get_object_mut(id)?.prototype = Some(prototype);
                JsValue::Object(id)
            }
            _ => return Err(JsError::Verification("unknown species operation".into()).into()),
        };
        Ok(InvocationResult::Value(result))
    }
    fn species_default_array(&mut self, length: JsValue) -> ResultValue {
        let JsValue::Number(length) = length else {
            return Err(JsError::Verification("species length is not normalized".into()).into());
        };
        if !(0.0..=f64::from(u32::MAX)).contains(&length) || length.fract() != 0.0 {
            return Err(JsException::new("RangeError", "invalid array length").into());
        }
        Ok(self.object(ObjectKind::Array(length as u32), Some(self.array_prototype))?)
    }
    pub(super) fn array_species_create(
        &mut self,
        original: JsValue,
        length: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if !is_object(&original)
            || !matches!(length, JsValue::Number(n) if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n <= array_like::MAX_LENGTH as f64)
        {
            return Err(JsError::Verification("invalid ArraySpeciesCreate inputs".into()).into());
        }
        let helper = self.array_species_helper()?;
        let intrinsic = self.array_species_intrinsic()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![original, length, intrinsic],
            destination,
            false,
            host,
        )
    }
    fn array_species_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ArraySpeciesCreate]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code(Vec::new());
        for (i, name) in ["original", "length", "intrinsic"].iter().enumerate() {
            c.name(i as u16, name);
        }
        c.constant(3, C::Undefined);
        c.constant(4, C::Null);
        c.emit(I::WellKnownSymbol {
            dst: 5,
            symbol: JsWellKnownSymbol::Species,
        });
        c.native(6, "isArray", &[0]);
        let ordinary = c.unless(6);
        c.constant(8, C::String(key("constructor").into()));
        c.emit(I::GetProperty {
            dst: 7,
            object: 0,
            key: 8,
        });
        // Checking the bound chain here preserves step 4's capability/fault
        // ordering, before @@species. A constructor is of this agent: no
        // objects can be imported from another runtime.
        c.native(6, "isConstructor", &[7]);
        // Another realm's %Array% creates this realm's default Array.
        c.native(6, "foreignArray", &[7]);
        let local = c.unless(6);
        let foreign_array = c.emit(I::Jump { target: 0 });
        c.patch(local, c.at());
        c.native(6, "isObject", &[7]);
        let primitive_constructor = c.unless(6);
        c.emit(I::GetProperty {
            dst: 7,
            object: 7,
            key: 5,
        });
        c.equal(6, 7, 4);
        let not_null = c.unless(6);
        let null_species = c.emit(I::Jump { target: 0 });
        c.patch(not_null, c.at());
        c.patch(primitive_constructor, c.at());
        c.equal(6, 7, 3);
        let custom = c.unless(6);
        let undefined_species = c.emit(I::Jump { target: 0 });
        c.patch(custom, c.at());
        c.native(6, "isConstructor", &[7]);
        let invalid = c.unless(6);
        c.emit(I::Construct {
            dst: 9,
            callee: 7,
            args: vec![1],
        });
        c.ret(9);
        c.patch(invalid, c.at());
        c.emit(I::ThrowTypeError {
            message: "Array species is not a constructor".into(),
        });
        let default = c.at();
        for branch in [ordinary, null_species, undefined_species, foreign_array] {
            c.patch(branch, default);
        }
        c.native(9, "create", &[1]);
        c.ret(9);
        self.save_helper(
            name.into(),
            vec!["original".into(), "length".into(), "intrinsic".into()],
            c.0,
            11,
        )
    }
    pub(super) fn array_concat_spreadable(
        &mut self,
        value: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.concat_spreadable_helper()?;
        let intrinsic = self.array_species_intrinsic()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![value, JsValue::Undefined, intrinsic],
            destination,
            false,
            host,
        )
    }
    fn concat_spreadable_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[IsConcatSpreadable]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code(Vec::new());
        c.name(0, "value");
        c.name(2, "intrinsic");
        c.constant(3, C::Undefined);
        c.native(6, "isObject", &[0]);
        let primitive = c.unless(6);
        c.emit(I::WellKnownSymbol {
            dst: 5,
            symbol: JsWellKnownSymbol::IsConcatSpreadable,
        });
        c.emit(I::GetProperty {
            dst: 7,
            object: 0,
            key: 5,
        });
        c.equal(6, 7, 3);
        let hook = c.unless(6);
        c.native(9, "isArray", &[0]);
        c.ret(9);
        c.patch(hook, c.at());
        let false_hook = c.unless(7);
        c.constant(9, C::Boolean(true));
        c.ret(9);
        let false_result = c.at();
        c.patch(primitive, false_result);
        c.patch(false_hook, false_result);
        c.constant(9, C::Boolean(false));
        c.ret(9);
        self.save_helper(
            name.into(),
            vec!["value".into(), "unused".into(), "intrinsic".into()],
            c.0,
            11,
        )
    }
    /// Native Array must preserve newTarget (notably class extends Array).
    /// Its immutable intrinsic prototype permits the ordinary fast path; an
    /// alternate newTarget's prototype Get must precede argument validation.
    pub(super) fn construct_array_target(
        &mut self,
        new_target: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.array_constructor_helper()?;
        let intrinsic = self.array_species_intrinsic()?;
        let list = self.arguments_adopt(args)?;
        let result = self.invoke(
            helper,
            JsValue::Undefined,
            vec![new_target, list.clone(), intrinsic],
            destination,
            false,
            host,
        );
        self.claim_constructor_list(result, list)
    }
    fn array_constructor_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[ArrayConstructWithNewTarget]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let mut c = Code(Vec::new());
        c.name(0, "target");
        c.name(1, "list");
        c.name(2, "intrinsic");
        c.constant(3, C::Undefined);
        c.constant(6, C::String(key("prototype").into()));
        c.emit(I::GetProperty {
            dst: 7,
            object: 0,
            key: 6,
        });
        // The frame owns the adopted List while the prototype getter runs.
        // Transfer reserves its exact receipt before disarming that owner;
        // return/throw/fatal/cancel all release the actual backing allocation.
        c.native(9, "constructList", &[1]);
        c.native(9, "prototype", &[9, 7, 0]);
        c.ret(9);
        self.save_helper(
            name.into(),
            vec!["target".into(), "list".into(), "intrinsic".into()],
            c.0,
            11,
        )
    }
}

#[cfg(test)]
#[path = "array_species_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "array_constructor_ownership_tests.rs"]
mod constructor_ownership_tests;
