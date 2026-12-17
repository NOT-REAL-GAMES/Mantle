//! Mantlescript runtime: executes lowered Mantlescript operations against a DOM.
//!
//! Native capability calls (`navigator.rustscript.*`) go straight to the
//! `rustscript-core` broker. The caller identity is the page token the browser
//! captured for this document; script text never supplies it.

use std::collections::HashMap;

use rustscript_core::{Broker, Capability, PageToken};

use crate::dom::{Document, NodeId};
use crate::html::parse_fragment;
use crate::js::{Expr, Stmt};

const MAX_STEPS: u64 = 1_000_000;
const MAX_CALL_DEPTH: usize = 64;

/// Host-side authority for one document.
pub struct Host {
    pub broker: Broker,
    pub page: Option<PageToken>,
    pub diagnostic_grant: Option<rustscript_core::Handle>,
    pub denial: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    Element(NodeId),
    Document,
    Console,
    Navigator,
    Rustscript,
    Event { kind: String, target: NodeId },
    Listener(Vec<Stmt>),
    Function(String),
    Unknown(String),
}

impl Value {
    fn truthy(&self) -> bool {
        match self {
            Value::Undefined | Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
            _ => true,
        }
    }

    pub fn display(&self, document: &Document) -> String {
        match self {
            Value::Undefined => "undefined".into(),
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => crate::format_number(*n),
            Value::Str(s) => s.clone(),
            Value::Element(id) => format!(
                "[object HTML{}Element]",
                capitalize(document.tag_name(*id).unwrap_or("unknown"))
            ),
            Value::Document => "[object HTMLDocument]".into(),
            Value::Console => "[object console]".into(),
            Value::Navigator => "[object Navigator]".into(),
            Value::Rustscript => "[object Rustscript]".into(),
            Value::Event { kind, .. } => format!("[object Event {kind}]"),
            Value::Listener(_) | Value::Function(_) => "[function]".into(),
            Value::Unknown(name) => format!("[unemulated {name}]"),
        }
    }

    fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Element(a), Value::Element(b)) => a == b,
            (Value::Null, Value::Null) | (Value::Undefined, Value::Undefined) => true,
            (Value::Null, Value::Undefined) | (Value::Undefined, Value::Null) => true,
            _ => false,
        }
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn to_number(value: &Value) -> f64 {
    match value {
        Value::Number(n) => *n,
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        Value::Null => 0.0,
        Value::Str(s) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(f64::NAN)
            }
        }
        _ => f64::NAN,
    }
}

enum Flow {
    Normal,
    Return(Value),
}

pub struct Runtime {
    pub document: Document,
    pub host: Host,
    pub console: Vec<String>,
    pub diagnostics: Vec<String>,
    scopes: Vec<HashMap<String, Value>>,
    functions: HashMap<String, (Vec<String>, Vec<Stmt>)>,
    listeners: HashMap<(NodeId, String), Vec<Vec<Stmt>>>,
    steps: u64,
    depth: usize,
}

impl Runtime {
    pub fn new(document: Document, host: Host) -> Self {
        Self {
            document,
            host,
            console: Vec::new(),
            diagnostics: Vec::new(),
            scopes: vec![HashMap::new()],
            functions: HashMap::new(),
            listeners: HashMap::new(),
            steps: 0,
            depth: 0,
        }
    }

    pub fn run(&mut self, program: &[Stmt]) {
        match self.exec_block(program) {
            Ok(_) => {}
            Err(message) => self.diagnostics.push(format!("runtime stopped: {message}")),
        }
    }

    /// Dispatch an emulated event to listeners registered on `target`.
    pub fn dispatch(&mut self, target: NodeId, kind: &str) -> usize {
        let listeners = self
            .listeners
            .get(&(target, kind.to_owned()))
            .cloned()
            .unwrap_or_default();
        for body in &listeners {
            self.scopes.push(HashMap::from([(
                "event".to_owned(),
                Value::Event {
                    kind: kind.to_owned(),
                    target,
                },
            )]));
            let result = self.exec_block(body);
            self.scopes.pop();
            if let Err(message) = result {
                self.diagnostics
                    .push(format!("listener stopped: {message}"));
            }
        }
        listeners.len()
    }

    pub fn listener_count(&self) -> usize {
        self.listeners.values().map(Vec::len).sum()
    }

    fn step(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err("Mantlescript step budget exhausted".into());
        }
        Ok(())
    }

    fn lookup(&self, name: &str) -> Option<Value> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).cloned())
    }

    fn assign(&mut self, name: &str, value: Value, declare: bool) {
        if !declare
            && let Some(scope) = self
                .scopes
                .iter_mut()
                .rev()
                .find(|scope| scope.contains_key(name))
        {
            scope.insert(name.to_owned(), value);
            return;
        }
        let scope = if declare {
            self.scopes.last_mut()
        } else {
            self.scopes.first_mut()
        };
        scope.expect("global scope").insert(name.to_owned(), value);
    }

    fn exec_block(&mut self, body: &[Stmt]) -> Result<Flow, String> {
        for stmt in body {
            if let Flow::Return(value) = self.exec(stmt)? {
                return Ok(Flow::Return(value));
            }
        }
        Ok(Flow::Normal)
    }

    fn exec(&mut self, stmt: &Stmt) -> Result<Flow, String> {
        self.step()?;
        match stmt {
            Stmt::Bind {
                name,
                value,
                declare,
            } => {
                let value = self.eval(value)?;
                self.assign(name, value, *declare);
            }
            Stmt::AssignMember {
                object,
                property,
                value,
            } => {
                let object = self.eval(object)?;
                let value = self.eval(value)?;
                self.set_property(&object, property, value);
            }
            Stmt::Eval(expr) => {
                self.eval(expr)?;
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                let body = if self.eval(cond)?.truthy() {
                    then_body
                } else {
                    else_body
                };
                return self.exec_block(body);
            }
            Stmt::While { cond, body } => {
                while self.eval(cond)?.truthy() {
                    self.step()?;
                    if let Flow::Return(value) = self.exec_block(body)? {
                        return Ok(Flow::Return(value));
                    }
                }
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(init) = init {
                    self.exec(init)?;
                }
                loop {
                    self.step()?;
                    if let Some(cond) = cond
                        && !self.eval(cond)?.truthy()
                    {
                        break;
                    }
                    if cond.is_none() && step.is_none() && body.is_empty() {
                        return Err("empty infinite loop".into());
                    }
                    if let Flow::Return(value) = self.exec_block(body)? {
                        return Ok(Flow::Return(value));
                    }
                    if let Some(step) = step {
                        self.exec(step)?;
                    }
                }
            }
            Stmt::Function { name, params, body } => {
                self.functions
                    .insert(name.clone(), (params.clone(), body.clone()));
            }
            Stmt::Return(value) => {
                let value = match value {
                    Some(expr) => self.eval(expr)?,
                    None => Value::Undefined,
                };
                return Ok(Flow::Return(value));
            }
            Stmt::Unemulated { snippet, reason } => {
                self.diagnostics.push(format!(
                    "skipped unemulated JavaScript {snippet:?}: {reason}"
                ));
            }
        }
        Ok(Flow::Normal)
    }

    fn eval(&mut self, expr: &Expr) -> Result<Value, String> {
        self.step()?;
        Ok(match expr {
            Expr::Number(n) => Value::Number(*n),
            Expr::Str(s) => Value::Str(s.clone()),
            Expr::Bool(b) => Value::Bool(*b),
            Expr::Null => Value::Null,
            Expr::Undefined => Value::Undefined,
            Expr::Listener(body) => Value::Listener(body.clone()),
            Expr::Var(name) => match self.lookup(name) {
                Some(value) => value,
                None => match name.as_str() {
                    "document" => Value::Document,
                    "console" => Value::Console,
                    "navigator" => Value::Navigator,
                    "window" | "globalThis" | "self" => Value::Unknown("window".into()),
                    _ if self.functions.contains_key(name) => Value::Function(name.clone()),
                    _ => {
                        self.diagnostics
                            .push(format!("reference to unemulated or undeclared '{name}'"));
                        Value::Unknown(name.clone())
                    }
                },
            },
            Expr::Unary(op, operand) => {
                let value = self.eval(operand)?;
                match *op {
                    "!" => Value::Bool(!value.truthy()),
                    "-" => Value::Number(-to_number(&value)),
                    _ => Value::Number(to_number(&value)),
                }
            }
            Expr::Binary(op, left, right) => {
                let a = self.eval(left)?;
                if *op == "&&" {
                    if !a.truthy() {
                        return Ok(a);
                    }
                    return self.eval(right);
                }
                if *op == "||" {
                    if a.truthy() {
                        return Ok(a);
                    }
                    return self.eval(right);
                }
                let b = self.eval(right)?;
                self.binary(op, &a, &b)
            }
            Expr::Member(base, name) => {
                let base = self.eval(base)?;
                self.get_property(&base, name)
            }
            Expr::Call(callee, args) => {
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.eval(arg)?);
                }
                match callee.as_ref() {
                    Expr::Member(base, name) => {
                        let base = self.eval(base)?;
                        self.call_method(base, name, values)?
                    }
                    Expr::Var(name) => self.call_function(name, values)?,
                    other => {
                        let callee = self.eval(other)?;
                        self.diagnostics.push(format!(
                            "call of unemulated callee {}",
                            callee.display(&self.document)
                        ));
                        Value::Undefined
                    }
                }
            }
        })
    }

    fn binary(&mut self, op: &str, a: &Value, b: &Value) -> Value {
        match op {
            "+" => {
                if matches!(a, Value::Str(_)) || matches!(b, Value::Str(_)) {
                    Value::Str(format!(
                        "{}{}",
                        a.display(&self.document),
                        b.display(&self.document)
                    ))
                } else {
                    Value::Number(to_number(a) + to_number(b))
                }
            }
            "-" => Value::Number(to_number(a) - to_number(b)),
            "*" => Value::Number(to_number(a) * to_number(b)),
            "/" => Value::Number(to_number(a) / to_number(b)),
            "%" => Value::Number(to_number(a) % to_number(b)),
            "===" | "==" => Value::Bool(a.same(b)),
            "!==" | "!=" => Value::Bool(!a.same(b)),
            "<" | "<=" | ">" | ">=" => {
                let ordering = match (a, b) {
                    (Value::Str(x), Value::Str(y)) => x.partial_cmp(y),
                    _ => to_number(a).partial_cmp(&to_number(b)),
                };
                Value::Bool(ordering.is_some_and(|o| match op {
                    "<" => o.is_lt(),
                    "<=" => o.is_le(),
                    ">" => o.is_gt(),
                    _ => o.is_ge(),
                }))
            }
            _ => Value::Undefined,
        }
    }

    fn get_property(&mut self, base: &Value, name: &str) -> Value {
        match (base, name) {
            (Value::Element(id), "textContent") => Value::Str(self.document.text_content(*id)),
            (Value::Element(id), "innerHTML") => Value::Str(self.document.inner_html(*id)),
            (Value::Element(id), "id") => {
                Value::Str(self.document.attribute(*id, "id").unwrap_or("").to_owned())
            }
            (Value::Element(id), "className") => Value::Str(
                self.document
                    .attribute(*id, "class")
                    .unwrap_or("")
                    .to_owned(),
            ),
            (Value::Element(id), "tagName") => Value::Str(
                self.document
                    .tag_name(*id)
                    .unwrap_or("")
                    .to_ascii_uppercase(),
            ),
            (Value::Element(id), "value") => Value::Str(
                self.document
                    .attribute(*id, "value")
                    .unwrap_or("")
                    .to_owned(),
            ),
            (Value::Document, "title") => Value::Str(
                self.document
                    .descendants_where(0, "title")
                    .first()
                    .map(|&t| self.document.text_content(t))
                    .unwrap_or_default(),
            ),
            (Value::Document, "body") => self
                .document
                .descendants_where(0, "body")
                .first()
                .map_or(Value::Null, |&b| Value::Element(b)),
            (Value::Navigator, "rustscript") => Value::Rustscript,
            (Value::Event { target, .. }, "target") => Value::Element(*target),
            (Value::Event { kind, .. }, "type") => Value::Str(kind.clone()),
            (Value::Str(s), "length") => Value::Number(s.chars().count() as f64),
            _ => {
                self.diagnostics.push(format!(
                    "unemulated property read {}.{{name}}",
                    base.display(&self.document)
                ));
                Value::Undefined
            }
        }
    }

    fn set_property(&mut self, base: &Value, name: &str, value: Value) {
        let text = value.display(&self.document);
        match (base, name) {
            (Value::Element(id), "textContent") => self.document.set_text_content(*id, &text),
            (Value::Element(id), "innerHTML") => self.set_inner_html(*id, &text),
            (Value::Element(id), "id") => self.document.set_attribute(*id, "id", &text),
            (Value::Element(id), "className") => self.document.set_attribute(*id, "class", &text),
            (Value::Element(id), "value") => self.document.set_attribute(*id, "value", &text),
            (Value::Document, "title") => {
                let title = match self.document.descendants_where(0, "title").first() {
                    Some(&t) => t,
                    None => {
                        let head = match self.document.descendants_where(0, "head").first() {
                            Some(&h) => h,
                            None => 0,
                        };
                        let t = self.document.create_element("title");
                        self.document.append_child(head, t);
                        t
                    }
                };
                self.document.set_text_content(title, &text);
            }
            _ => self.diagnostics.push(format!(
                "unemulated property write {}.{{name}}",
                base.display(&self.document)
            )),
        }
    }

    fn set_inner_html(&mut self, node: NodeId, html: &str) {
        let (fragment, children) = parse_fragment(html);
        self.document.remove_children(node);
        let mut map: HashMap<NodeId, NodeId> = HashMap::new();
        // Copy fragment nodes depth-first, preserving structure.
        for child in children {
            self.copy_subtree(&fragment, child, node, &mut map);
        }
    }

    fn copy_subtree(
        &mut self,
        fragment: &Document,
        source: NodeId,
        parent: NodeId,
        map: &mut HashMap<NodeId, NodeId>,
    ) {
        let copy = match &fragment.nodes[source].kind {
            crate::dom::NodeKind::Element { name, attrs } => {
                let id = self.document.create_element(name);
                for (key, value) in attrs {
                    self.document.set_attribute(id, key, value);
                }
                id
            }
            crate::dom::NodeKind::Text(text) => self.document.create_text(text),
            crate::dom::NodeKind::Comment(text) => self
                .document
                .push_detached(crate::dom::NodeKind::Comment(text.clone())),
            _ => return,
        };
        map.insert(source, copy);
        self.document.append_child(parent, copy);
        for child in fragment.nodes[source].children.clone() {
            self.copy_subtree(fragment, child, copy, map);
        }
    }

    fn arg_string(&self, args: &[Value], index: usize) -> String {
        args.get(index)
            .map_or_else(|| "undefined".to_owned(), |v| v.display(&self.document))
    }

    fn call_function(&mut self, name: &str, args: Vec<Value>) -> Result<Value, String> {
        match name {
            "String" => return Ok(Value::Str(self.arg_string(&args, 0))),
            "Number" => return Ok(Value::Number(args.first().map_or(0.0, to_number))),
            "alert" => {
                self.console
                    .push(format!("[alert] {}", self.arg_string(&args, 0)));
                return Ok(Value::Undefined);
            }
            _ => {}
        }
        if let Some(Value::Function(target)) = self.lookup(name) {
            return self.call_function(&target, args);
        }
        let Some((params, body)) = self.functions.get(name).cloned() else {
            self.diagnostics.push(format!(
                "call of unemulated or undeclared function '{name}'"
            ));
            return Ok(Value::Undefined);
        };
        if self.depth >= MAX_CALL_DEPTH {
            return Err("Mantlescript call depth exceeded".into());
        }
        let mut scope = HashMap::new();
        for (index, param) in params.iter().enumerate() {
            scope.insert(
                param.clone(),
                args.get(index).cloned().unwrap_or(Value::Undefined),
            );
        }
        self.scopes.push(scope);
        self.depth += 1;
        let result = self.exec_block(&body);
        self.depth -= 1;
        self.scopes.pop();
        Ok(match result? {
            Flow::Return(value) => value,
            Flow::Normal => Value::Undefined,
        })
    }

    fn element_arg(&self, value: Option<&Value>) -> Option<NodeId> {
        match value {
            Some(Value::Element(id)) => Some(*id),
            _ => None,
        }
    }

    fn call_method(&mut self, base: Value, name: &str, args: Vec<Value>) -> Result<Value, String> {
        match (&base, name) {
            (Value::Console, "log" | "info" | "warn" | "error" | "debug") => {
                let line = args
                    .iter()
                    .map(|v| v.display(&self.document))
                    .collect::<Vec<_>>()
                    .join(" ");
                self.console.push(line);
                Ok(Value::Undefined)
            }
            (Value::Document, "getElementById") => {
                let id = self.arg_string(&args, 0);
                Ok(self
                    .document
                    .get_element_by_id(&id)
                    .map_or(Value::Null, Value::Element))
            }
            (Value::Document, "querySelector") => {
                let selector = self.arg_string(&args, 0);
                match self.document.query_selector(&selector) {
                    Ok(Some(node)) => Ok(Value::Element(node)),
                    Ok(None) => Ok(Value::Null),
                    Err(reason) => {
                        self.diagnostics.push(format!("querySelector: {reason}"));
                        Ok(Value::Null)
                    }
                }
            }
            (Value::Document, "querySelectorAll") => {
                // Node lists are not emulated as objects; report instead of faking.
                self.diagnostics
                    .push("querySelectorAll returns a NodeList, which is not emulated".into());
                Ok(Value::Undefined)
            }
            (Value::Document, "createElement") => {
                let tag = self.arg_string(&args, 0);
                Ok(Value::Element(self.document.create_element(&tag)))
            }
            (Value::Document, "createTextNode") => {
                let text = self.arg_string(&args, 0);
                Ok(Value::Element(self.document.create_text(&text)))
            }
            (Value::Element(scope), "querySelector") => {
                let selector = self.arg_string(&args, 0);
                match self.document.query_selector_all(&selector) {
                    Ok(nodes) => Ok(nodes
                        .into_iter()
                        .find(|&n| n != *scope && self.document.descendants(*scope).contains(&n))
                        .map_or(Value::Null, Value::Element)),
                    Err(reason) => {
                        self.diagnostics.push(format!("querySelector: {reason}"));
                        Ok(Value::Null)
                    }
                }
            }
            (Value::Element(parent), "appendChild" | "append") => {
                match self.element_arg(args.first()) {
                    Some(child) => {
                        self.document.append_child(*parent, child);
                        Ok(Value::Element(child))
                    }
                    None if name == "append" => {
                        let text = self.arg_string(&args, 0);
                        let child = self.document.create_text(&text);
                        self.document.append_child(*parent, child);
                        Ok(Value::Undefined)
                    }
                    None => {
                        self.diagnostics
                            .push(format!("{name}: argument is not a node"));
                        Ok(Value::Undefined)
                    }
                }
            }
            (Value::Element(node), "remove") => {
                self.document.detach(*node);
                Ok(Value::Undefined)
            }
            (Value::Element(parent), "removeChild") => {
                if let Some(child) = self.element_arg(args.first()) {
                    self.document.detach(child);
                    Ok(Value::Element(child))
                } else {
                    let _ = parent;
                    Ok(Value::Undefined)
                }
            }
            (Value::Element(node), "setAttribute") => {
                let key = self.arg_string(&args, 0);
                let value = self.arg_string(&args, 1);
                self.document.set_attribute(*node, &key, &value);
                Ok(Value::Undefined)
            }
            (Value::Element(node), "getAttribute") => {
                let key = self.arg_string(&args, 0).to_ascii_lowercase();
                Ok(self
                    .document
                    .attribute(*node, &key)
                    .map_or(Value::Null, |v| Value::Str(v.to_owned())))
            }
            (Value::Element(node), "hasAttribute") => {
                let key = self.arg_string(&args, 0).to_ascii_lowercase();
                Ok(Value::Bool(self.document.attribute(*node, &key).is_some()))
            }
            (Value::Element(node), "removeAttribute") => {
                let key = self.arg_string(&args, 0);
                self.document.remove_attribute(*node, &key);
                Ok(Value::Undefined)
            }
            (Value::Element(node), "addEventListener") => {
                let kind = self.arg_string(&args, 0);
                let body = match args.get(1) {
                    Some(Value::Listener(body)) => Some(body.clone()),
                    Some(Value::Function(function)) => {
                        self.functions.get(function).map(|(_, body)| body.clone())
                    }
                    _ => None,
                };
                match body {
                    Some(body) => {
                        self.listeners.entry((*node, kind)).or_default().push(body);
                    }
                    None => self.diagnostics.push(format!(
                        "addEventListener('{kind}'): listener is not an emulated function"
                    )),
                }
                Ok(Value::Undefined)
            }
            (Value::Rustscript, "abiVersion" | "abi_version") => Ok(self.rustscript_diagnostic(1)),
            (Value::Rustscript, "capabilities") => Ok(self.rustscript_diagnostic(2)),
            (Value::Rustscript, "probeAdd" | "probe_add") => {
                let a = args.first().map_or(0.0, to_number) as i32;
                let b = args.get(1).map_or(0.0, to_number) as i32;
                Ok(self.rustscript_diagnostic(a.wrapping_add(b)))
            }
            _ => {
                self.diagnostics.push(format!(
                    "unemulated call {}.{name}(...)",
                    base.display(&self.document)
                ));
                Ok(Value::Undefined)
            }
        }
    }

    /// Diagnostic native capability through the `rustscript-core` authority.
    fn rustscript_diagnostic(&mut self, value: i32) -> Value {
        let (Some(page), Some(grant)) = (self.host.page, self.host.diagnostic_grant) else {
            let reason = self
                .host
                .denial
                .clone()
                .unwrap_or_else(|| "no native diagnostic grant".into());
            self.diagnostics.push(format!(
                "navigator.rustscript denied by native authority: {reason}"
            ));
            return Value::Undefined;
        };
        match self
            .host
            .broker
            .validate(page, grant, Capability::Diagnostic)
        {
            Ok(()) => Value::Number(f64::from(value)),
            Err(error) => {
                self.diagnostics.push(format!(
                    "navigator.rustscript denied by native authority: {error:?}"
                ));
                Value::Undefined
            }
        }
    }
}
