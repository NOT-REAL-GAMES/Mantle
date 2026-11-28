//! ES2025 Proxy exotic objects, ECMA-262 §10.5. A Proxy's thirteen internal
//! methods run as verified bytecode helpers, so traps, their arguments and the
//! invariant checks keep ordinary yielding, exception and quota behavior. The
//! helpers reach targets through generic internal-method operations that run
//! the native ordinary/exotic algorithm for every non-Proxy object and
//! re-enter a helper for a nested Proxy. Realms that never create a Proxy
//! only pay one counter comparison at each integration point.
use super::*;
use JsBinaryOp as B;
use JsConstant as C;
use JsInstruction as I;

pub(super) const PRIVATE: &str = "[[proxy]]";
const REVOKE: &str = "[[proxy.revoke]]";

#[derive(Clone, Debug)]
pub(super) struct ProxyData {
    /// [[ProxyTarget]] and [[ProxyHandler]]; None once revoked.
    pub(super) pair: Option<(u64, u64)>,
    pub(super) callable: bool,
    pub(super) constructor: bool,
}

#[derive(Default)]
pub(super) struct ProxyState {
    /// Proxies created in this realm. Zero keeps every fast path untouched.
    pub(super) count: u64,
    pub(super) intrinsic: u64,
    helpers: Vec<(&'static str, JsValue)>,
}

/// A property descriptor record read from a private record object.
#[derive(Clone, Debug, Default)]
struct Record {
    value: Option<JsValue>,
    writable: Option<bool>,
    get: Option<JsValue>,
    set: Option<JsValue>,
    enumerable: Option<bool>,
    configurable: Option<bool>,
}
impl Record {
    fn accessor(&self) -> bool {
        self.get.is_some() || self.set.is_some()
    }
    fn data(&self) -> bool {
        self.value.is_some() || self.writable.is_some()
    }
    fn configurable(&self) -> bool {
        self.configurable == Some(true)
    }
    fn complete(&mut self) {
        if self.accessor() {
            self.get.get_or_insert(JsValue::Undefined);
            self.set.get_or_insert(JsValue::Undefined);
        } else {
            self.value.get_or_insert(JsValue::Undefined);
            self.writable.get_or_insert(false);
        }
        self.enumerable.get_or_insert(false);
        self.configurable.get_or_insert(false);
    }
}

fn invalid() -> JsError {
    JsError::Verification("invalid Proxy continuation".into())
}
/// A native ordinary-object path met a Proxy it cannot run traps for. This
/// is reported as a missing capability, never as an empty ordinary object.
pub(super) fn native_path() -> JsError {
    JsError::Unsupported("this native operation does not yet run Proxy traps".into())
}
fn type_error(message: &str) -> Fault {
    JsException::type_error(message).into()
}

/// Register-allocating assembler for the Proxy helpers. Parameters occupy the
/// first registers; the last parameter is always the private intrinsic.
struct Asm {
    code: Vec<I>,
    next: u16,
    undefined: u16,
    intrinsic: u16,
    operation: u16,
}
impl Asm {
    fn new(params: &[&str]) -> Self {
        let mut code = Vec::new();
        for (dst, name) in params.iter().enumerate() {
            code.push(I::GetName {
                dst: dst as u16,
                name: (*name).into(),
            });
        }
        let count = params.len() as u16;
        code.push(I::Constant {
            dst: count,
            value: C::Undefined,
        });
        Self {
            code,
            next: count + 2,
            undefined: count,
            intrinsic: count - 1,
            operation: count + 1,
        }
    }
    fn reg(&mut self) -> u16 {
        self.next += 1;
        self.next - 1
    }
    fn constant(&mut self, value: C) -> u16 {
        let dst = self.reg();
        self.code.push(I::Constant { dst, value });
        dst
    }
    fn string(&mut self, text: &str) -> u16 {
        self.constant(C::String(key(text).into()))
    }
    fn boolean(&mut self, value: bool) -> u16 {
        self.constant(C::Boolean(value))
    }
    fn number(&mut self, value: f64) -> u16 {
        self.constant(C::Number(value))
    }
    /// Calls one private operation; its name travels as the first argument.
    fn op(&mut self, name: &str, args: &[u16]) -> u16 {
        let dst = self.reg();
        self.op_into(dst, name, args);
        dst
    }
    fn op_into(&mut self, dst: u16, name: &str, args: &[u16]) {
        self.code.push(I::Constant {
            dst: self.operation,
            value: C::String(key(name).into()),
        });
        let mut inputs = vec![self.operation];
        inputs.extend_from_slice(args);
        self.code.push(I::Call {
            dst,
            callee: self.intrinsic,
            this: self.undefined,
            args: inputs,
        });
    }
    fn get(&mut self, object: u16, key: u16) -> u16 {
        let dst = self.reg();
        self.code.push(I::GetProperty { dst, object, key });
        dst
    }
    fn get_named(&mut self, object: u16, name: &str) -> u16 {
        let key = self.string(name);
        self.get(object, key)
    }
    fn call(&mut self, callee: u16, this: u16, args: &[u16]) -> u16 {
        let dst = self.reg();
        self.code.push(I::Call {
            dst,
            callee,
            this,
            args: args.into(),
        });
        dst
    }
    fn not(&mut self, value: u16) -> u16 {
        let dst = self.reg();
        self.code.push(I::Unary {
            dst,
            op: JsUnaryOp::Not,
            value,
        });
        dst
    }
    fn binary(&mut self, op: B, left: u16, right: u16) -> u16 {
        let dst = self.reg();
        self.code.push(I::Binary {
            dst,
            op,
            left,
            right,
        });
        dst
    }
    fn mov(&mut self, dst: u16, src: u16) {
        self.code.push(I::Move { dst, src });
    }
    fn at(&self) -> usize {
        self.code.len()
    }
    /// Emits a branch taken when `condition` is falsy; patch it with `land`.
    fn unless(&mut self, condition: u16) -> usize {
        self.code.push(I::JumpIfFalse {
            condition,
            target: 0,
        });
        self.code.len() - 1
    }
    fn jump(&mut self) -> usize {
        self.code.push(I::Jump { target: 0 });
        self.code.len() - 1
    }
    fn jump_to(&mut self, target: usize) {
        self.code.push(I::Jump { target });
    }
    fn land(&mut self, at: usize) {
        let here = self.code.len();
        match &mut self.code[at] {
            I::Jump { target } | I::JumpIfFalse { target, .. } => *target = here,
            _ => unreachable!("proxy helper branch"),
        }
    }
    fn ret(&mut self, value: u16) {
        self.code.push(I::Return { value });
    }
    fn ret_bool(&mut self, value: bool) {
        let value = self.boolean(value);
        self.ret(value);
    }
    fn throw(&mut self, message: &str) {
        self.code.push(I::ThrowTypeError {
            message: message.into(),
        });
    }
    /// Loads handler and target, then GetMethod(handler, name). The returned
    /// branch is taken when the trap is undefined or null.
    fn trap(&mut self, proxy: u16, name: &str) -> (u16, u16, u16, usize) {
        let handler = self.op("handler", &[proxy]);
        let target = self.op("target", &[proxy]);
        let trap = self.get_named(handler, name);
        let present = self.op("trap", &[trap]);
        let absent = self.unless(present);
        (handler, target, trap, absent)
    }
    /// `for (index = 0; index < length(list); index++)` over a private list.
    /// Returns (index, item, loop start, exit branch).
    fn each(&mut self, list: u16) -> (u16, u16, usize, usize) {
        let length = self.op("length", &[list]);
        let index = self.number(0.0);
        let start = self.at();
        let more = self.binary(B::Less, index, length);
        let exit = self.unless(more);
        let item = self.op("item", &[list, index]);
        (index, item, start, exit)
    }
    fn next(&mut self, index: u16, start: usize, exit: usize) {
        let one = self.number(1.0);
        self.code.push(I::Binary {
            dst: index,
            op: B::Add,
            left: index,
            right: one,
        });
        self.jump_to(start);
        self.land(exit);
    }
}

impl JsRuntime {
    pub(super) fn initialize_proxy(&mut self) -> Result<(), JsError> {
        let constructor = self.builtin("Proxy")?;
        let JsValue::Object(id) = constructor else {
            unreachable!("fresh Proxy constructor")
        };
        self.method(id, "revocable", "Proxy.revocable")?;
        self.intrinsic_property(self.global_object, "Proxy", constructor, true, true)
    }

    pub(super) fn is_proxy_builtin(name: &str) -> bool {
        matches!(name, "Proxy" | "Proxy.revocable" | PRIVATE | REVOKE)
    }

    #[inline]
    pub(super) fn proxies_exist(&self) -> bool {
        self.proxies.count != 0
    }

    pub(super) fn proxy_data(&self, value: &JsValue) -> Option<&ProxyData> {
        let JsValue::Object(id) = value else {
            return None;
        };
        match &self.get_object(*id).ok()?.kind {
            ObjectKind::Proxy(data) => Some(data),
            _ => None,
        }
    }

    pub(super) fn is_proxy(&self, value: &JsValue) -> bool {
        self.proxies_exist() && self.proxy_data(value).is_some()
    }

    fn is_proxy_id(&self, id: u64) -> bool {
        self.get_object(id)
            .is_ok_and(|object| matches!(object.kind, ObjectKind::Proxy(_)))
    }

    /// Whether `value` or an object on its prototype chain is a Proxy.
    pub(super) fn chain_has_proxy(&self, value: &JsValue) -> bool {
        if !self.proxies_exist() {
            return false;
        }
        let mut current = match value {
            JsValue::Object(id) => Some(*id),
            JsValue::String(_) => Some(self.string_prototype),
            JsValue::Number(_) => Some(self.number_prototype),
            JsValue::BigInt(_) => Some(self.bigint_prototype),
            JsValue::Boolean(_) => Some(self.boolean_prototype),
            JsValue::Symbol(_) => Some(self.symbol_prototype),
            JsValue::HostFunction(_) => Some(self.function_prototype),
            _ => None,
        };
        for _ in 0..128 {
            let Some(id) = current else {
                return false;
            };
            let Ok(object) = self.get_object(id) else {
                return false;
            };
            if matches!(object.kind, ObjectKind::Proxy(_)) {
                return true;
            }
            current = object.prototype;
        }
        false
    }

    /// The Proxy that a property lookup starting at `value` reaches before it
    /// finds an own property named `name`, if any.
    pub(super) fn proxy_on_lookup(
        &mut self,
        value: &JsValue,
        name: &Key,
    ) -> Result<Option<u64>, Fault> {
        let mut current = match value {
            JsValue::Object(id) => Some(*id),
            JsValue::String(text) => {
                if name == key("length")
                    || property_index(name).is_some_and(|index| (index as usize) < text.len())
                {
                    return Ok(None);
                }
                Some(self.string_prototype)
            }
            JsValue::Number(_) => Some(self.number_prototype),
            JsValue::BigInt(_) => Some(self.bigint_prototype),
            JsValue::Boolean(_) => Some(self.boolean_prototype),
            JsValue::Symbol(_) => Some(self.symbol_prototype),
            JsValue::HostFunction(_) => Some(self.function_prototype),
            _ => None,
        };
        for _ in 0..128 {
            let Some(id) = current else {
                return Ok(None);
            };
            let object = self.get_object(id)?;
            if matches!(object.kind, ObjectKind::Proxy(_)) {
                return Ok(Some(id));
            }
            if matches!(object.kind, ObjectKind::TypedArray(_))
                && typed_arrays::canonical_index(name).is_some()
            {
                return Ok(None);
            }
            self.charge(1)?;
            if self.own_descriptor(id, name)?.is_some() {
                return Ok(None);
            }
            current = self.get_object(id)?.prototype;
        }
        Err(JsError::Resource("prototype depth exceeded".into()).into())
    }

    fn proxy_intrinsic(&mut self) -> Result<JsValue, JsError> {
        if self.proxies.intrinsic == 0 {
            let JsValue::Object(id) = self.builtin(PRIVATE)? else {
                return Err(invalid());
            };
            self.proxies.intrinsic = id;
        }
        Ok(JsValue::Object(self.proxies.intrinsic))
    }

    /// ProxyCreate, ECMA-262 §10.5.14.
    fn proxy_create(&mut self, target: JsValue, handler: JsValue) -> ResultValue {
        for (value, what) in [(&target, "target"), (&handler, "handler")] {
            match value {
                JsValue::Object(_) => {}
                JsValue::HostObject(_) | JsValue::HostFunction(_) => {
                    return Err(JsException::unsupported(
                        "native host objects as a Proxy target or handler are not implemented",
                    )
                    .into());
                }
                _ => {
                    return Err(type_error(&format!("Proxy {what} is not an object")));
                }
            }
        }
        let (JsValue::Object(target_id), JsValue::Object(handler_id)) = (&target, &handler) else {
            return Err(invalid().into());
        };
        let callable = self.is_callable(&target);
        let constructor = callable && self.array_from_is_constructor(target.clone())?;
        self.charge_bytes(std::mem::size_of::<ProxyData>())?;
        let value = self.object(
            ObjectKind::Proxy(Box::new(ProxyData {
                pair: Some((*target_id, *handler_id)),
                callable,
                constructor,
            })),
            None,
        )?;
        self.proxies.count += 1;
        Ok(value)
    }

    pub(super) fn call_proxy_builtin(
        &mut self,
        name: &str,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        construct: bool,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let value = match name {
            "Proxy" => {
                if !construct {
                    return Err(type_error("Proxy constructor requires new"));
                }
                self.proxy_create(arg(0), arg(1))?
            }
            "Proxy.revocable" => {
                let proxy = self.proxy_create(arg(0), arg(1))?;
                let revoker = self.builtin(REVOKE)?;
                let revoke = self.object(
                    ObjectKind::Bound {
                        target: revoker,
                        this: proxy.clone(),
                        args: Vec::new(),
                    },
                    Some(self.function_prototype),
                )?;
                let JsValue::Object(revoke_id) = revoke else {
                    return Err(invalid().into());
                };
                self.intrinsic_property(revoke_id, "length", JsValue::Number(0.0), false, true)?;
                self.intrinsic_property(revoke_id, "name", JsValue::string(""), false, true)?;
                let result = self.ordinary()?;
                let JsValue::Object(result_id) = result else {
                    return Err(invalid().into());
                };
                self.own_set(result_id, key("proxy"), proxy)?;
                self.own_set(result_id, key("revoke"), revoke)?;
                result
            }
            REVOKE => {
                if let JsValue::Object(id) = this
                    && let ObjectKind::Proxy(data) = &mut self.get_object_mut(id)?.kind
                {
                    data.pair = None;
                }
                JsValue::Undefined
            }
            PRIVATE => return self.proxy_operation(args, destination, host),
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }

    /// [[Call]] and [[Construct]] of a Proxy exotic object.
    pub(super) fn proxy_invoke(
        &mut self,
        id: u64,
        this: JsValue,
        args: Vec<JsValue>,
        destination: Option<u16>,
        new_target: Option<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let list = self.array(args.into_iter().map(Some).collect())?;
        match new_target {
            Some(new_target) => self.proxy_run(
                "construct",
                vec![JsValue::Object(id), list, new_target],
                destination,
                host,
            ),
            None => self.proxy_run(
                "call",
                vec![JsValue::Object(id), this, list],
                destination,
                host,
            ),
        }
    }

    /// Runs one cached helper with the private intrinsic as last argument.
    pub(super) fn proxy_run(
        &mut self,
        helper: &'static str,
        mut args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let function = self.proxy_helper(helper)?;
        args.push(self.proxy_intrinsic()?);
        self.invoke(function, JsValue::Undefined, args, destination, false, host)
    }

    /// Routes a builtin whose operand is (or reaches) a Proxy to its generic
    /// internal-method implementation. None keeps the native fast path.
    pub(super) fn proxy_builtin(
        &mut self,
        name: &str,
        this: &JsValue,
        args: &[JsValue],
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<Option<InvocationResult>, Fault> {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let first = arg(0);
        let proxy_first = self.proxy_data(&first).is_some();
        let id = |value: &JsValue| Self::object_id(value);
        let kind = |value: f64| JsValue::Number(value);
        let result = match name {
            "Object.getPrototypeOf" if proxy_first => {
                self.internal_get_prototype_of(id(&first)?, destination, host)?
            }
            "Object.setPrototypeOf" if proxy_first => {
                let prototype = arg(1);
                if !matches!(prototype, JsValue::Null) && !is_object(&prototype) {
                    return Err(type_error("prototype must be object or null"));
                }
                self.proxy_run(
                    "setPrototypeOrThrow",
                    vec![first, prototype],
                    destination,
                    host,
                )?
            }
            "Object.isExtensible" if proxy_first => {
                self.internal_is_extensible(id(&first)?, destination, host)?
            }
            "Object.preventExtensions" if proxy_first => {
                self.proxy_run("preventOrThrow", vec![first], destination, host)?
            }
            "Reflect.ownKeys" if proxy_first => {
                self.internal_own_keys(id(&first)?, destination, host)?
            }
            "Object.getOwnPropertyNames" if proxy_first => {
                self.proxy_run("keysOfKind", vec![first, kind(0.0)], destination, host)?
            }
            "Object.getOwnPropertySymbols" if proxy_first => {
                self.proxy_run("keysOfKind", vec![first, kind(1.0)], destination, host)?
            }
            "Object.keys" | "Object.values" | "Object.entries" if proxy_first => {
                let which = match name {
                    "Object.keys" => 0.0,
                    "Object.values" => 1.0,
                    _ => 2.0,
                };
                self.proxy_run("enumerableOwn", vec![first, kind(which)], destination, host)?
            }
            "Object.getOwnPropertyDescriptors" if proxy_first => {
                self.proxy_run("describeAll", vec![first], destination, host)?
            }
            "Object.hasOwn" if proxy_first => {
                self.proxy_run("hasOwn", vec![first, arg(1)], destination, host)?
            }
            "Object.prototype.hasOwnProperty" if self.proxy_data(this).is_some() => {
                self.proxy_run("hasOwn", vec![this.clone(), first], destination, host)?
            }
            "Object.prototype.propertyIsEnumerable" if self.proxy_data(this).is_some() => {
                self.proxy_run("isEnumerable", vec![this.clone(), first], destination, host)?
            }
            "Object.prototype.isPrototypeOf"
                if matches!(first, JsValue::Object(_))
                    && !matches!(this, JsValue::Null | JsValue::Undefined)
                    && self.chain_has_proxy(&first) =>
            {
                let object = self.box_value(this.clone())?;
                self.proxy_run("inChain", vec![first, object], destination, host)?
            }
            "Object.prototype.toString" if self.proxy_data(this).is_some() => self.proxy_run(
                "toStringTag",
                vec![
                    this.clone(),
                    JsValue::Symbol(JsWellKnownSymbol::ToStringTag.symbol()),
                ],
                destination,
                host,
            )?,
            "Object.freeze" | "Object.seal" if proxy_first => self.proxy_run(
                "setIntegrity",
                vec![first, JsValue::Boolean(name == "Object.freeze")],
                destination,
                host,
            )?,
            "Object.isFrozen" | "Object.isSealed" if proxy_first => self.proxy_run(
                "testIntegrity",
                vec![first, JsValue::Boolean(name == "Object.isFrozen")],
                destination,
                host,
            )?,
            "Object.assign"
                if self.chain_has_proxy(&first)
                    || args
                        .iter()
                        .skip(1)
                        .any(|value| self.proxy_data(value).is_some()) =>
            {
                if matches!(first, JsValue::Null | JsValue::Undefined) {
                    return Err(type_error("cannot convert null or undefined to object"));
                }
                let target = self.box_value(first)?;
                let sources = self.array(args.iter().skip(1).cloned().map(Some).collect())?;
                self.proxy_run("assignAll", vec![target, sources], destination, host)?
            }
            "Object.defineProperties" if self.proxy_data(&arg(1)).is_some() => {
                if !is_object(&first) {
                    return Err(type_error("descriptor target is not object"));
                }
                self.proxy_run("defineAll", vec![first, arg(1)], destination, host)?
            }
            "Object.create" if self.proxy_data(&arg(1)).is_some() => {
                let prototype = match first {
                    JsValue::Null => None,
                    JsValue::Object(id) => Some(id),
                    _ => return Err(type_error("prototype must be object or null")),
                };
                let object = self.object(ObjectKind::Ordinary, prototype)?;
                self.proxy_run("defineAll", vec![object, arg(1)], destination, host)?
            }
            "Array.isArray" if proxy_first => InvocationResult::Value(self.proxy_is_array(first)?),
            "[[content.legacyProtoGet]]" if self.proxy_data(this).is_some() => {
                self.internal_get_prototype_of(id(this)?, destination, host)?
            }
            "[[content.legacyProtoSet]]" if self.proxy_data(this).is_some() => {
                if !is_object(&first) && !matches!(first, JsValue::Null) {
                    return Ok(Some(InvocationResult::Value(JsValue::Undefined)));
                }
                self.proxy_run(
                    "setPrototypeLegacy",
                    vec![this.clone(), first],
                    destination,
                    host,
                )?
            }
            _ => return Ok(None),
        };
        Ok(Some(result))
    }

    /// CopyDataProperties from a Proxy source, for object spread and rest.
    pub(super) fn proxy_copy_data(
        &mut self,
        target: JsValue,
        source: JsValue,
        excluded: Vec<JsValue>,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let excluded = self.array(excluded.into_iter().map(Some).collect())?;
        self.proxy_run("copyData", vec![target, source, excluded], None, host)?;
        Ok(())
    }

    /// A JSON driver action that asks the private intrinsic for a Proxy's
    /// array-ness with its length, or its enumerable own String keys.
    pub(super) fn proxy_json_request(
        &mut self,
        operation: &str,
        value: JsValue,
        keys: bool,
    ) -> Result<json::JsonAction, Fault> {
        Ok(json::JsonAction::Call(
            self.proxy_intrinsic()?,
            JsValue::Undefined,
            vec![JsValue::string(operation), value, JsValue::Boolean(keys)],
        ))
    }

    /// [[Delete]] when `value` is undefined, otherwise CreateDataProperty.
    pub(super) fn proxy_json_update(
        &mut self,
        object: JsValue,
        name: Vec<u16>,
        value: JsValue,
    ) -> Result<json::JsonAction, Fault> {
        let name = JsValue::utf16(name);
        let args = if matches!(value, JsValue::Undefined) {
            vec![JsValue::string("delete"), object, name]
        } else {
            vec![JsValue::string("createData"), object, name, value]
        };
        Ok(json::JsonAction::Call(
            self.proxy_intrinsic()?,
            JsValue::Undefined,
            args,
        ))
    }

    /// Decodes a "jsonShape" list: an array length, or String keys.
    pub(super) fn proxy_json_shape(
        &mut self,
        list: &JsValue,
    ) -> Result<(Option<u32>, Vec<Vec<u16>>), Fault> {
        let mut items = self.list_items(list)?.into_iter();
        if matches!(items.next(), Some(JsValue::Boolean(true))) {
            let Some(JsValue::Number(length)) = items.next() else {
                return Err(invalid().into());
            };
            if length > (self.limits.heap_bytes as u64 / 8).min(u64::from(u32::MAX)) as f64 {
                return Err(JsError::Resource(
                    "JSON array length exceeds bounded iteration capacity".into(),
                )
                .into());
            }
            return Ok((Some(length as u32), Vec::new()));
        }
        let mut keys = Vec::new();
        for item in items {
            let JsValue::String(text) = item else {
                return Err(invalid().into());
            };
            self.charge_bytes(text.len() * 2 + 24)?;
            keys.push(text.to_vec());
        }
        Ok((None, keys))
    }

    // ----- Generic internal methods: native for ordinary objects, a helper
    // ----- frame for a Proxy.

    pub(super) fn internal_get_prototype_of(
        &mut self,
        id: u64,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.is_proxy_id(id) {
            return self.proxy_run(
                "getPrototypeOf",
                vec![JsValue::Object(id)],
                destination,
                host,
            );
        }
        Ok(InvocationResult::Value(
            self.get_object(id)?
                .prototype
                .map_or(JsValue::Null, JsValue::Object),
        ))
    }

    pub(super) fn internal_set_prototype_of(
        &mut self,
        id: u64,
        prototype: JsValue,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.is_proxy_id(id) {
            return self.proxy_run(
                "setPrototypeOf",
                vec![JsValue::Object(id), prototype],
                destination,
                host,
            );
        }
        Ok(InvocationResult::Value(JsValue::Boolean(
            self.set_prototype_internal(id, prototype)?,
        )))
    }

    pub(super) fn internal_is_extensible(
        &mut self,
        id: u64,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.is_proxy_id(id) {
            return self.proxy_run("isExtensible", vec![JsValue::Object(id)], destination, host);
        }
        Ok(InvocationResult::Value(JsValue::Boolean(
            self.get_object(id)?.extensible,
        )))
    }

    pub(super) fn internal_prevent_extensions(
        &mut self,
        id: u64,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.is_proxy_id(id) {
            return self.proxy_run(
                "preventExtensions",
                vec![JsValue::Object(id)],
                destination,
                host,
            );
        }
        // IsTypedArrayFixedLength is false for views on resizable buffers.
        let allowed = if let Some(view) = self.typed_view(id)?
            && self.buffer(view.buffer)?.max.is_some()
        {
            false
        } else {
            self.get_object_mut(id)?.extensible = false;
            true
        };
        Ok(InvocationResult::Value(JsValue::Boolean(allowed)))
    }

    pub(super) fn internal_get_own_property(
        &mut self,
        id: u64,
        name: Key,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.is_proxy_id(id) {
            return self.proxy_run(
                "getOwnProperty",
                vec![JsValue::Object(id), name.to_value()],
                destination,
                host,
            );
        }
        Ok(InvocationResult::Value(self.property_record(id, &name)?))
    }

    pub(super) fn internal_has(
        &mut self,
        mut id: u64,
        name: Key,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        for _ in 0..128 {
            if self.is_proxy_id(id) {
                return self.proxy_run(
                    "has",
                    vec![JsValue::Object(id), name.to_value()],
                    destination,
                    host,
                );
            }
            self.receiver_property_charge(id, &name, 1)?;
            if let Some(view) = self.typed_view(id)?
                && let Some(index) = typed_arrays::canonical_index(&name)
            {
                return Ok(InvocationResult::Value(JsValue::Boolean(
                    self.typed_valid(view, index)?,
                )));
            }
            if self.own_descriptor(id, &name)?.is_some() {
                return Ok(InvocationResult::Value(JsValue::Boolean(true)));
            }
            let Some(parent) = self.get_object(id)?.prototype else {
                return Ok(InvocationResult::Value(JsValue::Boolean(false)));
            };
            id = parent;
        }
        Err(JsError::Resource("prototype depth exceeded".into()).into())
    }

    pub(super) fn internal_delete(
        &mut self,
        id: u64,
        name: Key,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.is_proxy_id(id) {
            return self.proxy_run(
                "delete",
                vec![JsValue::Object(id), name.to_value()],
                destination,
                host,
            );
        }
        self.receiver_property_charge(id, &name, 2)?;
        Ok(InvocationResult::Value(JsValue::Boolean(self.delete(
            &JsValue::Object(id),
            &name,
            host,
        )?)))
    }

    pub(super) fn internal_own_keys(
        &mut self,
        id: u64,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        if self.is_proxy_id(id) {
            return self.proxy_run("ownKeys", vec![JsValue::Object(id)], destination, host);
        }
        let keys = self.own_keys(id)?;
        let list = self.array(
            keys.into_iter()
                .map(|(name, _)| Some(name.to_value()))
                .collect(),
        )?;
        Ok(InvocationResult::Value(list))
    }

    // ----- Descriptor records.

    /// The own property as a private null-prototype record, or undefined.
    fn property_record(&mut self, id: u64, name: &Key) -> ResultValue {
        self.receiver_property_charge(id, name, 1)?;
        let Some(property) = self.own_descriptor(id, name)? else {
            return Ok(JsValue::Undefined);
        };
        let value = if let ObjectKind::Arguments {
            environment,
            mapped,
        } = &self.get_object(id)?.kind
            && let Some(binding) = property_index(name).and_then(|index| mapped.get(&index))
        {
            self.name(*environment, binding)
                .unwrap_or(JsValue::Undefined)
        } else {
            property.value
        };
        let record = if property.accessor {
            Record {
                get: Some(property.getter.unwrap_or(JsValue::Undefined)),
                set: Some(property.setter.unwrap_or(JsValue::Undefined)),
                enumerable: Some(property.enumerable),
                configurable: Some(property.configurable),
                ..Record::default()
            }
        } else {
            Record {
                value: Some(value),
                writable: Some(property.writable),
                enumerable: Some(property.enumerable),
                configurable: Some(property.configurable),
                ..Record::default()
            }
        };
        self.write_record(&record, None)
    }

    fn read_record(&mut self, value: &JsValue) -> Result<Option<Record>, Fault> {
        let id = match value {
            JsValue::Undefined => return Ok(None),
            JsValue::Object(id) => *id,
            _ => return Err(invalid().into()),
        };
        let object = self.get_object(id)?;
        let mut record = Record::default();
        let mut work = 1u64;
        for property in &object.properties {
            work += 1;
            let Key::String(name) = &property.key else {
                continue;
            };
            let value = property.value.clone();
            match String::from_utf16_lossy(name).as_str() {
                "value" => record.value = Some(value),
                "writable" => record.writable = Some(value.is_truthy()),
                "get" => record.get = Some(value),
                "set" => record.set = Some(value),
                "enumerable" => record.enumerable = Some(value.is_truthy()),
                "configurable" => record.configurable = Some(value.is_truthy()),
                _ => {}
            }
        }
        self.charge(work)?;
        Ok(Some(record))
    }

    /// Writes the present fields in FromPropertyDescriptor order.
    fn write_record(&mut self, record: &Record, prototype: Option<u64>) -> ResultValue {
        let object = self.object(ObjectKind::Ordinary, prototype)?;
        let JsValue::Object(id) = object else {
            return Err(invalid().into());
        };
        let boolean = |value: Option<bool>| value.map(JsValue::Boolean);
        for (name, value) in [
            ("value", record.value.clone()),
            ("writable", boolean(record.writable)),
            ("get", record.get.clone()),
            ("set", record.set.clone()),
            ("enumerable", boolean(record.enumerable)),
            ("configurable", boolean(record.configurable)),
        ] {
            if let Some(value) = value {
                self.own_set(id, key(name), value)?;
            }
        }
        Ok(object)
    }

    /// IsCompatiblePropertyDescriptor, ECMA-262 §10.1.6.2.
    fn record_compatible(
        &mut self,
        extensible: bool,
        desc: &Record,
        current: Option<&Record>,
    ) -> Result<bool, Fault> {
        let Some(current) = current else {
            return Ok(extensible);
        };
        if current.configurable() {
            return Ok(true);
        }
        if desc.configurable == Some(true)
            || desc
                .enumerable
                .is_some_and(|value| Some(value) != current.enumerable)
        {
            return Ok(false);
        }
        if !desc.accessor() && !desc.data() {
            return Ok(true);
        }
        if desc.accessor() != current.accessor() {
            return Ok(false);
        }
        if current.accessor() {
            for (new, old) in [(&desc.get, &current.get), (&desc.set, &current.set)] {
                if let Some(new) = new
                    && !same_value(new, old.as_ref().unwrap_or(&JsValue::Undefined))
                {
                    return Ok(false);
                }
            }
        } else if current.writable != Some(true) {
            if desc.writable == Some(true) {
                return Ok(false);
            }
            if let Some(value) = &desc.value {
                let old = current.value.clone().unwrap_or(JsValue::Undefined);
                self.charge_same_value(value, &old)?;
                if !same_value(value, &old) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// The items of a private dense list Array.
    fn list_items(&mut self, list: &JsValue) -> Result<Vec<JsValue>, Fault> {
        let JsValue::Object(id) = list else {
            return Err(invalid().into());
        };
        let object = self.get_object(*id)?;
        let ObjectKind::Array(length) = object.kind else {
            return Err(invalid().into());
        };
        let mut items = Vec::with_capacity(length as usize);
        for index in 0..length {
            let name = pkey(&index.to_string());
            items.push(
                Self::object_own_descriptor(object, &name)
                    .map_or(JsValue::Undefined, |property| property.value),
            );
        }
        self.charge(u64::from(length) + 1)?;
        self.charge_bytes(items.len() * std::mem::size_of::<JsValue>())?;
        Ok(items)
    }

    fn list_keys(&mut self, list: &JsValue) -> Result<Vec<Key>, Fault> {
        self.list_items(list)?
            .into_iter()
            .map(|value| self.reflect_converted_key(value))
            .collect()
    }

    fn object_id(value: &JsValue) -> Result<u64, Fault> {
        match value {
            JsValue::Object(id) => Ok(*id),
            JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsException::unsupported(
                "native host objects behind a Proxy are not implemented",
            )
            .into()),
            _ => Err(type_error("Proxy operation target is not an object")),
        }
    }

    fn proxy_operation(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let Some(JsValue::String(operation)) = args.first() else {
            return Err(invalid().into());
        };
        let operation = String::from_utf16(operation).map_err(|_| invalid())?;
        let arg = |index: usize| args.get(index).cloned().unwrap_or(JsValue::Undefined);
        let (a, b, c) = (arg(1), arg(2), arg(3));
        let value = match operation.as_str() {
            "handler" | "target" => {
                let Some(data) = self.proxy_data(&a) else {
                    return Err(invalid().into());
                };
                let Some((target, handler)) = data.pair else {
                    return Err(type_error("Proxy has been revoked"));
                };
                JsValue::Object(if operation == "handler" {
                    handler
                } else {
                    target
                })
            }
            "trap" => match a {
                JsValue::Undefined | JsValue::Null => JsValue::Boolean(false),
                value if self.is_callable(&value) => JsValue::Boolean(true),
                _ => return Err(type_error("Proxy trap is not a function")),
            },
            "isObject" => JsValue::Boolean(is_object(&a)),
            "isUndefined" => JsValue::Boolean(matches!(a, JsValue::Undefined)),
            "isString" => JsValue::Boolean(matches!(a, JsValue::String(_))),
            "isProxy" => JsValue::Boolean(self.proxy_data(&a).is_some()),
            "isCallable" => JsValue::Boolean(self.is_callable(&a)),
            "same" => {
                self.charge_same_value(&a, &b)?;
                JsValue::Boolean(same_value(&a, &b))
            }
            "protoValue" => {
                if !matches!(a, JsValue::Null) && !is_object(&a) {
                    return Err(type_error(
                        "Proxy getPrototypeOf trap returned neither an object nor null",
                    ));
                }
                a
            }
            "requireObject" => {
                if !is_object(&a) {
                    return Err(type_error("Proxy trap result is not an object"));
                }
                a
            }
            "toObject" => {
                if matches!(a, JsValue::Null | JsValue::Undefined) {
                    return Err(type_error("cannot convert null or undefined to object"));
                }
                self.box_value(a)?
            }
            "getPrototypeOf" => {
                return self.internal_get_prototype_of(Self::object_id(&a)?, destination, host);
            }
            "setPrototypeOf" => {
                return self.internal_set_prototype_of(Self::object_id(&a)?, b, destination, host);
            }
            "isExtensible" => {
                return self.internal_is_extensible(Self::object_id(&a)?, destination, host);
            }
            "preventExtensions" => {
                return self.internal_prevent_extensions(Self::object_id(&a)?, destination, host);
            }
            "getOwnProperty" => {
                let name = self.reflect_converted_key(b)?;
                return self.internal_get_own_property(
                    Self::object_id(&a)?,
                    name,
                    destination,
                    host,
                );
            }
            "defineOwnProperty" => {
                let name = self.reflect_converted_key(b)?;
                Self::object_id(&a)?;
                return self.apply_normalized_descriptor(a, name, c, true, destination, host);
            }
            "has" => {
                let name = self.reflect_converted_key(b)?;
                return self.internal_has(Self::object_id(&a)?, name, destination, host);
            }
            "get" => {
                let name = self.reflect_converted_key(b)?;
                return self.receiver_get_property(a, c, name, destination, host);
            }
            "set" => {
                let name = self.reflect_converted_key(b)?;
                return self.receiver_set_property(a, arg(4), name, c, destination, host);
            }
            "delete" => {
                let name = self.reflect_converted_key(b)?;
                return self.internal_delete(Self::object_id(&a)?, name, destination, host);
            }
            "ownKeys" => return self.internal_own_keys(Self::object_id(&a)?, destination, host),
            "call" => {
                let values = self.list_items(&c)?;
                let values = self.copy_arguments(&values)?;
                return self.invoke(a, b, values, destination, false, host);
            }
            "construct" => {
                let values = self.list_items(&b)?;
                let values = self.copy_arguments(&values)?;
                return self.invoke_target(
                    a,
                    JsValue::Undefined,
                    values,
                    destination,
                    Some(c),
                    host,
                );
            }
            "toDescriptor" => {
                let helper = self.normalize_descriptor_helper()?;
                let start = self.builtin("[[descriptor.start]]")?;
                let accessor = self.builtin("[[descriptor.accessor]]")?;
                let finish = self.builtin("[[descriptor.finish]]")?;
                return self.invoke(
                    helper,
                    JsValue::Undefined,
                    vec![a, start, accessor, finish],
                    destination,
                    false,
                    host,
                );
            }
            "toPrimitiveNumber" => {
                let primitive = self.primitive_function()?;
                return self.invoke(
                    primitive,
                    JsValue::Undefined,
                    vec![a, JsValue::string("number")],
                    destination,
                    false,
                    host,
                );
            }
            "toLength" => {
                let JsValue::Number(number) = a else {
                    return Err(invalid().into());
                };
                JsValue::Number(array_like::to_length(number) as f64)
            }
            // FromPropertyDescriptor: a fresh ordinary object for page code.
            "fromRecord" => match self.read_record(&a)? {
                Some(record) => self.write_record(&record, Some(self.object_prototype))?,
                None => JsValue::Undefined,
            },
            "dataRecord" => self.write_record(
                &Record {
                    value: Some(a),
                    writable: Some(true),
                    enumerable: Some(true),
                    configurable: Some(true),
                    ..Record::default()
                },
                None,
            )?,
            "valueRecord" => self.write_record(
                &Record {
                    value: Some(a),
                    ..Record::default()
                },
                None,
            )?,
            "flagsRecord" => {
                // SetIntegrityLevel: {configurable: false} plus writable:false
                // for a frozen data property.
                let current = self.read_record(&a)?.ok_or_else(invalid)?;
                self.write_record(
                    &Record {
                        configurable: Some(false),
                        writable: (b.is_truthy() && !current.accessor()).then_some(false),
                        ..Record::default()
                    },
                    None,
                )?
            }
            "sealRecord" => self.write_record(
                &Record {
                    configurable: Some(false),
                    ..Record::default()
                },
                None,
            )?,
            "contains" => {
                let name = self.reflect_converted_key(b)?;
                JsValue::Boolean(self.list_keys(&a)?.contains(&name))
            }
            "recordEnumerable" => JsValue::Boolean(
                self.read_record(&a)?
                    .is_some_and(|record| record.enumerable == Some(true)),
            ),
            "recordLocked" => {
                // TestIntegrityLevel: true when the property blocks the level.
                let record = self.read_record(&a)?;
                JsValue::Boolean(record.is_some_and(|record| {
                    record.configurable()
                        || (b.is_truthy() && !record.accessor() && record.writable == Some(true))
                }))
            }
            "recordField" => {
                let JsValue::String(field) = &b else {
                    return Err(invalid().into());
                };
                let record = self.read_record(&a)?.ok_or_else(invalid)?;
                match String::from_utf16_lossy(field).as_str() {
                    "get" => record.get.unwrap_or(JsValue::Undefined),
                    "set" => record.set.unwrap_or(JsValue::Undefined),
                    "value" => record.value.unwrap_or(JsValue::Undefined),
                    "accessor" => JsValue::Boolean(record.accessor()),
                    _ => return Err(invalid().into()),
                }
            }
            "receiverWritable" => {
                let record = self.read_record(&a)?.ok_or_else(invalid)?;
                JsValue::Boolean(!record.accessor() && record.writable == Some(true))
            }
            "nonConfigurable" => JsValue::Boolean(
                self.read_record(&a)?
                    .is_some_and(|record| !record.configurable()),
            ),
            // [[GetOwnProperty]] steps 11-16 for an object trap result.
            "checkGetOwn" => {
                let mut result = self.read_record(&b)?.ok_or_else(invalid)?;
                let target = self.read_record(&c)?;
                result.complete();
                if !self.record_compatible(a.is_truthy(), &result, target.as_ref())? {
                    return Err(type_error(
                        "Proxy getOwnPropertyDescriptor trap result is incompatible with the target",
                    ));
                }
                if !result.configurable() {
                    let Some(target) = target.filter(|target| !target.configurable()) else {
                        return Err(type_error(
                            "Proxy reported a non-configurable property that is absent or configurable on the target",
                        ));
                    };
                    if result.writable == Some(false) && target.writable == Some(true) {
                        return Err(type_error(
                            "Proxy reported a non-writable property that is writable on the target",
                        ));
                    }
                }
                self.write_record(&result, None)?
            }
            // A trap hid a property: it must be configurable.
            "checkHidden" => {
                if self
                    .read_record(&a)?
                    .is_some_and(|record| !record.configurable())
                {
                    return Err(type_error(
                        "Proxy trap hid a non-configurable property of the target",
                    ));
                }
                JsValue::Undefined
            }
            // [[DefineOwnProperty]] steps 12-16.
            "checkDefine" => {
                let desc = self.read_record(&b)?.ok_or_else(invalid)?;
                let target = self.read_record(&c)?;
                let setting_false = desc.configurable == Some(false);
                match &target {
                    None => {
                        if !a.is_truthy() {
                            return Err(type_error(
                                "Proxy defineProperty trap added a property to a non-extensible target",
                            ));
                        }
                        if setting_false {
                            return Err(type_error(
                                "Proxy defineProperty trap defined a non-configurable property absent from the target",
                            ));
                        }
                    }
                    Some(current) => {
                        if !self.record_compatible(a.is_truthy(), &desc, Some(current))? {
                            return Err(type_error(
                                "Proxy defineProperty trap accepted an incompatible descriptor",
                            ));
                        }
                        if setting_false && current.configurable() {
                            return Err(type_error(
                                "Proxy defineProperty trap made a configurable target property non-configurable",
                            ));
                        }
                        if !current.accessor()
                            && !current.configurable()
                            && current.writable == Some(true)
                            && desc.writable == Some(false)
                        {
                            return Err(type_error(
                                "Proxy defineProperty trap made a writable target property non-writable",
                            ));
                        }
                    }
                }
                JsValue::Undefined
            }
            // [[Get]] steps 9-10.
            "checkGet" => {
                if let Some(target) = self.read_record(&a)?
                    && !target.configurable()
                {
                    if !target.accessor() && target.writable != Some(true) {
                        let value = target.value.unwrap_or(JsValue::Undefined);
                        self.charge_same_value(&b, &value)?;
                        if !same_value(&b, &value) {
                            return Err(type_error(
                                "Proxy get trap result differs from a non-writable, non-configurable target property",
                            ));
                        }
                    } else if target.accessor()
                        && matches!(target.get, None | Some(JsValue::Undefined))
                        && !matches!(b, JsValue::Undefined)
                    {
                        return Err(type_error(
                            "Proxy get trap returned a value for a non-configurable accessor without a getter",
                        ));
                    }
                }
                JsValue::Undefined
            }
            // [[Set]] steps 10-11.
            "checkSet" => {
                if let Some(target) = self.read_record(&a)?
                    && !target.configurable()
                {
                    if !target.accessor() && target.writable != Some(true) {
                        let value = target.value.unwrap_or(JsValue::Undefined);
                        self.charge_same_value(&b, &value)?;
                        if !same_value(&b, &value) {
                            return Err(type_error(
                                "Proxy set trap changed a non-writable, non-configurable target property",
                            ));
                        }
                    } else if target.accessor()
                        && matches!(target.set, None | Some(JsValue::Undefined))
                    {
                        return Err(type_error(
                            "Proxy set trap accepted a non-configurable accessor without a setter",
                        ));
                    }
                }
                JsValue::Undefined
            }
            "newList" => self.array(Vec::new())?,
            "push" => {
                let JsValue::Object(id) = a else {
                    return Err(invalid().into());
                };
                let ObjectKind::Array(length) = self.get_object(id)?.kind else {
                    return Err(invalid().into());
                };
                self.charge(1)?;
                self.literal_data(id, pkey(&length.to_string()), b, true)?;
                JsValue::Undefined
            }
            "length" => {
                let JsValue::Object(id) = a else {
                    return Err(invalid().into());
                };
                let ObjectKind::Array(length) = self.get_object(id)?.kind else {
                    return Err(invalid().into());
                };
                JsValue::Number(f64::from(length))
            }
            "item" => {
                let (JsValue::Object(id), JsValue::Number(index)) = (&a, &b) else {
                    return Err(invalid().into());
                };
                self.charge(1)?;
                let name = pkey(&(*index as u64).to_string());
                Self::object_own_descriptor(self.get_object(*id)?, &name)
                    .map_or(JsValue::Undefined, |property| property.value)
            }
            // CreateListFromArrayLike element type check for ownKeys.
            "keyValue" => {
                if !matches!(a, JsValue::String(_) | JsValue::Symbol(_)) {
                    return Err(type_error(
                        "Proxy ownKeys trap result contains a value that is not a property key",
                    ));
                }
                a
            }
            // Marks `key` as visited; true when it was already present.
            "seen" => {
                let name = self.reflect_converted_key(b.clone())?;
                let keys = self.list_keys(&a)?;
                if keys.contains(&name) {
                    JsValue::Boolean(true)
                } else {
                    let JsValue::Object(id) = a else {
                        return Err(invalid().into());
                    };
                    self.literal_data(id, pkey(&keys.len().to_string()), b, true)?;
                    JsValue::Boolean(false)
                }
            }
            "filterKeys" => {
                // 0: strings, 1: symbols.
                let symbols = b.is_truthy();
                let items = self
                    .list_items(&a)?
                    .into_iter()
                    .filter(|value| matches!(value, JsValue::Symbol(_)) == symbols)
                    .map(Some)
                    .collect();
                self.array(items)?
            }
            // [[OwnPropertyKeys]] steps 9 and 15-23.
            "checkOwnKeys" => {
                let mut unchecked = self.list_keys(&a)?;
                self.charge((unchecked.len() as u64).saturating_mul(unchecked.len() as u64))?;
                for (index, name) in unchecked.iter().enumerate() {
                    if unchecked[..index].contains(name) {
                        return Err(type_error(
                            "Proxy ownKeys trap result contains duplicate entries",
                        ));
                    }
                }
                let extensible = b.is_truthy();
                let fixed = self.list_keys(&c)?;
                let configurable = self.list_keys(&arg(4))?;
                self.charge(
                    ((fixed.len() + configurable.len()) as u64)
                        .saturating_mul(unchecked.len() as u64 + 1),
                )?;
                if !(extensible && fixed.is_empty()) {
                    for name in &fixed {
                        let Some(at) = unchecked.iter().position(|other| other == name) else {
                            return Err(type_error(
                                "Proxy ownKeys trap result omits a non-configurable target key",
                            ));
                        };
                        unchecked.remove(at);
                    }
                    if !extensible {
                        for name in &configurable {
                            let Some(at) = unchecked.iter().position(|other| other == name) else {
                                return Err(type_error(
                                    "Proxy ownKeys trap result omits a key of a non-extensible target",
                                ));
                            };
                            unchecked.remove(at);
                        }
                        if !unchecked.is_empty() {
                            return Err(type_error(
                                "Proxy ownKeys trap result adds a key to a non-extensible target",
                            ));
                        }
                    }
                }
                JsValue::Undefined
            }
            "jsonShape" => return self.proxy_run("jsonShape", vec![a, b], destination, host),
            // CreateDataProperty: the Boolean result, never a TypeError.
            "createData" => {
                let name = self.reflect_converted_key(b)?;
                Self::object_id(&a)?;
                let record = self.write_record(
                    &Record {
                        value: Some(c),
                        writable: Some(true),
                        enumerable: Some(true),
                        configurable: Some(true),
                        ..Record::default()
                    },
                    None,
                )?;
                return self.apply_normalized_descriptor(a, name, record, true, destination, host);
            }
            "isArray" => return self.proxy_is_array(a).map(InvocationResult::Value),
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(value))
    }

    /// IsArray, ECMA-262 §7.2.2, following Proxy targets.
    pub(super) fn proxy_is_array(&mut self, mut value: JsValue) -> ResultValue {
        for _ in 0..128 {
            self.charge(1)?;
            let JsValue::Object(id) = value else {
                return Ok(JsValue::Boolean(false));
            };
            match &self.get_object(id)?.kind {
                ObjectKind::Array(_) => return Ok(JsValue::Boolean(true)),
                ObjectKind::Proxy(data) => {
                    let Some((target, _)) = data.pair else {
                        return Err(type_error("Proxy has been revoked"));
                    };
                    value = JsValue::Object(target);
                }
                _ => return Ok(JsValue::Boolean(false)),
            }
        }
        Err(JsError::Resource("Proxy target depth exceeded".into()).into())
    }

    /// GetFunctionRealm, ECMA-262 §7.3.24: with one realm only the revoked
    /// Proxy check is observable.
    pub(super) fn proxy_function_realm(&mut self, mut value: JsValue) -> Result<(), Fault> {
        if !self.proxies_exist() {
            return Ok(());
        }
        for _ in 0..128 {
            self.charge(1)?;
            let JsValue::Object(id) = value else {
                return Ok(());
            };
            match &self.get_object(id)?.kind {
                ObjectKind::Proxy(data) => {
                    let Some((target, _)) = data.pair else {
                        return Err(type_error("Proxy has been revoked"));
                    };
                    value = JsValue::Object(target);
                }
                ObjectKind::Bound { target, .. } => value = target.clone(),
                _ => return Ok(()),
            }
        }
        Err(JsError::Resource("Proxy target depth exceeded".into()).into())
    }

    fn proxy_helper(&mut self, name: &'static str) -> Result<JsValue, JsError> {
        if let Some((_, helper)) = self.proxies.helpers.iter().find(|(key, _)| *key == name) {
            return Ok(helper.clone());
        }
        let (params, asm) = Self::proxy_helper_code(name)?;
        let mut parameters: Vec<String> = params.iter().map(|name| (*name).into()).collect();
        parameters.push("intrinsic".into());
        self.charge_bytes(std::mem::size_of::<(&str, JsValue)>())?;
        let helper = self.save_helper(
            format!("[[Proxy:{name}]]"),
            parameters,
            asm.code,
            asm.next + 1,
        )?;
        self.proxies.helpers.push((name, helper.clone()));
        Ok(helper)
    }

    fn proxy_helper_code(name: &str) -> Result<(&'static [&'static str], Asm), JsError> {
        fn begin(params: &'static [&'static str]) -> (&'static [&'static str], Asm) {
            let mut all = params.to_vec();
            all.push("intrinsic");
            (params, Asm::new(&all))
        }
        Ok(match name {
            "getPrototypeOf" => {
                let (params, mut a) = begin(&["proxy"]);
                let (handler, target, trap, absent) = a.trap(0, "getPrototypeOf");
                let result = a.call(trap, handler, &[target]);
                a.op("protoValue", &[result]);
                let extensible = a.op("isExtensible", &[target]);
                let fixed = a.unless(extensible);
                a.ret(result);
                a.land(fixed);
                let actual = a.op("getPrototypeOf", &[target]);
                let same = a.op("same", &[result, actual]);
                let differs = a.unless(same);
                a.ret(result);
                a.land(differs);
                a.throw("Proxy getPrototypeOf trap result differs from the prototype of a non-extensible target");
                a.land(absent);
                let actual = a.op("getPrototypeOf", &[target]);
                a.ret(actual);
                (params, a)
            }
            "setPrototypeOf" => {
                let (params, mut a) = begin(&["proxy", "prototype"]);
                let (handler, target, trap, absent) = a.trap(0, "setPrototypeOf");
                let result = a.call(trap, handler, &[target, 1]);
                let refused = a.unless(result);
                let extensible = a.op("isExtensible", &[target]);
                let fixed = a.unless(extensible);
                a.ret_bool(true);
                a.land(fixed);
                let actual = a.op("getPrototypeOf", &[target]);
                let same = a.op("same", &[1, actual]);
                let differs = a.unless(same);
                a.ret_bool(true);
                a.land(differs);
                a.throw(
                    "Proxy setPrototypeOf trap changed the prototype of a non-extensible target",
                );
                a.land(refused);
                a.ret_bool(false);
                a.land(absent);
                let actual = a.op("setPrototypeOf", &[target, 1]);
                a.ret(actual);
                (params, a)
            }
            "isExtensible" => {
                let (params, mut a) = begin(&["proxy"]);
                let (handler, target, trap, absent) = a.trap(0, "isExtensible");
                let result = a.call(trap, handler, &[target]);
                let result = a.not(result);
                let result = a.not(result);
                let actual = a.op("isExtensible", &[target]);
                let same = a.binary(B::StrictEqual, result, actual);
                let differs = a.unless(same);
                a.ret(result);
                a.land(differs);
                a.throw("Proxy isExtensible trap result differs from the target");
                a.land(absent);
                let actual = a.op("isExtensible", &[target]);
                a.ret(actual);
                (params, a)
            }
            "preventExtensions" => {
                let (params, mut a) = begin(&["proxy"]);
                let (handler, target, trap, absent) = a.trap(0, "preventExtensions");
                let result = a.call(trap, handler, &[target]);
                let refused = a.unless(result);
                let extensible = a.op("isExtensible", &[target]);
                let fine = a.unless(extensible);
                a.throw("Proxy preventExtensions trap reported success for an extensible target");
                a.land(fine);
                a.ret_bool(true);
                a.land(refused);
                a.ret_bool(false);
                a.land(absent);
                let actual = a.op("preventExtensions", &[target]);
                a.ret(actual);
                (params, a)
            }
            "getOwnProperty" => {
                let (params, mut a) = begin(&["proxy", "key"]);
                let (handler, target, trap, absent) = a.trap(0, "getOwnPropertyDescriptor");
                let result = a.call(trap, handler, &[target, 1]);
                let is_object = a.op("isObject", &[result]);
                let not_object = a.unless(is_object);
                let current = a.op("getOwnProperty", &[target, 1]);
                let extensible = a.op("isExtensible", &[target]);
                let record = a.op("toDescriptor", &[result]);
                let checked = a.op("checkGetOwn", &[extensible, record, current]);
                a.ret(checked);
                a.land(not_object);
                let is_undefined = a.op("isUndefined", &[result]);
                let bad = a.unless(is_undefined);
                let current = a.op("getOwnProperty", &[target, 1]);
                let none = a.op("isUndefined", &[current]);
                let exists = a.unless(none);
                a.ret(a.undefined);
                a.land(exists);
                a.op("checkHidden", &[current]);
                let extensible = a.op("isExtensible", &[target]);
                let fixed = a.unless(extensible);
                a.ret(a.undefined);
                a.land(fixed);
                a.throw(
                    "Proxy getOwnPropertyDescriptor trap hid a property of a non-extensible target",
                );
                a.land(bad);
                a.throw(
                    "Proxy getOwnPropertyDescriptor trap returned neither an object nor undefined",
                );
                a.land(absent);
                let actual = a.op("getOwnProperty", &[target, 1]);
                a.ret(actual);
                (params, a)
            }
            "defineOwnProperty" => {
                let (params, mut a) = begin(&["proxy", "key", "record"]);
                let (handler, target, trap, absent) = a.trap(0, "defineProperty");
                let descriptor = a.op("fromRecord", &[2]);
                let result = a.call(trap, handler, &[target, 1, descriptor]);
                let refused = a.unless(result);
                let current = a.op("getOwnProperty", &[target, 1]);
                let extensible = a.op("isExtensible", &[target]);
                a.op("checkDefine", &[extensible, 2, current]);
                a.ret_bool(true);
                a.land(refused);
                a.ret_bool(false);
                a.land(absent);
                let actual = a.op("defineOwnProperty", &[target, 1, 2]);
                a.ret(actual);
                (params, a)
            }
            "has" => {
                let (params, mut a) = begin(&["proxy", "key"]);
                let (handler, target, trap, absent) = a.trap(0, "has");
                let result = a.call(trap, handler, &[target, 1]);
                let hidden = a.unless(result);
                a.ret_bool(true);
                a.land(hidden);
                let current = a.op("getOwnProperty", &[target, 1]);
                let none = a.op("isUndefined", &[current]);
                let exists = a.unless(none);
                a.ret_bool(false);
                a.land(exists);
                a.op("checkHidden", &[current]);
                let extensible = a.op("isExtensible", &[target]);
                let fixed = a.unless(extensible);
                a.ret_bool(false);
                a.land(fixed);
                a.throw("Proxy has trap hid a property of a non-extensible target");
                a.land(absent);
                let actual = a.op("has", &[target, 1]);
                a.ret(actual);
                (params, a)
            }
            "get" => {
                let (params, mut a) = begin(&["proxy", "key", "receiver"]);
                let (handler, target, trap, absent) = a.trap(0, "get");
                let result = a.call(trap, handler, &[target, 1, 2]);
                let current = a.op("getOwnProperty", &[target, 1]);
                a.op("checkGet", &[current, result]);
                a.ret(result);
                a.land(absent);
                let actual = a.op("get", &[target, 1, 2]);
                a.ret(actual);
                (params, a)
            }
            "set" => {
                let (params, mut a) = begin(&["proxy", "key", "value", "receiver"]);
                let (handler, target, trap, absent) = a.trap(0, "set");
                let result = a.call(trap, handler, &[target, 1, 2, 3]);
                let refused = a.unless(result);
                let current = a.op("getOwnProperty", &[target, 1]);
                a.op("checkSet", &[current, 2]);
                a.ret_bool(true);
                a.land(refused);
                a.ret_bool(false);
                a.land(absent);
                let actual = a.op("set", &[target, 1, 2, 3]);
                a.ret(actual);
                (params, a)
            }
            "delete" => {
                let (params, mut a) = begin(&["proxy", "key"]);
                let (handler, target, trap, absent) = a.trap(0, "deleteProperty");
                let result = a.call(trap, handler, &[target, 1]);
                let refused = a.unless(result);
                let current = a.op("getOwnProperty", &[target, 1]);
                let none = a.op("isUndefined", &[current]);
                let exists = a.unless(none);
                a.ret_bool(true);
                a.land(exists);
                a.op("checkHidden", &[current]);
                let extensible = a.op("isExtensible", &[target]);
                let fixed = a.unless(extensible);
                a.ret_bool(true);
                a.land(fixed);
                a.throw("Proxy deleteProperty trap deleted a property of a non-extensible target");
                a.land(refused);
                a.ret_bool(false);
                a.land(absent);
                let actual = a.op("delete", &[target, 1]);
                a.ret(actual);
                (params, a)
            }
            "ownKeys" => {
                let (params, mut a) = begin(&["proxy"]);
                let (handler, target, trap, absent) = a.trap(0, "ownKeys");
                let result = a.call(trap, handler, &[target]);
                // CreateListFromArrayLike(result, « String, Symbol »).
                a.op("requireObject", &[result]);
                let length = a.get_named(result, "length");
                let length = a.op("toPrimitiveNumber", &[length]);
                let number = a.reg();
                a.code.push(I::Unary {
                    dst: number,
                    op: JsUnaryOp::Plus,
                    value: length,
                });
                let length = a.op("toLength", &[number]);
                let list = a.op("newList", &[]);
                let index = a.number(0.0);
                let one = a.number(1.0);
                let start = a.at();
                let more = a.binary(B::Less, index, length);
                let done = a.unless(more);
                let item = a.get(result, index);
                a.op("keyValue", &[item]);
                a.op("push", &[list, item]);
                a.code.push(I::Binary {
                    dst: index,
                    op: B::Add,
                    left: index,
                    right: one,
                });
                a.jump_to(start);
                a.land(done);
                let extensible = a.op("isExtensible", &[target]);
                let keys = a.op("ownKeys", &[target]);
                let fixed = a.op("newList", &[]);
                let configurable = a.op("newList", &[]);
                let (at, name, start, exit) = a.each(keys);
                let current = a.op("getOwnProperty", &[target, name]);
                let locked = a.op("nonConfigurable", &[current]);
                let open = a.unless(locked);
                a.op("push", &[fixed, name]);
                let join = a.jump();
                a.land(open);
                a.op("push", &[configurable, name]);
                a.land(join);
                a.next(at, start, exit);
                a.op("checkOwnKeys", &[list, extensible, fixed, configurable]);
                a.ret(list);
                a.land(absent);
                let actual = a.op("ownKeys", &[target]);
                a.ret(actual);
                (params, a)
            }
            "call" => {
                let (params, mut a) = begin(&["proxy", "receiver", "list"]);
                let (handler, target, trap, absent) = a.trap(0, "apply");
                let result = a.call(trap, handler, &[target, 1, 2]);
                a.ret(result);
                a.land(absent);
                let actual = a.op("call", &[target, 1, 2]);
                a.ret(actual);
                (params, a)
            }
            "construct" => {
                let (params, mut a) = begin(&["proxy", "list", "newTarget"]);
                let (handler, target, trap, absent) = a.trap(0, "construct");
                let result = a.call(trap, handler, &[target, 1, 2]);
                let is_object = a.op("isObject", &[result]);
                let bad = a.unless(is_object);
                a.ret(result);
                a.land(bad);
                a.throw("Proxy construct trap result is not an object");
                a.land(absent);
                let actual = a.op("construct", &[target, 1, 2]);
                a.ret(actual);
                (params, a)
            }
            // OrdinarySetWithOwnDescriptor steps 2.b-2.e for a Proxy Receiver.
            "setReceiver" => {
                let (params, mut a) = begin(&["receiver", "key", "value"]);
                let existing = a.op("getOwnProperty", &[0, 1]);
                let none = a.op("isUndefined", &[existing]);
                let exists = a.unless(none);
                let record = a.op("dataRecord", &[2]);
                let result = a.op("defineOwnProperty", &[0, 1, record]);
                a.ret(result);
                a.land(exists);
                let writable = a.op("receiverWritable", &[existing]);
                let refused = a.unless(writable);
                let record = a.op("valueRecord", &[2]);
                let result = a.op("defineOwnProperty", &[0, 1, record]);
                a.ret(result);
                a.land(refused);
                a.ret_bool(false);
                (params, a)
            }
            // PutValue: a false [[Set]] result throws in strict code.
            "assign" => {
                let (params, mut a) = begin(&["object", "key", "value", "receiver", "strict"]);
                let result = a.op("set", &[0, 1, 2, 3]);
                let refused = a.unless(result);
                a.ret(a.undefined);
                a.land(refused);
                let sloppy = a.unless(4);
                a.throw("Proxy set trap rejected the assignment");
                a.land(sloppy);
                a.ret(a.undefined);
                (params, a)
            }
            "remove" => {
                let (params, mut a) = begin(&["object", "key", "strict"]);
                let result = a.op("delete", &[0, 1]);
                let refused = a.unless(result);
                a.ret_bool(true);
                a.land(refused);
                let sloppy = a.unless(2);
                a.throw("Proxy deleteProperty trap rejected the deletion");
                a.land(sloppy);
                a.ret_bool(false);
                (params, a)
            }
            // Throwing completions of Object.* over the Boolean internal result.
            "defineOrThrow" => {
                let (params, mut a) = begin(&["object", "key", "record"]);
                let result = a.op("defineOwnProperty", &[0, 1, 2]);
                let refused = a.unless(result);
                a.ret(0);
                a.land(refused);
                a.throw("property definition was rejected");
                (params, a)
            }
            "setPrototypeOrThrow" => {
                let (params, mut a) = begin(&["object", "prototype"]);
                let result = a.op("setPrototypeOf", &[0, 1]);
                let refused = a.unless(result);
                a.ret(0);
                a.land(refused);
                a.throw("prototype change was rejected");
                (params, a)
            }
            "preventOrThrow" => {
                let (params, mut a) = begin(&["object"]);
                let result = a.op("preventExtensions", &[0]);
                let refused = a.unless(result);
                a.ret(0);
                a.land(refused);
                a.throw("extension prevention was rejected");
                (params, a)
            }
            "describe" => {
                let (params, mut a) = begin(&["object", "key"]);
                let record = a.op("getOwnProperty", &[0, 1]);
                let descriptor = a.op("fromRecord", &[record]);
                a.ret(descriptor);
                (params, a)
            }
            "hasOwn" => {
                let (params, mut a) = begin(&["object", "key"]);
                a.code.push(I::ToPropertyKey { dst: 1, value: 1 });
                let record = a.op("getOwnProperty", &[0, 1]);
                let none = a.op("isUndefined", &[record]);
                let result = a.not(none);
                a.ret(result);
                (params, a)
            }
            "isEnumerable" => {
                let (params, mut a) = begin(&["object", "key"]);
                a.code.push(I::ToPropertyKey { dst: 1, value: 1 });
                let record = a.op("getOwnProperty", &[0, 1]);
                let result = a.op("recordEnumerable", &[record]);
                a.ret(result);
                (params, a)
            }
            // HasProperty after ToPropertyKey, for the `in` operator.
            "in" => {
                let (params, mut a) = begin(&["key", "object"]);
                a.code.push(I::ToPropertyKey { dst: 0, value: 0 });
                let result = a.op("has", &[1, 0]);
                a.ret(result);
                (params, a)
            }
            // OrdinaryHasInstance step 6 and Object.prototype.isPrototypeOf.
            "inChain" => {
                let (params, mut a) = begin(&["object", "prototype"]);
                let current = a.reg();
                a.mov(current, 0);
                let null = a.constant(C::Null);
                let start = a.at();
                a.op_into(current, "getPrototypeOf", &[current]);
                let ended = a.binary(B::StrictEqual, current, null);
                let more = a.unless(ended);
                a.ret_bool(false);
                a.land(more);
                let same = a.binary(B::StrictEqual, current, 1);
                let differs = a.unless(same);
                a.ret_bool(true);
                a.land(differs);
                a.jump_to(start);
                (params, a)
            }
            // Own keys filtered to Strings (kind 0) or Symbols (kind 1).
            "keysOfKind" => {
                let (params, mut a) = begin(&["object", "kind"]);
                let keys = a.op("ownKeys", &[0]);
                let result = a.op("filterKeys", &[keys, 1]);
                a.ret(result);
                (params, a)
            }
            // EnumerableOwnProperties: kind 0 keys, 1 values, 2 entries.
            "enumerableOwn" => {
                let (params, mut a) = begin(&["object", "kind"]);
                let keys = a.op("ownKeys", &[0]);
                let result = a.op("newList", &[]);
                let zero = a.number(0.0);
                let one = a.number(1.0);
                let (at, name, start, exit) = a.each(keys);
                let is_string = a.op("isString", &[name]);
                let skip_symbol = a.unless(is_string);
                let record = a.op("getOwnProperty", &[0, name]);
                let enumerable = a.op("recordEnumerable", &[record]);
                let skip_hidden = a.unless(enumerable);
                let wants_keys = a.binary(B::StrictEqual, 1, zero);
                let not_keys = a.unless(wants_keys);
                a.op("push", &[result, name]);
                let join_keys = a.jump();
                a.land(not_keys);
                let value = a.get(0, name);
                let wants_values = a.binary(B::StrictEqual, 1, one);
                let not_values = a.unless(wants_values);
                a.op("push", &[result, value]);
                let join_values = a.jump();
                a.land(not_values);
                let entry = a.reg();
                a.code.push(I::Array {
                    dst: entry,
                    items: vec![Some(name), Some(value)],
                });
                a.op("push", &[result, entry]);
                a.land(join_keys);
                a.land(join_values);
                a.land(skip_symbol);
                a.land(skip_hidden);
                a.next(at, start, exit);
                a.ret(result);
                (params, a)
            }
            // EnumerateObjectProperties snapshot for for-in.
            "forIn" => {
                let (params, mut a) = begin(&["object"]);
                let result = a.op("newList", &[]);
                let visited = a.op("newList", &[]);
                let current = a.reg();
                a.mov(current, 0);
                let null = a.constant(C::Null);
                let outer = a.at();
                let keys = a.op("ownKeys", &[current]);
                let (at, name, start, exit) = a.each(keys);
                let is_string = a.op("isString", &[name]);
                let skip_symbol = a.unless(is_string);
                let record = a.op("getOwnProperty", &[current, name]);
                let none = a.op("isUndefined", &[record]);
                let exists = a.unless(none);
                let skip_missing = a.jump();
                a.land(exists);
                let seen = a.op("seen", &[visited, name]);
                let fresh = a.unless(seen);
                let skip_seen = a.jump();
                a.land(fresh);
                let enumerable = a.op("recordEnumerable", &[record]);
                let skip_hidden = a.unless(enumerable);
                a.op("push", &[result, name]);
                a.land(skip_symbol);
                a.land(skip_missing);
                a.land(skip_seen);
                a.land(skip_hidden);
                a.next(at, start, exit);
                a.op_into(current, "getPrototypeOf", &[current]);
                let ended = a.binary(B::StrictEqual, current, null);
                let more = a.unless(ended);
                a.ret(result);
                a.land(more);
                a.jump_to(outer);
                (params, a)
            }
            "describeAll" => {
                let (params, mut a) = begin(&["object"]);
                let keys = a.op("ownKeys", &[0]);
                let result = a.reg();
                a.code.push(I::Object { dst: result });
                let (at, name, start, exit) = a.each(keys);
                let record = a.op("getOwnProperty", &[0, name]);
                let descriptor = a.op("fromRecord", &[record]);
                let none = a.op("isUndefined", &[descriptor]);
                let exists = a.unless(none);
                let skip = a.jump();
                a.land(exists);
                a.code.push(I::DefineDataProperty {
                    object: result,
                    key: name,
                    value: descriptor,
                });
                a.land(skip);
                a.next(at, start, exit);
                a.ret(result);
                (params, a)
            }
            // Object.prototype.toString for a Proxy receiver.
            "toStringTag" => {
                let (params, mut a) = begin(&["object", "symbol"]);
                let tag = a.reg();
                let is_array = a.op("isArray", &[0]);
                let not_array = a.unless(is_array);
                let text = a.string("Array");
                a.mov(tag, text);
                let join_array = a.jump();
                a.land(not_array);
                let callable = a.op("isCallable", &[0]);
                let plain = a.unless(callable);
                let text = a.string("Function");
                a.mov(tag, text);
                let join_function = a.jump();
                a.land(plain);
                let text = a.string("Object");
                a.mov(tag, text);
                a.land(join_array);
                a.land(join_function);
                let custom = a.get(0, 1);
                let is_string = a.op("isString", &[custom]);
                let keep = a.unless(is_string);
                a.mov(tag, custom);
                a.land(keep);
                let open = a.string("[object ");
                let close = a.string("]");
                let text = a.binary(B::Add, open, tag);
                let text = a.binary(B::Add, text, close);
                a.ret(text);
                (params, a)
            }
            // SetIntegrityLevel, ECMA-262 §7.3.15.
            "setIntegrity" => {
                let (params, mut a) = begin(&["object", "frozen"]);
                let status = a.op("preventExtensions", &[0]);
                let refused = a.unless(status);
                let keys = a.op("ownKeys", &[0]);
                let record = a.reg();
                let (at, name, start, exit) = a.each(keys);
                let sealing = a.unless(1);
                let current = a.op("getOwnProperty", &[0, name]);
                let none = a.op("isUndefined", &[current]);
                let exists = a.unless(none);
                let skip = a.jump();
                a.land(exists);
                a.op_into(record, "flagsRecord", &[current, 1]);
                let join = a.jump();
                a.land(sealing);
                a.op_into(record, "sealRecord", &[]);
                a.land(join);
                let defined = a.op("defineOwnProperty", &[0, name, record]);
                let rejected = a.unless(defined);
                a.land(skip);
                a.next(at, start, exit);
                a.ret(0);
                a.land(refused);
                a.land(rejected);
                a.throw("object integrity level change was rejected");
                (params, a)
            }
            // TestIntegrityLevel, ECMA-262 §7.3.16.
            "testIntegrity" => {
                let (params, mut a) = begin(&["object", "frozen"]);
                let extensible = a.op("isExtensible", &[0]);
                let fixed = a.unless(extensible);
                a.ret_bool(false);
                a.land(fixed);
                let keys = a.op("ownKeys", &[0]);
                let (at, name, start, exit) = a.each(keys);
                let current = a.op("getOwnProperty", &[0, name]);
                let open = a.op("recordLocked", &[current, 1]);
                let locked = a.unless(open);
                a.ret_bool(false);
                a.land(locked);
                a.next(at, start, exit);
                a.ret_bool(true);
                (params, a)
            }
            // Object.assign with a Proxy target chain or Proxy sources.
            "assignAll" => {
                let (params, mut a) = begin(&["target", "sources"]);
                let (outer_at, source, outer_start, outer_exit) = a.each(1);
                let null = a.constant(C::Null);
                let is_null = a.binary(B::Equal, source, null);
                let present = a.unless(is_null);
                let skip_source = a.jump();
                a.land(present);
                let from = a.op("toObject", &[source]);
                let keys = a.op("ownKeys", &[from]);
                let (at, name, start, exit) = a.each(keys);
                let record = a.op("getOwnProperty", &[from, name]);
                let enumerable = a.op("recordEnumerable", &[record]);
                let hidden = a.unless(enumerable);
                let value = a.get(from, name);
                a.code.push(I::SetProperty {
                    object: 0,
                    key: name,
                    value,
                });
                a.land(hidden);
                a.next(at, start, exit);
                a.land(skip_source);
                a.next(outer_at, outer_start, outer_exit);
                a.ret(0);
                (params, a)
            }
            // ObjectDefineProperties with a Proxy property map.
            "defineAll" => {
                let (params, mut a) = begin(&["target", "properties"]);
                let keys = a.op("ownKeys", &[1]);
                let names = a.op("newList", &[]);
                let records = a.op("newList", &[]);
                let (at, name, start, exit) = a.each(keys);
                let record = a.op("getOwnProperty", &[1, name]);
                let enumerable = a.op("recordEnumerable", &[record]);
                let hidden = a.unless(enumerable);
                let descriptor = a.get(1, name);
                let normalized = a.op("toDescriptor", &[descriptor]);
                a.op("push", &[names, name]);
                a.op("push", &[records, normalized]);
                a.land(hidden);
                a.next(at, start, exit);
                let (at, name, start, exit) = a.each(names);
                let record = a.op("item", &[records, at]);
                let defined = a.op("defineOwnProperty", &[0, name, record]);
                let rejected = a.unless(defined);
                a.next(at, start, exit);
                a.ret(0);
                a.land(rejected);
                a.throw("property definition was rejected");
                (params, a)
            }
            // CopyDataProperties with an excluded-key list.
            "copyData" => {
                let (params, mut a) = begin(&["target", "source", "excluded"]);
                let from = a.op("toObject", &[1]);
                let keys = a.op("ownKeys", &[from]);
                let (at, name, start, exit) = a.each(keys);
                let excluded = a.op("contains", &[2, name]);
                let included = a.unless(excluded);
                let skip = a.jump();
                a.land(included);
                let record = a.op("getOwnProperty", &[from, name]);
                let enumerable = a.op("recordEnumerable", &[record]);
                let hidden = a.unless(enumerable);
                let value = a.get(from, name);
                a.code.push(I::DefineDataProperty {
                    object: 0,
                    key: name,
                    value,
                });
                a.land(skip);
                a.land(hidden);
                a.next(at, start, exit);
                a.ret(0);
                (params, a)
            }
            // Annex B `__proto__` setter: a false result throws.
            "setPrototypeLegacy" => {
                let (params, mut a) = begin(&["object", "prototype"]);
                let result = a.op("setPrototypeOf", &[0, 1]);
                let refused = a.unless(result);
                a.ret(a.undefined);
                a.land(refused);
                a.throw("prototype change was rejected");
                (params, a)
            }
            // CreateDataPropertyOrThrow.
            "createData" => {
                let (params, mut a) = begin(&["object", "key", "value"]);
                let record = a.op("dataRecord", &[2]);
                let defined = a.op("defineOwnProperty", &[0, 1, record]);
                let rejected = a.unless(defined);
                a.ret(a.undefined);
                a.land(rejected);
                a.throw("property definition was rejected");
                (params, a)
            }
            // Annex B __lookupGetter__ / __lookupSetter__ over a Proxy chain.
            "lookupAccessor" => {
                let (params, mut a) = begin(&["object", "key", "setter"]);
                let current = a.reg();
                a.mov(current, 0);
                let null = a.constant(C::Null);
                let start = a.at();
                let record = a.op("getOwnProperty", &[current, 1]);
                let none = a.op("isUndefined", &[record]);
                let found = a.unless(none);
                a.op_into(current, "getPrototypeOf", &[current]);
                let ended = a.binary(B::StrictEqual, current, null);
                let more = a.unless(ended);
                a.ret(a.undefined);
                a.land(more);
                a.jump_to(start);
                a.land(found);
                let field = a.string("accessor");
                let accessor = a.op("recordField", &[record, field]);
                let data = a.unless(accessor);
                let wants_setter = a.unless(2);
                let field = a.string("set");
                let value = a.op("recordField", &[record, field]);
                a.ret(value);
                a.land(wants_setter);
                let field = a.string("get");
                let value = a.op("recordField", &[record, field]);
                a.ret(value);
                a.land(data);
                a.ret(a.undefined);
                (params, a)
            }
            // IsArray with LengthOfArrayLike, or EnumerableOwnProperties keys.
            "jsonShape" => {
                let (params, mut a) = begin(&["object", "keys"]);
                let list = a.op("newList", &[]);
                let is_array = a.op("isArray", &[0]);
                a.op("push", &[list, is_array]);
                let plain = a.unless(is_array);
                let length = a.get_named(0, "length");
                let length = a.op("toPrimitiveNumber", &[length]);
                let number = a.reg();
                a.code.push(I::Unary {
                    dst: number,
                    op: JsUnaryOp::Plus,
                    value: length,
                });
                let length = a.op("toLength", &[number]);
                a.op("push", &[list, length]);
                a.ret(list);
                a.land(plain);
                let skip_keys = a.unless(1);
                let keys = a.op("ownKeys", &[0]);
                let (at, name, start, exit) = a.each(keys);
                let is_string = a.op("isString", &[name]);
                let skip_symbol = a.unless(is_string);
                let record = a.op("getOwnProperty", &[0, name]);
                let enumerable = a.op("recordEnumerable", &[record]);
                let skip_hidden = a.unless(enumerable);
                a.op("push", &[list, name]);
                a.land(skip_symbol);
                a.land(skip_hidden);
                a.next(at, start, exit);
                a.land(skip_keys);
                a.ret(list);
                (params, a)
            }
            _ => return Err(invalid()),
        })
    }
}
