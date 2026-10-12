//! Class element records, lexical private identities and stackless initialization.
//! Private entries are independent of ordinary properties and extensibility.
use super::*;
use JsInstruction as I;

#[derive(Clone, Debug)]
pub(super) enum PrivateKind {
    Field(JsValue),
    Method(JsValue),
    Accessor {
        get: Option<JsValue>,
        set: Option<JsValue>,
    },
}
#[derive(Clone, Debug)]
pub(super) struct PrivateElement {
    name: u64,
    kind: PrivateKind,
}
impl PrivateElement {
    fn bytes(&self) -> usize {
        match &self.kind {
            PrivateKind::Field(v) | PrivateKind::Method(v) => value_bytes(v),
            PrivateKind::Accessor { get, set } => get.iter().chain(set).map(value_bytes).sum(),
        }
    }
    fn trace(&self, out: &mut Vec<u64>) {
        out.push(self.name);
        let mut visit = |value: &JsValue| {
            if let JsValue::Object(id) = value {
                out.push(*id);
            }
        };
        match &self.kind {
            PrivateKind::Field(v) | PrivateKind::Method(v) => visit(v),
            PrivateKind::Accessor { get, set } => {
                for v in get.iter().chain(set) {
                    visit(v);
                }
            }
        }
    }
}
#[derive(Clone, Debug, Default)]
pub(super) struct ObjectData {
    private: Vec<PrivateElement>,
    elements: Option<u64>,
    initializer: bool,
}
impl ObjectData {
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.private.capacity() * std::mem::size_of::<PrivateElement>()
            + self
                .private
                .iter()
                .map(PrivateElement::bytes)
                .sum::<usize>()
    }
    pub(super) fn trace(&self, out: &mut Vec<u64>) {
        out.extend(self.elements);
        for entry in &self.private {
            entry.trace(out);
        }
    }
    pub(super) fn is_initializer(&self) -> bool {
        self.initializer
    }
}
#[derive(Clone, Debug)]
enum FieldKey {
    Public(Key),
    Private(u64),
}
#[derive(Clone, Debug)]
enum Element {
    Field {
        key: FieldKey,
        initializer: Option<JsValue>,
        is_static: bool,
    },
    Block(JsValue),
    Method {
        element: PrivateElement,
        is_static: bool,
    },
}
impl Element {
    fn bytes(&self) -> usize {
        match self {
            Self::Field {
                key, initializer, ..
            } => {
                let bytes = match key {
                    FieldKey::Public(key) => key.owned_bytes(),
                    FieldKey::Private(_) => 0,
                };
                bytes + initializer.as_ref().map_or(0, value_bytes)
            }
            Self::Block(v) => value_bytes(v),
            Self::Method { element, .. } => element.bytes(),
        }
    }
    fn trace(&self, out: &mut Vec<u64>) {
        match self {
            Self::Field {
                key, initializer, ..
            } => {
                if let FieldKey::Private(id) = key {
                    out.push(*id);
                }
                if let Some(JsValue::Object(id)) = initializer {
                    out.push(*id);
                }
            }
            Self::Block(JsValue::Object(id)) => out.push(*id),
            Self::Method { element, .. } => element.trace(out),
            _ => {}
        }
    }
}
#[derive(Clone, Debug, Default)]
pub(super) struct Elements {
    records: Vec<Element>,
    ready: bool,
}
impl Elements {
    pub(super) fn bytes(&self) -> usize {
        self.records.capacity() * std::mem::size_of::<Element>()
            + self.records.iter().map(Element::bytes).sum::<usize>()
    }
    pub(super) fn trace(&self, out: &mut Vec<u64>) {
        for e in &self.records {
            e.trace(out);
        }
    }
}
fn invalid() -> JsError {
    JsError::Verification("invalid class element operation".into())
}
fn overflow() -> JsError {
    JsError::Resource("class element storage exhausted".into())
}
fn object_id(value: &JsValue) -> Result<u64, Fault> {
    match value {
        JsValue::Object(id) => Ok(*id),
        JsValue::HostObject(_) | JsValue::HostFunction(_) => Err(JsException::unsupported(
            "native private elements and class field definitions are unavailable",
        )
        .into()),
        _ => Err(JsException::type_error("private element receiver is not an object").into()),
    }
}
impl JsRuntime {
    fn ensure_class_data(&mut self, id: u64) -> Result<(), JsError> {
        if self.get_object(id)?.class_data.is_none() {
            self.charge_bytes(std::mem::size_of::<ObjectData>())?;
            self.get_object_mut(id)?.class_data = Some(Box::default());
        }
        Ok(())
    }
    fn elements(&self, id: u64) -> Result<&Elements, JsError> {
        match self.heap.get(&id) {
            Some(HeapEntry::ClassElements(v)) => Ok(v),
            _ => Err(invalid()),
        }
    }
    fn elements_mut(&mut self, id: u64) -> Result<&mut Elements, JsError> {
        match self.heap.get_mut(&id) {
            Some(HeapEntry::ClassElements(v)) => Ok(v),
            _ => Err(invalid()),
        }
    }
    fn class_records(&self, class: u64) -> Result<Option<u64>, JsError> {
        let object = self.get_object(class)?;
        if !matches!(
            object.kind,
            ObjectKind::Function {
                class_derived: Some(_),
                ..
            }
        ) {
            return Err(invalid());
        }
        Ok(object.class_data.as_ref().and_then(|data| data.elements))
    }
    fn class_records_mut(&mut self, class: u64) -> Result<u64, JsError> {
        if let Some(id) = self.class_records(class)? {
            return Ok(id);
        }
        self.ensure_class_data(class)?;
        let id = self.allocate(HeapEntry::ClassElements(Elements::default()))?;
        self.get_object_mut(class)?
            .class_data
            .as_mut()
            .expect("class data")
            .elements = Some(id);
        Ok(id)
    }
    fn append_class_element(&mut self, class: u64, element: Element) -> Result<(), JsError> {
        let id = self.class_records_mut(class)?;
        let state = self.elements(id)?;
        if state.ready {
            return Err(invalid());
        }
        let (len, old) = (state.records.len(), state.records.capacity());
        self.charge(1)?;
        self.charge_bytes(element.bytes())?;
        if len == old {
            let cap = old.saturating_mul(2).max(4);
            let bytes = cap
                .checked_mul(std::mem::size_of::<Element>())
                .ok_or_else(overflow)?;
            self.charge_bytes(bytes)?;
            self.elements_mut(id)?
                .records
                .try_reserve_exact(cap - len)
                .map_err(|_| overflow())?;
            let actual = self.elements(id)?.records.capacity();
            self.charge_bytes(actual.saturating_sub(cap) * std::mem::size_of::<Element>())?;
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(old * std::mem::size_of::<Element>())
                .ok_or_else(invalid)?;
        }
        self.elements_mut(id)?.records.push(element);
        Ok(())
    }
    pub(super) fn enter_private_scope(&mut self, names: Vec<String>) -> Result<(), Fault> {
        if self.frames.last().expect("frame").scopes.len() >= 256 {
            return Err(JsError::Resource("lexical scope depth exceeded".into()).into());
        }
        let work = names
            .iter()
            .try_fold(1u64, |n, name| n.checked_add(name.len() as u64 + 1))
            .ok_or_else(overflow)?;
        self.charge(
            work.checked_mul(names.len() as u64 + 1)
                .ok_or_else(overflow)?,
        )?;
        let bytes = names
            .iter()
            .try_fold(std::mem::size_of::<BTreeMap<String, u64>>(), |n, name| {
                n.checked_add(name.len() + 96)
            })
            .ok_or_else(overflow)?;
        self.charge_bytes(bytes)?;
        let mut private_names = BTreeMap::new();
        for name in names {
            self.charge_bytes(name.len())?;
            let identity = self.allocate(HeapEntry::PrivateName(name.clone()))?;
            if private_names.insert(name, identity).is_some() {
                return Err(invalid().into());
            }
        }
        let parent = self.frames.last().expect("frame").environment;
        let environment = self.allocate(HeapEntry::Environment {
            parent: Some(parent),
            bindings: BTreeMap::new(),
            private_names: Some(Box::new(private_names)),
        })?;
        self.charge_bytes(std::mem::size_of::<u64>())?;
        let frame = self.frames.last_mut().expect("frame");
        frame.scopes.push(parent);
        frame.environment = environment;
        Ok(())
    }
    fn private_name(&mut self, name: &str) -> Result<u64, Fault> {
        let mut current = Some(self.frames.last().ok_or_else(invalid)?.environment);
        while let Some(id) = current {
            let Some(HeapEntry::Environment { private_names, .. }) = self.heap.get(&id) else {
                return Err(invalid().into());
            };
            let count = private_names.as_ref().map_or(0, |names| names.len());
            self.charge(
                (name.len() as u64 + 1)
                    .checked_mul(count as u64 + 1)
                    .ok_or_else(overflow)?,
            )?;
            let Some(HeapEntry::Environment {
                parent,
                private_names,
                ..
            }) = self.heap.get(&id)
            else {
                return Err(invalid().into());
            };
            if let Some(identity) = private_names.as_ref().and_then(|names| names.get(name)) {
                return Ok(*identity);
            }
            current = *parent;
        }
        Err(JsException::syntax_error("private name is not in scope").into())
    }
    fn class_home(&self, class: u64, is_static: bool) -> Result<u64, JsError> {
        self.class_records(class)?;
        if is_static {
            return Ok(class);
        }
        let Some(Property {
            value: JsValue::Object(id),
            ..
        }) = self.own_descriptor(class, &pkey("prototype"))?
        else {
            return Err(invalid());
        };
        Ok(id)
    }
    fn element_closure(
        &mut self,
        class: u64,
        function: u32,
        is_static: bool,
        initializer: bool,
    ) -> Result<JsValue, Fault> {
        let home = self.class_home(class, is_static)?;
        let frame = self.frames.last().ok_or_else(invalid)?;
        let value = self.closure(frame.program, function, frame.environment)?;
        self.make_method(value.clone(), JsValue::Object(home))?;
        if initializer {
            let id = object_id(&value)?;
            self.ensure_class_data(id)?;
            self.get_object_mut(id)?
                .class_data
                .as_mut()
                .expect("data")
                .initializer = true;
        }
        Ok(value)
    }
    pub(super) fn class_field(
        &mut self,
        class: JsValue,
        key: JsValue,
        initializer: Option<u32>,
        is_static: bool,
        is_private: bool,
    ) -> Result<(), Fault> {
        let class = object_id(&class)?;
        let key = if is_private {
            let JsValue::String(name) = key else {
                return Err(invalid().into());
            };
            self.charge(name.len() as u64)?;
            self.charge_bytes(name.len() * 3)?;
            FieldKey::Private(self.private_name(&String::from_utf16_lossy(&name))?)
        } else {
            let key = self.coerce_property_key(&key)?;
            FieldKey::Public(key)
        };
        let initializer = initializer
            .map(|f| self.element_closure(class, f, is_static, true))
            .transpose()?;
        self.append_class_element(
            class,
            Element::Field {
                key,
                initializer,
                is_static,
            },
        )?;
        Ok(())
    }
    pub(super) fn class_static_block(
        &mut self,
        class: JsValue,
        function: u32,
    ) -> Result<(), Fault> {
        let class = object_id(&class)?;
        let initializer = self.element_closure(class, function, true, true)?;
        self.append_class_element(class, Element::Block(initializer))?;
        Ok(())
    }
    pub(super) fn class_private_method(
        &mut self,
        class: JsValue,
        name: &str,
        function: u32,
        kind: JsClassMethodKind,
        is_static: bool,
    ) -> Result<(), Fault> {
        let class = object_id(&class)?;
        let identity = self.private_name(name)?;
        let value = self.element_closure(class, function, is_static, false)?;
        self.charge(name.len() as u64 + 1)?;
        self.charge_bytes(name.len() * 3 + 3)?;
        self.set_literal_function_name(value.clone(), pkey(&format!("#{name}")), kind)?;
        let record = self.class_records_mut(class)?;
        if self.elements(record)?.ready {
            return Err(invalid().into());
        }
        let count = self.elements(record)?.records.len();
        self.charge(count as u64 + 1)?;
        let existing = self
            .elements(record)?
            .records
            .iter()
            .position(|e| matches!(e,Element::Method{element,..} if element.name==identity));
        if let Some(index) = existing {
            self.charge_bytes(value_bytes(&value))?;
            let Element::Method {
                element:
                    PrivateElement {
                        kind: PrivateKind::Accessor { get, set },
                        ..
                    },
                is_static: previous,
            } = &mut self.elements_mut(record)?.records[index]
            else {
                return Err(invalid().into());
            };
            if *previous != is_static {
                return Err(invalid().into());
            }
            let slot = match kind {
                JsClassMethodKind::Getter => get,
                JsClassMethodKind::Setter => set,
                _ => return Err(invalid().into()),
            };
            if slot.is_some() {
                return Err(invalid().into());
            }
            *slot = Some(value);
            return Ok(());
        }
        let kind = match kind {
            JsClassMethodKind::Method => PrivateKind::Method(value),
            JsClassMethodKind::Getter => PrivateKind::Accessor {
                get: Some(value),
                set: None,
            },
            JsClassMethodKind::Setter => PrivateKind::Accessor {
                get: None,
                set: Some(value),
            },
        };
        self.append_class_element(
            class,
            Element::Method {
                element: PrivateElement {
                    name: identity,
                    kind,
                },
                is_static,
            },
        )?;
        Ok(())
    }
    fn private_slot(&mut self, id: u64, name: u64) -> Result<Option<usize>, JsError> {
        let count = self
            .get_object(id)?
            .class_data
            .as_ref()
            .map_or(0, |d| d.private.len());
        self.charge(count as u64 + 1)?;
        Ok(self
            .get_object(id)?
            .class_data
            .as_ref()
            .and_then(|d| d.private.iter().position(|e| e.name == name)))
    }
    fn private_add(&mut self, id: u64, element: PrivateElement) -> Result<(), Fault> {
        if self.private_slot(id, element.name)?.is_some() {
            return Err(JsException::type_error("private element already exists").into());
        }
        self.ensure_class_data(id)?;
        self.charge_bytes(element.bytes())?;
        let entries = &self
            .get_object(id)?
            .class_data
            .as_ref()
            .expect("data")
            .private;
        let (len, old) = (entries.len(), entries.capacity());
        if len == old {
            let cap = old.saturating_mul(2).max(4);
            self.charge_bytes(
                cap.checked_mul(std::mem::size_of::<PrivateElement>())
                    .ok_or_else(overflow)?,
            )?;
            self.get_object_mut(id)?
                .class_data
                .as_mut()
                .expect("data")
                .private
                .try_reserve_exact(cap - len)
                .map_err(|_| overflow())?;
            let actual = self
                .get_object(id)?
                .class_data
                .as_ref()
                .expect("data")
                .private
                .capacity();
            self.charge_bytes(actual.saturating_sub(cap) * std::mem::size_of::<PrivateElement>())?;
            self.stats.owned_heap_bytes = self
                .stats
                .owned_heap_bytes
                .checked_sub(old * std::mem::size_of::<PrivateElement>())
                .ok_or_else(invalid)?;
        }
        self.get_object_mut(id)?
            .class_data
            .as_mut()
            .expect("data")
            .private
            .push(element);
        Ok(())
    }
    pub(super) fn private_get(
        &mut self,
        value: JsValue,
        name: &str,
        dst: u16,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let name = self.private_name(name)?;
        let id = object_id(&value)?;
        let Some(index) = self.private_slot(id, name)? else {
            return Err(JsException::type_error("receiver lacks private element").into());
        };
        let entry = &self
            .get_object(id)?
            .class_data
            .as_ref()
            .expect("data")
            .private[index];
        self.charge_bytes(entry.bytes())?;
        let entry = &self
            .get_object(id)?
            .class_data
            .as_ref()
            .expect("data")
            .private[index];
        match entry.kind.clone() {
            PrivateKind::Field(v) | PrivateKind::Method(v) => self.put(dst, v)?,
            PrivateKind::Accessor { get: Some(get), .. } => {
                if let InvocationResult::Value(result) =
                    self.invoke(get, value, vec![], Some(dst), false, host)?
                {
                    self.put(dst, result)?;
                }
            }
            _ => return Err(JsException::type_error("private accessor has no getter").into()),
        }
        Ok(())
    }
    pub(super) fn private_set(
        &mut self,
        receiver: JsValue,
        name: &str,
        value: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let name = self.private_name(name)?;
        let id = object_id(&receiver)?;
        let Some(index) = self.private_slot(id, name)? else {
            return Err(JsException::type_error("receiver lacks private element").into());
        };
        let entry = &self
            .get_object(id)?
            .class_data
            .as_ref()
            .expect("data")
            .private[index];
        self.charge_bytes(entry.bytes() + value_bytes(&value))?;
        let entry = &self
            .get_object(id)?
            .class_data
            .as_ref()
            .expect("data")
            .private[index];
        match entry.kind.clone() {
            PrivateKind::Field(_) => {
                self.get_object_mut(id)?
                    .class_data
                    .as_mut()
                    .expect("data")
                    .private[index]
                    .kind = PrivateKind::Field(value)
            }
            PrivateKind::Accessor { set: Some(set), .. } => {
                self.invoke(set, receiver, vec![value], None, false, host)?;
            }
            _ => return Err(JsException::type_error("private element is not writable").into()),
        }
        Ok(())
    }
    pub(super) fn private_in(&mut self, value: JsValue, name: &str) -> Result<JsValue, Fault> {
        let name = self.private_name(name)?;
        if !is_object(&value) {
            return Err(JsException::type_error("private in requires an object").into());
        }
        let found = match value {
            JsValue::Object(id) => self.private_slot(id, name)?.is_some(),
            _ => false,
        };
        Ok(JsValue::Boolean(found))
    }
    pub(super) fn mark_instance_initialization(
        &mut self,
        context: u64,
        value: &JsValue,
    ) -> Result<(), Fault> {
        let Some(HeapEntry::FunctionContext {
            function: Some(class),
            ..
        }) = self.heap.get(&context)
        else {
            return Err(invalid().into());
        };
        let class = *class;
        if self.class_records(class)?.is_some() {
            let receiver = object_id(value)?;
            let frame = self
                .frames
                .iter_mut()
                .rev()
                .find(|frame| frame.context == context)
                .ok_or_else(invalid)?;
            frame.pending_class_init = Some((class, receiver));
        }
        Ok(())
    }
    pub(super) fn start_pending_class_initialization(
        &mut self,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let frame_index = self.frames.len() - 1;
        let (class, receiver) = self.frames[frame_index]
            .pending_class_init
            .take()
            .ok_or_else(invalid)?;
        self.initialize_class_elements(class, receiver, false, host)
    }
    pub(super) fn class_initialize(
        &mut self,
        class: JsValue,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let class = object_id(&class)?;
        if let Some(records) = self.class_records(class)? {
            if self.elements(records)?.ready {
                return Err(invalid().into());
            }
            self.elements_mut(records)?.ready = true;
            self.initialize_class_elements(class, class, true, host)?;
        }
        Ok(())
    }
    fn initialize_class_elements(
        &mut self,
        class: u64,
        receiver: u64,
        is_static: bool,
        host: &mut impl JsHost,
    ) -> Result<(), Fault> {
        let Some(records) = self.class_records(class)? else {
            return Ok(());
        };
        if !self.elements(records)?.ready {
            return Err(invalid().into());
        }
        let helper = self.class_initialization_helper()?;
        if self.class_elements_intrinsic == 0 {
            let value = self.builtin("[[classElements]]")?;
            self.class_elements_intrinsic = object_id(&value)?;
        }
        self.invoke(
            helper,
            JsValue::Undefined,
            vec![
                JsValue::Object(class),
                JsValue::Object(receiver),
                JsValue::Boolean(is_static),
                JsValue::Object(self.class_elements_intrinsic),
            ],
            None,
            false,
            host,
        )?;
        Ok(())
    }
    pub(super) fn call_class_elements(
        &mut self,
        args: Vec<JsValue>,
        destination: Option<u16>,
        host: &mut impl JsHost,
    ) -> Result<InvocationResult, Fault> {
        let action = args
            .first()
            .and_then(JsValue::as_string)
            .ok_or_else(invalid)?;
        let class = object_id(args.get(1).ok_or_else(invalid)?)?;
        let receiver = JsValue::Object(object_id(args.get(2).ok_or_else(invalid)?)?);
        let is_static = args.get(3).is_some_and(JsValue::is_truthy);
        let record = self.class_records(class)?.ok_or_else(invalid)?;
        if action == "count" {
            return Ok(InvocationResult::Value(JsValue::Number(
                self.elements(record)?.records.len() as f64,
            )));
        }
        let Some(JsValue::Number(index)) = args.get(4) else {
            return Err(invalid().into());
        };
        if *index < 0.0 || index.fract() != 0.0 {
            return Err(invalid().into());
        }
        let index = *index as usize;
        self.elements(record)?
            .records
            .get(index)
            .ok_or_else(invalid)?;
        let bytes = self.elements(record)?.records[index].bytes();
        self.charge(bytes as u64 + 1)?;
        self.charge_bytes(bytes)?;
        let element = self.elements(record)?.records[index].clone();
        let matches = match &element {
            Element::Field { is_static: s, .. } | Element::Method { is_static: s, .. } => {
                *s == is_static
            }
            Element::Block(_) => is_static,
        };
        if !matches {
            return Ok(InvocationResult::Value(JsValue::Undefined));
        }
        let result = match action.as_str() {
            "method" => {
                if let Element::Method { element, .. } = element {
                    self.private_add(object_id(&receiver)?, element)?;
                }
                JsValue::Undefined
            }
            "initializer" => match element {
                Element::Field { initializer, .. } => initializer.unwrap_or(JsValue::Undefined),
                Element::Block(v) => v,
                _ => JsValue::Undefined,
            },
            "key" => match element {
                Element::Field {
                    key: FieldKey::Public(key),
                    ..
                } => {
                    self.charge_bytes(
                        key.owned_bytes()
                            .checked_mul(2)
                            .and_then(|n| n.checked_add(4 * std::mem::size_of::<usize>()))
                            .ok_or_else(overflow)?,
                    )?;
                    key.to_value()
                }
                Element::Field {
                    key: FieldKey::Private(id),
                    ..
                } => {
                    let Some(HeapEntry::PrivateName(name)) = self.heap.get(&id) else {
                        return Err(invalid().into());
                    };
                    let size = name.len() * 5 + 4 + 6 * std::mem::size_of::<usize>();
                    self.charge_bytes(size)?;
                    let Some(HeapEntry::PrivateName(name)) = self.heap.get(&id) else {
                        unreachable!()
                    };
                    JsValue::string(format!("#{name}"))
                }
                _ => JsValue::Undefined,
            },
            "block" => JsValue::Boolean(matches!(element, Element::Block(_))),
            "define" => {
                if let Element::Field { key, .. } = element {
                    // Transfer the already admitted invocation payload; a native
                    // function name can own a String and must not be cloned first.
                    let value = args.into_iter().nth(5).unwrap_or(JsValue::Undefined);
                    match key {
                        FieldKey::Private(name) => self.private_add(
                            object_id(&receiver)?,
                            PrivateElement {
                                name,
                                kind: PrivateKind::Field(value),
                            },
                        )?,
                        FieldKey::Public(key) => {
                            // The typed continuation needs its own payload while
                            // the ordinary-definition fallback retains this value.
                            self.charge_bytes(value_bytes(&value))?;
                            if let Some(result) = self.typed_create_data(
                                receiver.clone(),
                                &key,
                                value.clone(),
                                destination,
                                host,
                            )? {
                                return Ok(result);
                            }
                            self.array_from_define(receiver, key, value)?;
                        }
                    }
                }
                JsValue::Undefined
            }
            _ => return Err(invalid().into()),
        };
        Ok(InvocationResult::Value(result))
    }
}
#[path = "class_elements_code.rs"]
mod code;

impl JsRuntime {
    pub(super) fn eval_context(&mut self) -> Result<JsEvalContext, Fault> {
        let frame = self.frames.last().ok_or_else(invalid)?;
        let mut current = Some(frame.environment);
        let context_id = frame.context;
        let strict =
            self.programs[frame.program as usize].functions[frame.function as usize].strict;
        let mut names = BTreeSet::new();
        while let Some(id) = current {
            let Some(HeapEntry::Environment {
                parent,
                private_names,
                ..
            }) = self.heap.get(&id)
            else {
                return Err(invalid().into());
            };
            let parent = *parent;
            let work = private_names.as_ref().map_or(1, |names| {
                names.keys().map(|name| name.len() as u64 + 1).sum::<u64>() + 1
            });
            let count = private_names.as_ref().map_or(0, |names| names.len());
            let bytes = private_names.as_ref().map_or(0, |names| {
                names.keys().map(|name| name.len() + 96).sum::<usize>()
            });
            self.charge(
                work.checked_mul((names.len() + count) as u64 + 1)
                    .ok_or_else(overflow)?,
            )?;
            self.charge_bytes(bytes)?;
            let Some(HeapEntry::Environment { private_names, .. }) = self.heap.get(&id) else {
                unreachable!()
            };
            if let Some(private_names) = private_names {
                names.extend(private_names.keys().cloned());
            }
            current = parent;
        }
        self.charge_bytes(names.len() * std::mem::size_of::<String>())?;
        let Some(HeapEntry::FunctionContext {
            function,
            home_object,
            class_initializer,
            ..
        }) = self.heap.get(&context_id)
        else {
            return Err(invalid().into());
        };
        let allow_super_call = function.is_some_and(|id| {
            self.get_object(id).is_ok_and(|object| {
                matches!(
                    object.kind,
                    ObjectKind::Function {
                        class_derived: Some(true),
                        ..
                    }
                )
            })
        });
        Ok(JsEvalContext {
            strict,
            private_names: names.into_iter().collect(),
            allow_super_property: home_object.is_some(),
            allow_super_call,
            allow_new_target: function.is_some(),
            in_class_initializer: *class_initializer,
        })
    }
}
#[cfg(test)]
#[path = "class_elements_tests.rs"]
mod tests;
