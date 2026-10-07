use std::fmt;
use std::sync::Arc;

/// A JavaScript value. Strings contain UTF-16 code units, including lone surrogates.
/// Object identities are scoped to one runtime; foreign identities are rejected.
#[derive(Clone, Debug, PartialEq)]
pub enum JsValue {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    String(Arc<[u16]>),
    Object(u64),
    HostObject(u64),
    HostFunction(String),
}

impl JsValue {
    pub fn string(value: impl AsRef<str>) -> Self {
        Self::String(value.as_ref().encode_utf16().collect::<Vec<_>>().into())
    }
    pub fn utf16(value: impl Into<Arc<[u16]>>) -> Self {
        Self::String(value.into())
    }
    pub fn as_string(&self) -> Option<String> {
        match self {
            Self::String(value) => Some(String::from_utf16_lossy(value)),
            _ => None,
        }
    }
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Boolean(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::String(value) => !value.is_empty(),
            _ => true,
        }
    }
    pub fn type_of(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Boolean(_) => "boolean",
            Self::Number(_) => "number",
            Self::String(_) => "string",
            Self::HostFunction(_) => "function",
            _ => "object",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct JsException {
    pub name: String,
    pub message: String,
    pub resource: bool,
    /// An engine capability gap is distinguishable from an ECMAScript exception.
    pub unsupported: bool,
}
impl JsException {
    pub fn new(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            message: message.into(),
            resource: false,
            unsupported: false,
        }
    }
    pub fn resource(message: impl Into<String>) -> Self {
        Self {
            name: "ResourceError".into(),
            message: message.into(),
            resource: true,
            unsupported: false,
        }
    }
    pub fn unsupported(message: impl Into<String>) -> Self {
        Self {
            name: "UnsupportedError".into(),
            message: message.into(),
            resource: false,
            unsupported: true,
        }
    }
    pub fn type_error(message: impl Into<String>) -> Self {
        Self::new("TypeError", message)
    }
    pub fn syntax_error(message: impl Into<String>) -> Self {
        Self::new("SyntaxError", message)
    }
}
impl fmt::Display for JsException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JsLocation {
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JsError {
    Verification(String),
    Resource(String),
    Unsupported(String),
    Exception {
        value: JsValue,
        source_url: String,
        location: JsLocation,
    },
    Internal(String),
}
impl fmt::Display for JsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Verification(s) => write!(f, "JavaScript bytecode verification: {s}"),
            Self::Resource(s) => write!(f, "JavaScript resource limit: {s}"),
            Self::Unsupported(s) => write!(f, "JavaScript unsupported: {s}"),
            Self::Internal(s) => write!(f, "JavaScript runtime: {s}"),
            Self::Exception {
                value,
                source_url,
                location,
            } => write!(
                f,
                "JavaScript exception {value:?} at {source_url}:{}:{}",
                location.line, location.column
            ),
        }
    }
}
impl std::error::Error for JsError {}
