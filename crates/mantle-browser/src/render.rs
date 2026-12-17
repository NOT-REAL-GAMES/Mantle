//! Clean terminal text layout of a DOM tree (no CSS, no graphics).

use mantlescript::dom::{Document, NodeId, NodeKind};

const HIDDEN: &[&str] = &[
    "head", "script", "style", "title", "template", "noscript", "meta", "link",
];
const BLOCKS: &[&str] = &[
    "html",
    "body",
    "div",
    "p",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "aside",
    "nav",
    "ul",
    "ol",
    "table",
    "form",
    "blockquote",
    "fieldset",
    "figure",
    "dl",
    "details",
    "address",
];

fn collapse(text: &str, pre: bool) -> String {
    if pre {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    if space && !out.is_empty() {
        out.push(' ');
    }
    if out.is_empty() && space && text.chars().any(|c| c == ' ') {
        out.push(' ');
    }
    out
}

struct Layout {
    lines: Vec<String>,
    current: String,
    pending_blank: bool,
}

impl Layout {
    fn flush(&mut self) {
        let line = self.current.trim_end().to_owned();
        self.current.clear();
        if !line.trim().is_empty() {
            if self.pending_blank && !self.lines.is_empty() {
                self.lines.push(String::new());
            }
            self.pending_blank = false;
            self.lines.push(line);
        }
    }

    fn block_break(&mut self) {
        self.flush();
        self.pending_blank = true;
    }

    fn line_break(&mut self) {
        self.flush();
    }

    fn push(&mut self, text: &str) {
        self.current.push_str(text);
    }
}

fn walk(document: &Document, node: NodeId, pre: bool, layout: &mut Layout, width: usize) {
    match &document.nodes[node].kind {
        NodeKind::Text(text) => {
            let text = collapse(text, pre);
            if pre {
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        layout.line_break();
                    }
                    layout.push(line);
                }
            } else {
                layout.push(&text);
            }
        }
        NodeKind::Element { name, .. } => {
            let name = name.as_str();
            if HIDDEN.contains(&name) {
                return;
            }
            match name {
                "br" => layout.line_break(),
                "hr" => {
                    layout.block_break();
                    layout.push(&"─".repeat(width.min(72)));
                    layout.block_break();
                }
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    layout.block_break();
                    let level: usize = name[1..].parse().unwrap_or(1);
                    layout.push(&"#".repeat(level));
                    layout.push(" ");
                    children(document, node, pre, layout, width);
                    layout.block_break();
                }
                "li" => {
                    layout.line_break();
                    let ordered = document.nodes[node]
                        .parent
                        .and_then(|p| document.tag_name(p))
                        == Some("ol");
                    if ordered {
                        let index = document.nodes[node]
                            .parent
                            .map(|p| {
                                document.nodes[p]
                                    .children
                                    .iter()
                                    .filter(|&&c| document.tag_name(c) == Some("li"))
                                    .position(|&c| c == node)
                                    .unwrap_or(0)
                            })
                            .unwrap_or(0);
                        layout.push(&format!("{}. ", index + 1));
                    } else {
                        layout.push("• ");
                    }
                    children(document, node, pre, layout, width);
                    layout.line_break();
                }
                "pre" => {
                    layout.block_break();
                    children(document, node, true, layout, width);
                    layout.block_break();
                }
                "tr" => {
                    layout.line_break();
                    children(document, node, pre, layout, width);
                    layout.line_break();
                }
                "td" | "th" => {
                    children(document, node, pre, layout, width);
                    layout.push(" | ");
                }
                "a" => {
                    children(document, node, pre, layout, width);
                    if let Some(href) = document.attribute(node, "href") {
                        layout.push(&format!(" <{href}>"));
                    }
                }
                "img" => {
                    let alt = document.attribute(node, "alt").unwrap_or("");
                    layout.push(&format!("[image: {alt}]"));
                }
                "input" | "textarea" | "button" | "select" => {
                    let label = document
                        .attribute(node, "value")
                        .or_else(|| document.attribute(node, "placeholder"))
                        .unwrap_or("");
                    let text = document.text_content(node);
                    let shown = if !text.trim().is_empty() {
                        text.trim().to_owned()
                    } else {
                        label.to_owned()
                    };
                    layout.push(&format!("[{name}: {shown}]"));
                }
                "strong" | "b" => {
                    layout.push("*");
                    children(document, node, pre, layout, width);
                    layout.push("*");
                }
                "em" | "i" => {
                    layout.push("_");
                    children(document, node, pre, layout, width);
                    layout.push("_");
                }
                other if BLOCKS.contains(&other) => {
                    layout.block_break();
                    children(document, node, pre, layout, width);
                    layout.block_break();
                }
                _ => children(document, node, pre, layout, width),
            }
        }
        _ => children(document, node, pre, layout, width),
    }
}

fn children(document: &Document, node: NodeId, pre: bool, layout: &mut Layout, width: usize) {
    for &child in &document.nodes[node].children {
        walk(document, child, pre, layout, width);
    }
}

fn wrap(line: &str, width: usize) -> Vec<String> {
    if line.chars().count() <= width || line.starts_with("    ") {
        return vec![line.to_owned()];
    }
    let indent: String = line.chars().take_while(|c| *c == ' ').collect();
    let mut out = Vec::new();
    let mut current = String::new();
    for word in line.split_whitespace() {
        if !current.is_empty() && current.chars().count() + 1 + word.chars().count() > width {
            out.push(std::mem::take(&mut current));
        }
        if current.is_empty() {
            if !out.is_empty() {
                current.push_str(&indent);
            }
        } else {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

pub fn render_text(document: &Document, width: usize) -> String {
    let mut layout = Layout {
        lines: Vec::new(),
        current: String::new(),
        pending_blank: false,
    };
    let root = document
        .descendants_where(0, "body")
        .first()
        .copied()
        .unwrap_or(0);
    walk(document, root, false, &mut layout, width);
    layout.flush();
    let mut out = String::new();
    if let Some(&title) = document.descendants_where(0, "title").first() {
        let title = collapse(&document.text_content(title), false);
        if !title.trim().is_empty() {
            out.push_str(&format!("== {} ==\n\n", title.trim()));
        }
    }
    for line in layout.lines {
        if line.is_empty() {
            out.push('\n');
        } else {
            for piece in wrap(&line, width) {
                out.push_str(piece.trim_end());
                out.push('\n');
            }
        }
    }
    out
}
