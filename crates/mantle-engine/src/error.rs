//! Stable classification at the native boundary. Resource failures must not be
//! converted into catchable page exceptions. Messages are exact constants;
//! user-controlled substrings never determine exception severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineErrorKind {
    Resource,
    Other,
}
pub(crate) const DOM_HTML_BYTES: &str = "HTML exceeds 2 MiB document limit";
pub(crate) const DOM_DEPTH: &str = "DOM exceeds depth limit 128";
pub(crate) const DOM_MUTATION_BYTES: &str = "DOM mutation exceeds 64 KiB value limit";
pub(crate) const DOM_RETAINED_BYTES: &str = "DOM text and attributes exceed 2 MiB limit";
pub(crate) const INPUT_VALUE_BYTES: &str = "input value exceeds 8192 UTF-8 bytes";
pub(crate) const INPUT_CUSTOM_VALIDITY: &str = "custom validity message exceeds 4096 bytes";
pub(crate) const DOM_CLASS_BYTES: &str = "class value exceeds 4096 bytes";
pub(crate) const CSS_TOTAL_BYTES: &str = "stylesheets exceed 256 KiB total limit";
pub(crate) const CSS_RULES: &str = "stylesheet rule limit 1024 exceeded";
pub(crate) const DOCUMENT_RESOURCES: &str = "document resource limit 256 exceeded";
pub(crate) const DOM_PARSER_NODES: &str = "DOM node limit 10000 exceeded";
pub(crate) const DOM_FRAGMENT: &str = "DOM fragment exceeds node or depth limit";
pub(crate) const WEB_NODES: &str = "DOM node arena limit 10000 exceeded";
pub(crate) const WEB_DEPTH: &str = "DOM depth limit exceeded";
pub(crate) const WEB_CLONE_NODES: &str = "DOM node arena limit exceeded";
pub(crate) const WEB_CLONE_BYTES: &str = "DOM clone exceeds mutation limit";
pub(crate) const WEB_SERIALIZATION: &str = "DOM serialization exceeds 2 MiB limit";
pub(crate) const CSS_SHEET_BYTES: &str = "stylesheet exceeds 256 KiB limit";
pub(crate) const CSS_MEDIA_DEPTH: &str = "CSS media nesting limit exceeded";
pub(crate) const CSS_DECLARATIONS: &str = "CSS declarations per rule exceed 128";
pub(crate) const CSS_CASCADE_WORK: &str = "CSS cascade complexity limit exceeded";
pub(crate) const CSS_SELECTOR_BYTES: &str = "CSS selector exceeds 1024 bytes";
pub(crate) const CSS_SELECTOR_PARTS: &str = "CSS selector complexity limit exceeded";
pub(crate) const CSS_MATCHING_WORK: &str = "CSS matching complexity limit exceeded";
pub(crate) const CSS_CLASS_WORK: &str = "CSS class indexing complexity limit exceeded";
pub(crate) const LAYOUT_MEASUREMENT: &str =
    "native text measurement returned invalid dimensions or exceeded call limit";
pub(crate) const LAYOUT_ITEMS: &str = "display-list item limit exceeded";
pub(crate) const LAYOUT_MEASUREMENT_CALLS: &str = "native text measurement exceeded call limit";
pub(crate) const LAYOUT_DOCUMENT_COORDINATES: &str = "document layout exceeds coordinate limit";
pub(crate) const LAYOUT_COLUMNS: &str = "table column limit 256 exceeded";
pub(crate) const LAYOUT_INLINE_WORK: &str = "inline formatting work limit exceeded";
pub(crate) const LAYOUT_COORDINATES: &str = "layout coordinate limit exceeded";
pub(crate) const IMAGE_PIXELS: &str = "image dimensions exceed 4M pixel limit";
const RESOURCE_MESSAGES: &[&str] = &[
    DOM_HTML_BYTES,
    DOM_DEPTH,
    DOM_MUTATION_BYTES,
    DOM_RETAINED_BYTES,
    DOM_CLASS_BYTES,
    INPUT_CUSTOM_VALIDITY,
    INPUT_VALUE_BYTES,
    CSS_TOTAL_BYTES,
    CSS_RULES,
    DOCUMENT_RESOURCES,
    DOM_PARSER_NODES,
    DOM_FRAGMENT,
    WEB_NODES,
    WEB_DEPTH,
    WEB_CLONE_NODES,
    WEB_CLONE_BYTES,
    WEB_SERIALIZATION,
    CSS_SHEET_BYTES,
    CSS_MEDIA_DEPTH,
    CSS_DECLARATIONS,
    CSS_CASCADE_WORK,
    CSS_SELECTOR_BYTES,
    CSS_SELECTOR_PARTS,
    CSS_MATCHING_WORK,
    CSS_CLASS_WORK,
    LAYOUT_MEASUREMENT,
    LAYOUT_ITEMS,
    LAYOUT_MEASUREMENT_CALLS,
    LAYOUT_DOCUMENT_COORDINATES,
    LAYOUT_COLUMNS,
    LAYOUT_INLINE_WORK,
    LAYOUT_COORDINATES,
    IMAGE_PIXELS,
];
pub fn classify_error(message: &str) -> EngineErrorKind {
    if RESOURCE_MESSAGES.contains(&message) {
        EngineErrorKind::Resource
    } else {
        EngineErrorKind::Other
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resource_classification_is_exact_and_covers_every_quota_constant() {
        for message in RESOURCE_MESSAGES {
            assert_eq!(classify_error(message), EngineErrorKind::Resource);
            assert_eq!(
                classify_error(&format!("user text: {message}")),
                EngineErrorKind::Other
            );
        }
        assert_eq!(
            classify_error("invalid DOM hierarchy"),
            EngineErrorKind::Other
        );
    }
}
