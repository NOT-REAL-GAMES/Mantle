//! Annex B accessor helpers on Object.prototype, Function.prototype
//! [ @@hasInstance ] and the observable half of the instanceof operator.
//! Property-key conversion, @@hasInstance lookup and the `prototype` Get run
//! as ordinary VM instructions; private operations only see settled values.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;
use array_like::Code;

const PRIVATE: &str = "[[objectLegacy]]";
const HAS_INSTANCE: &str = "Function.prototype.[Symbol.hasInstance]";

fn invalid() -> JsError {
    JsError::Verification("invalid legacy object operation".into())
}

fn begin(parameters: &[(u16, &str)]) -> Code {
    let mut c = Code(Vec::new());
    for (dst, name) in parameters {
        c.emit(I::GetName {
            dst: *dst,
            name: (*name).into(),
        });
    }
    c.constant(3, C::Undefined);
    c
}

impl JsRuntime {
    pub(super) fn install_object_legacy(&mut self) -> Result<(), JsError> {
        for name in [
            "__defineGetter__",
            "__defineSetter__",
            "__lookupGetter__",
            "__lookupSetter__",
        ] {
            self.method(
                self.object_prototype,
                name,
                &format!("Object.prototype.{name}"),
            )?;
        }
        let has_instance = self.builtin(HAS_INSTANCE)?;
        self.symbol_intrinsic_property(
            self.function_prototype,
            JsPropertyKey::Symbol(JsWellKnownSymbol::HasInstance.symbol()),
            has_instance,
            false,
            false,
        )
    }

    pub(super) fn is_object_legacy_builtin(name: &str) -> bool {
        matches!(
            name,
            "Object.prototype.__defineGetter__"
                | "Object.prototype.__defineSetter__"
                | "Object.prototype.__lookupGetter__"
                | "Object.prototype.__lookupSetter__"
                | HAS_INSTANCE
                | PRIVATE
        )
    }

    pub(super) fn call_object_legacy_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if name == PRIVATE {
            // OrdinaryHasInstance walks [[GetPrototypeOf]], which a Proxy traps.
            let is = |text: &str| matches!(args.first(), Some(JsValue::String(op)) if op.iter().copied().eq(text.encode_utf16()));
            if let (Some(value), Some(second)) = (args.get(1), args.get(2))
                && matches!(value, JsValue::Object(_))
                && self.chain_has_proxy(value)
            {
                if is("chain") && is_object(second) {
                    return self.proxy_run(
                        "inChain",
                        vec![value.clone(), second.clone()],
                        destination,
                        host,
                    );
                }
                if is("lookup") {
                    let setter = args.get(3).is_some_and(JsValue::is_truthy);
                    return self.proxy_run(
                        "lookupAccessor",
                        vec![value.clone(), second.clone(), JsValue::Boolean(setter)],
                        destination,
                        host,
                    );
                }
            }
            return self
                .object_legacy_operation(args)
                .map(InvocationResult::Value);
        }
        let mut args = args.into_iter();
        let first = args.next().unwrap_or(JsValue::Undefined);
        let second = args.next().unwrap_or(JsValue::Undefined);
        if name == HAS_INSTANCE {
            return self.instance_of(first, this, false, destination, host);
        }
        let setter = JsValue::Boolean(name.ends_with("Setter__"));
        let intrinsic = self.builtin(PRIVATE)?;
        if name.contains("__define") {
            let helper = self.legacy_define_helper()?;
            let define = self.builtin("Object.defineProperty")?;
            return self.invoke(
                helper,
                JsValue::Undefined,
                vec![this, first, intrinsic, second, define, setter],
                destination,
                false,
                host,
            );
        }
        let helper = self.legacy_lookup_helper()?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![this, first, intrinsic, setter],
            destination,
            false,
            host,
        )
    }

    /// True when `value instanceof target` cannot run guest code: the target
    /// is an unbound callable whose @@hasInstance is the intrinsic method and
    /// whose `prototype` is not an accessor. Everything else takes the helper.
    pub(super) fn instance_of_is_ordinary(&mut self, target: &JsValue) -> Result<bool, Fault> {
        let JsValue::Object(id) = target else {
            // Primitives are rejected and native callables keep the direct path.
            return Ok(true);
        };
        if !self.is_callable(target)
            || matches!(self.get_object(*id)?.kind, ObjectKind::Bound { .. })
        {
            return Ok(false);
        }
        let symbol = Key::Symbol(JsWellKnownSymbol::HasInstance.symbol());
        let mut current = Some(*id);
        let mut intrinsic = false;
        for _ in 0..128 {
            let Some(at) = current else { break };
            let object = self.get_object(at)?;
            let work = object.properties.len() as u64 + 1;
            if let Some(property) = object.properties.iter().find(|p| p.key == symbol) {
                intrinsic = !property.accessor
                    && matches!(&property.value, JsValue::Object(method)
                    if self.get_object(*method).is_ok_and(|object| {
                        matches!(&object.kind, ObjectKind::Builtin(name) if name == HAS_INSTANCE)
                    }));
                self.charge(work)?;
                break;
            }
            current = object.prototype;
            self.charge(work)?;
        }
        if !intrinsic {
            return Ok(false);
        }
        Ok(self
            .descriptor(*id, &pkey("prototype"))?
            .is_none_or(|property| !property.accessor))
    }

    /// InstanceofOperator when `operator`, otherwise OrdinaryHasInstance with
    /// `target` as the receiver of Function.prototype [ @@hasInstance ].
    pub(super) fn instance_of(
        &mut self,
        value: JsValue,
        target: JsValue,
        operator: bool,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let helper = self.instance_of_helper()?;
        let intrinsic = self.builtin(PRIVATE)?;
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                value,
                target,
                intrinsic,
                JsValue::Symbol(JsWellKnownSymbol::HasInstance.symbol()),
                JsValue::Boolean(operator),
            ],
            destination,
            false,
            host,
        )
    }

    fn object_legacy_operation(&mut self, args: Vec<JsValue>) -> ResultValue {
        let mut args = args.into_iter();
        let Some(JsValue::String(op)) = args.next() else {
            return Err(invalid().into());
        };
        let a = args.next().unwrap_or(JsValue::Undefined);
        let b = args.next().unwrap_or(JsValue::Undefined);
        let c = args.next().unwrap_or(JsValue::Undefined);
        let is = |text: &str| op.iter().copied().eq(text.encode_utf16());
        Ok(if is("toObject") {
            if matches!(a, JsValue::Null | JsValue::Undefined) {
                return Err(JsException::type_error("receiver is null or undefined").into());
            }
            self.box_value(a)?
        } else if is("object") {
            if !is_object(&a) {
                return Err(
                    JsException::type_error("right side of instanceof is not an object").into(),
                );
            }
            JsValue::Undefined
        } else if is("method") {
            if matches!(a, JsValue::Null | JsValue::Undefined) {
                JsValue::Boolean(false)
            } else if self.is_callable(&a) {
                JsValue::Boolean(true)
            } else {
                return Err(JsException::type_error("@@hasInstance is not callable").into());
            }
        } else if is("callable") {
            if !self.is_callable(&a) {
                return Err(
                    JsException::type_error("right side of instanceof is not callable").into(),
                );
            }
            JsValue::Undefined
        } else if is("isCallable") {
            JsValue::Boolean(self.is_callable(&a))
        } else if is("isObject") {
            JsValue::Boolean(is_object(&a))
        } else if is("boundTarget") {
            match &a {
                JsValue::Object(id) => match &self.get_object(*id)?.kind {
                    ObjectKind::Bound { target, .. } => target.clone(),
                    _ => JsValue::Undefined,
                },
                _ => JsValue::Undefined,
            }
        } else if is("chain") {
            if !is_object(&b) {
                return Err(
                    JsException::type_error("constructor prototype is not an object").into(),
                );
            }
            let mut current = match a {
                JsValue::Object(id) => self.get_object(id)?.prototype,
                _ => None,
            };
            let prototype = match b {
                JsValue::Object(id) => Some(id),
                _ => None,
            };
            let mut found = None;
            for _ in 0..128 {
                self.charge(1)?;
                match current {
                    Some(id) if Some(id) == prototype => {
                        found = Some(true);
                        break;
                    }
                    Some(id) => current = self.get_object(id)?.prototype,
                    None => {
                        found = Some(false);
                        break;
                    }
                }
            }
            JsValue::Boolean(
                found.ok_or_else(|| JsError::Resource("prototype depth exceeded".into()))?,
            )
        } else if is("descriptor") {
            if !self.is_callable(&a) {
                return Err(JsException::type_error("accessor function is not callable").into());
            }
            let descriptor = self.object(ObjectKind::Ordinary, None)?;
            let JsValue::Object(id) = descriptor else {
                return Err(invalid().into());
            };
            self.own_set(id, key(if b.is_truthy() { "set" } else { "get" }), a)?;
            self.own_set(id, key("enumerable"), JsValue::Boolean(true))?;
            self.own_set(id, key("configurable"), JsValue::Boolean(true))?;
            descriptor
        } else if is("lookup") {
            let name = self.reflect_converted_key(b)?;
            let JsValue::Object(id) = a else {
                return Err(JsException::unsupported(
                    "accessor lookup on a native object is not implemented",
                )
                .into());
            };
            let mut depth = 0u64;
            let mut current = Some(id);
            while let Some(at) = current {
                let object = self.get_object(at)?;
                depth = depth.saturating_add(object.properties.len() as u64 + 1);
                current = object.prototype;
                if depth > 1 << 20 {
                    break;
                }
            }
            self.charge(depth)?;
            match self.descriptor(id, &name)? {
                Some(property) if property.accessor => if c.is_truthy() {
                    property.setter
                } else {
                    property.getter
                }
                .unwrap_or(JsValue::Undefined),
                _ => JsValue::Undefined,
            }
        } else {
            return Err(invalid().into());
        })
    }

    // https://262.ecma-international.org/16.0/#sec-object.prototype.__defineGetter__
    fn legacy_define_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[LegacyDefineAccessor]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let parameters = [
            (0, "receiver"),
            (1, "key"),
            (2, "intrinsic"),
            (5, "function"),
            (6, "define"),
            (7, "setter"),
        ];
        let mut c = begin(&parameters);
        c.native(0, "toObject", &[0]);
        c.native(8, "descriptor", &[5, 7]);
        c.emit(I::ToPropertyKey { dst: 1, value: 1 });
        c.call(44, 6, 3, &[0, 1, 8]);
        c.ret(3);
        self.save_helper(
            name.into(),
            parameters.iter().map(|(_, name)| (*name).into()).collect(),
            c.0,
            46,
        )
    }

    // https://262.ecma-international.org/16.0/#sec-object.prototype.__lookupGetter__
    fn legacy_lookup_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[LegacyLookupAccessor]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let parameters = [(0, "receiver"), (1, "key"), (2, "intrinsic"), (7, "setter")];
        let mut c = begin(&parameters);
        c.native(0, "toObject", &[0]);
        c.emit(I::ToPropertyKey { dst: 1, value: 1 });
        c.native(0, "lookup", &[0, 1, 7]);
        c.ret(0);
        self.save_helper(
            name.into(),
            parameters.iter().map(|(_, name)| (*name).into()).collect(),
            c.0,
            46,
        )
    }

    // https://262.ecma-international.org/16.0/#sec-instanceofoperator
    // https://262.ecma-international.org/16.0/#sec-ordinaryhasinstance
    fn instance_of_helper(&mut self) -> Result<JsValue, JsError> {
        let name = "[[InstanceOf]]";
        if let Some(helper) = self.cached_helper(name) {
            return Ok(helper);
        }
        let parameters = [
            (0, "value"),
            (1, "target"),
            (2, "intrinsic"),
            (4, "symbol"),
            (10, "operator"),
        ];
        let mut c = begin(&parameters);
        let ordinary_entry = c.unless(10);
        let operator = c.at();
        c.native(44, "object", &[1]);
        c.get(6, 1, 4);
        c.native(7, "method", &[6]);
        let absent = c.unless(7);
        c.call(8, 6, 1, &[0]);
        for _ in 0..2 {
            c.emit(I::Unary {
                dst: 8,
                op: JsUnaryOp::Not,
                value: 8,
            });
        }
        c.ret(8);
        c.patch(absent, c.at());
        c.native(44, "callable", &[1]);
        let checked = c.jump();
        c.patch(ordinary_entry, c.at());
        c.native(7, "isCallable", &[1]);
        let not_callable = c.unless(7);
        c.patch(checked, c.at());
        c.native(9, "boundTarget", &[1]);
        c.binary(7, B::StrictNotEqual, 9, 3);
        let unbound = c.unless(7);
        c.mov(1, 9);
        c.back(operator);
        c.patch(unbound, c.at());
        c.native(7, "isObject", &[0]);
        let primitive = c.unless(7);
        c.constant(11, C::String(key("prototype").into()));
        c.get(12, 1, 11);
        c.native(8, "chain", &[0, 12]);
        c.ret(8);
        let no = c.at();
        c.patch(not_callable, no);
        c.patch(primitive, no);
        c.constant(8, C::Boolean(false));
        c.ret(8);
        self.save_helper(
            name.into(),
            parameters.iter().map(|(_, name)| (*name).into()).collect(),
            c.0,
            46,
        )
    }
}
