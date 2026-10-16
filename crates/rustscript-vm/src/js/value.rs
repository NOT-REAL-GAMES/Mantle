use super::JsBigInt;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

// Object handles reserve this bit for the immutable Annex B host brand.
// Guests cannot manufacture handles. Trusted embedders must still obey the
// existing local, live-object identity contract when constructing JsValue.
pub(crate) const IS_HTML_DDA_BIT: u64 = 1 << 63;

static NEXT_SYMBOL: AtomicU64 = AtomicU64::new(1);

/// An opaque primitive identity. Descriptions never participate in equality.
/// Metadata contains no guest references; keys and values retain it directly.
#[derive(Clone)]
pub struct JsSymbol(Arc<SymbolRecord>);

struct SymbolRecord {
    identity: u64,
    description: Option<Arc<[u16]>>,
    registered: bool,
}

impl JsSymbol {
    pub(crate) fn new(description: Option<Arc<[u16]>>) -> Self {
        Self::new_with_registration(description, false)
    }
    pub(crate) fn new_registered(description: Option<Arc<[u16]>>) -> Self {
        Self::new_with_registration(description, true)
    }
    fn new_with_registration(description: Option<Arc<[u16]>>, registered: bool) -> Self {
        let identity = NEXT_SYMBOL
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("symbol identity space exhausted");
        Self(Arc::new(SymbolRecord {
            identity,
            description,
            registered,
        }))
    }
    pub(crate) fn identity(&self) -> u64 {
        self.0.identity
    }
    pub(crate) fn is_registered(&self) -> bool {
        self.0.registered
    }
    pub fn description(&self) -> Option<&[u16]> {
        self.0.description.as_deref()
    }
    /// Conservative retained metadata charge, including shared allocation headers.
    pub fn owned_bytes(&self) -> usize {
        Self::allocation_bytes(self.description().map_or(0, |text| text.len()))
    }
    pub(crate) fn allocation_bytes(description_units: usize) -> usize {
        (std::mem::size_of::<SymbolRecord>() + 4 * std::mem::size_of::<usize>())
            .saturating_add(description_units.saturating_mul(2))
    }
}
impl PartialEq for JsSymbol {
    fn eq(&self, other: &Self) -> bool {
        self.0.identity == other.0.identity
    }
}
impl Eq for JsSymbol {}
impl PartialOrd for JsSymbol {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for JsSymbol {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.identity.cmp(&other.0.identity)
    }
}
impl Hash for JsSymbol {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.identity.hash(state);
    }
}
impl fmt::Debug for JsSymbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Symbol(")?;
        if let Some(description) = self.description() {
            let end = description.len().min(80);
            write!(f, "{}", String::from_utf16_lossy(&description[..end]))?;
            if end != description.len() {
                f.write_str("…")?;
            }
        }
        f.write_str(")")
    }
}

/// The thirteen well-known symbols in the frozen ES2025 edition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum JsWellKnownSymbol {
    AsyncIterator,
    HasInstance,
    IsConcatSpreadable,
    Iterator,
    Match,
    MatchAll,
    Replace,
    Search,
    Species,
    Split,
    ToPrimitive,
    ToStringTag,
    Unscopables,
}
impl JsWellKnownSymbol {
    pub const ALL: [Self; 13] = [
        Self::AsyncIterator,
        Self::HasInstance,
        Self::IsConcatSpreadable,
        Self::Iterator,
        Self::Match,
        Self::MatchAll,
        Self::Replace,
        Self::Search,
        Self::Species,
        Self::Split,
        Self::ToPrimitive,
        Self::ToStringTag,
        Self::Unscopables,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::AsyncIterator => "asyncIterator",
            Self::HasInstance => "hasInstance",
            Self::IsConcatSpreadable => "isConcatSpreadable",
            Self::Iterator => "iterator",
            Self::Match => "match",
            Self::MatchAll => "matchAll",
            Self::Replace => "replace",
            Self::Search => "search",
            Self::Species => "species",
            Self::Split => "split",
            Self::ToPrimitive => "toPrimitive",
            Self::ToStringTag => "toStringTag",
            Self::Unscopables => "unscopables",
        }
    }
    /// Canonical across agents and realms; this fixed table cannot grow with guests.
    pub fn symbol(self) -> JsSymbol {
        static SYMBOLS: OnceLock<[JsSymbol; 13]> = OnceLock::new();
        SYMBOLS.get_or_init(|| {
            Self::ALL.map(|kind| {
                JsSymbol::new(Some(
                    format!("Symbol.{}", kind.name())
                        .encode_utf16()
                        .collect::<Vec<_>>()
                        .into(),
                ))
            })
        })[self as usize]
            .clone()
    }
}

/// A property name retains its type. A Symbol never aliases a string, even when
/// its description resembles an array index or a built-in property name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum JsPropertyKey {
    String(Vec<u16>),
    Symbol(JsSymbol),
}
impl JsPropertyKey {
    pub fn as_string(&self) -> Option<&[u16]> {
        match self {
            Self::String(text) => Some(text),
            Self::Symbol(_) => None,
        }
    }
    pub fn to_value(&self) -> JsValue {
        match self {
            Self::String(text) => JsValue::utf16(text.clone()),
            Self::Symbol(symbol) => JsValue::Symbol(symbol.clone()),
        }
    }
    pub fn owned_bytes(&self) -> usize {
        match self {
            Self::String(text) => text.capacity() * 2,
            Self::Symbol(s) => s.owned_bytes(),
        }
    }
}
impl From<Vec<u16>> for JsPropertyKey {
    fn from(value: Vec<u16>) -> Self {
        Self::String(value)
    }
}
impl From<&[u16]> for JsPropertyKey {
    fn from(value: &[u16]) -> Self {
        Self::String(value.to_vec())
    }
}
impl From<&Vec<u16>> for JsPropertyKey {
    fn from(value: &Vec<u16>) -> Self {
        Self::String(value.clone())
    }
}
impl PartialEq<Vec<u16>> for JsPropertyKey {
    fn eq(&self, value: &Vec<u16>) -> bool {
        self.as_string() == Some(value.as_slice())
    }
}
impl PartialEq<Vec<u16>> for &JsPropertyKey {
    fn eq(&self, value: &Vec<u16>) -> bool {
        self.as_string() == Some(value.as_slice())
    }
}
impl PartialEq<&[u16]> for JsPropertyKey {
    fn eq(&self, value: &&[u16]) -> bool {
        self.as_string() == Some(*value)
    }
}
impl PartialEq<&JsPropertyKey> for JsPropertyKey {
    fn eq(&self, value: &&JsPropertyKey) -> bool {
        self == *value
    }
}

/// A JavaScript value. Strings contain UTF-16 code units, including lone surrogates.
/// Object identities are scoped to one runtime; foreign identities are rejected.
#[derive(Clone, Debug, PartialEq)]
pub enum JsValue {
    Undefined,
    Null,
    Boolean(bool),
    Number(f64),
    BigInt(JsBigInt),
    String(Arc<[u16]>),
    Symbol(JsSymbol),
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
    pub(crate) fn is_html_dda(&self) -> bool {
        matches!(self, Self::Object(id) if id & IS_HTML_DDA_BIT != 0)
    }
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Boolean(value) => *value,
            Self::Number(value) => *value != 0.0 && !value.is_nan(),
            Self::BigInt(value) => value.bit_len() != 0,
            Self::String(value) => !value.is_empty(),
            Self::Object(id) => id & IS_HTML_DDA_BIT == 0,
            _ => true,
        }
    }
    pub fn type_of(&self) -> &'static str {
        match self {
            Self::Undefined => "undefined",
            Self::Object(id) if id & IS_HTML_DDA_BIT != 0 => "undefined",
            Self::Boolean(_) => "boolean",
            Self::Number(_) => "number",
            Self::BigInt(_) => "bigint",
            Self::String(_) => "string",
            Self::Symbol(_) => "symbol",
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
