//! HTML script classification shared by resource discovery and parser execution.
//! Non-JavaScript MIME types are inert data blocks, not unsupported programs.
use crate::dom::Node;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScriptKind {
    Classic,
    Rustscript,
    Module,
    ImportMap,
    SpeculationRules,
    Data,
}

// JavaScript MIME type essence aliases select the same bounded classic frontend.
// Parameters are not part of an essence match and do not select a script kind.
const JAVASCRIPT_TYPES: &[&str] = &[
    "application/ecmascript",
    "application/javascript",
    "application/x-ecmascript",
    "application/x-javascript",
    "text/ecmascript",
    "text/javascript",
    "text/javascript1.0",
    "text/javascript1.1",
    "text/javascript1.2",
    "text/javascript1.3",
    "text/javascript1.4",
    "text/javascript1.5",
    "text/jscript",
    "text/livescript",
    "text/x-ecmascript",
    "text/x-javascript",
];
fn ascii_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{000c}' | '\r' | ' ')
}

pub(crate) fn script_kind(node: &Node) -> ScriptKind {
    let Some(kind) = node.attrs.get("type") else {
        return match node.attrs.get("language") {
            None => ScriptKind::Classic,
            Some(language)
                if language.is_empty()
                    || JAVASCRIPT_TYPES.iter().any(|kind| {
                        kind.strip_prefix("text/")
                            .is_some_and(|kind| language.eq_ignore_ascii_case(kind))
                    }) =>
            {
                ScriptKind::Classic
            }
            _ => ScriptKind::Data,
        };
    };
    if kind.is_empty()
        || JAVASCRIPT_TYPES
            .iter()
            .any(|mime| kind.trim_matches(ascii_space).eq_ignore_ascii_case(mime))
    {
        ScriptKind::Classic
    } else if kind.eq_ignore_ascii_case("application/rustscript") {
        ScriptKind::Rustscript
    } else if kind.eq_ignore_ascii_case("module") {
        ScriptKind::Module
    } else if kind.eq_ignore_ascii_case("importmap") {
        ScriptKind::ImportMap
    } else if kind.eq_ignore_ascii_case("speculationrules") {
        ScriptKind::SpeculationRules
    } else {
        ScriptKind::Data
    }
}
