//! Text-like HTML input state. Values and custom validity are document-owned,
//! bounded, and separate from the default-value content attribute.
use crate::{Document, dom::Node};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct InputValidity {
    pub value_missing: bool,
    pub type_mismatch: bool,
    pub custom_error: bool,
    pub valid: bool,
    pub will_validate: bool,
    pub validation_message: String,
}

pub(crate) fn input_type(node: &Node) -> &'static str {
    let value = node.attrs.get("type").map(String::as_str).unwrap_or("text");
    ["text", "search", "tel", "url", "email", "checkbox"]
        .into_iter()
        .find(|kind| value.eq_ignore_ascii_case(kind))
        .unwrap_or("text")
}
pub(crate) fn text_type_supported(node: &Node) -> bool {
    node.attrs.get("type").is_none_or(|value| {
        value.is_empty()
            || ["text", "search", "tel", "url", "email"]
                .iter()
                .any(|kind| value.eq_ignore_ascii_case(kind))
    })
}
fn ascii_space(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{000c}' | '\r' | ' ')
}
fn sanitize(node: &Node, value: &str) -> String {
    let value = value.replace(['\r', '\n'], "");
    match input_type(node) {
        "email" if node.attrs.contains_key("multiple") => value
            .split(',')
            .map(|v| v.trim_matches(ascii_space))
            .collect::<Vec<_>>()
            .join(","),
        "email" | "url" => value.trim_matches(ascii_space).into(),
        _ => value,
    }
}
fn current_value(node: &Node) -> String {
    if input_type(node) == "checkbox" {
        node.attrs
            .get("value")
            .cloned()
            .unwrap_or_else(|| "on".into())
    } else {
        sanitize(
            node,
            node.input_value
                .as_deref()
                .or_else(|| node.attrs.get("value").map(String::as_str))
                .unwrap_or_default(),
        )
    }
}
pub(crate) fn validate_initial_input(node: &Node) -> Result<(), String> {
    if node.tag == "input"
        && (text_type_supported(node) || input_type(node) == "checkbox")
        && current_value(node).len() > 8192
    {
        return Err(crate::error::INPUT_VALUE_BYTES.into());
    }
    Ok(())
}
fn valid_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".!#$%&'*+-/=?^_`{|}~".contains(&b))
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.as_bytes()[0].is_ascii_alphanumeric()
                && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl Document {
    fn input_index(&self, id: u64) -> Result<usize, String> {
        let index = self.web_index(id)?;
        if self.nodes[index].tag != "input" {
            return Err("input API requires an input element".into());
        }
        Ok(index)
    }
    pub fn web_input_type(&self, id: u64) -> Result<&'static str, String> {
        Ok(input_type(&self.nodes[self.input_index(id)?]))
    }
    pub fn web_input_value(&self, id: u64) -> Result<String, String> {
        let node = &self.nodes[self.input_index(id)?];
        self.charge_web_work(
            1,
            node.input_value.as_ref().map_or_else(
                || node.attrs.get("value").map_or(0, String::len),
                String::len,
            ),
        );
        Ok(current_value(node))
    }
    pub fn web_set_input_value(&mut self, id: u64, value: &str) -> Result<(), String> {
        let index = self.input_index(id)?;
        if value.len() > 8192 {
            return Err(crate::error::INPUT_VALUE_BYTES.into());
        }
        if value.contains('\0') {
            return Err("input value must contain no NUL characters".into());
        }
        if input_type(&self.nodes[index]) == "checkbox" {
            return self.web_set_attribute(id, "value", Some(value));
        }
        let released = self.nodes[index]
            .input_value
            .as_ref()
            .map_or(0, String::len);
        self.check_mutation_bytes(value.len(), released)?;
        let value = sanitize(&self.nodes[index], value);
        self.retained_dom_bytes = self.retained_dom_bytes - released + value.len();
        self.nodes[index].input_value = Some(value);
        self.nodes[index].input_value_dirty = true;
        self.geometry_snapshot = None;
        Ok(())
    }
    /// Preflight the complete result so type/value-mode changes remain atomic.
    pub(crate) fn input_set_attribute(
        &mut self,
        index: usize,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        if value.is_some_and(|v| v.contains('\0')) {
            return Err("input attribute must contain no NUL characters".into());
        }
        let old = &self.nodes[index];
        let old_bytes = old.retained_bytes();
        self.charge_web_work(1, old_bytes);
        self.check_mutation_bytes(value.map_or(0, |v| v.len() + name.len()), old_bytes)?;
        let old_type = input_type(old);
        let old_value = current_value(old);
        let mut changed = old.clone();
        if let Some(value) = value {
            changed.attrs.insert(name.into(), value.into());
        } else {
            changed.attrs.remove(name);
        }
        if name == "value" && !changed.input_value_dirty {
            changed.input_value = None;
        }
        if matches!(name, "type" | "multiple") {
            let new_type = input_type(&changed);
            if old_type != "checkbox" && new_type == "checkbox" {
                if !old_value.is_empty() {
                    changed.attrs.insert("value".into(), old_value);
                }
                changed.input_value = None;
                changed.input_value_dirty = false;
            } else if old_type == "checkbox" && new_type != "checkbox" {
                changed.input_value = None;
                changed.input_value_dirty = false;
            } else if new_type != "checkbox" {
                // Type/multiple changes sanitize the existing current value,
                // even while clean. They must not resurrect raw default bytes.
                changed.input_value = Some(sanitize(&changed, &old_value));
            }
        }
        validate_initial_input(&changed)?;
        let new_bytes = changed.retained_bytes();
        self.check_retained_dom_bytes(new_bytes, old_bytes)?;
        self.nodes[index] = changed;
        self.retained_dom_bytes = self.retained_dom_bytes - old_bytes + new_bytes;
        self.geometry_snapshot = None;
        Ok(())
    }
    pub(crate) fn input_disabled(&self, index: usize) -> bool {
        if !matches!(
            self.nodes[index].tag.as_str(),
            "input" | "button" | "select" | "textarea" | "fieldset"
        ) {
            return false;
        }
        if self.nodes[index].attrs.contains_key("disabled") {
            return true;
        }
        let mut branch = index;
        while let Some(parent) = self.nodes[branch].parent {
            self.charge_web_work(1, 0);
            let node = &self.nodes[parent];
            if node.tag == "fieldset" && node.attrs.contains_key("disabled") {
                let first_legend = node
                    .children
                    .iter()
                    .copied()
                    .find(|&i| self.nodes[i].tag == "legend");
                self.charge_web_work(node.children.len(), 0);
                if first_legend != Some(branch) {
                    return true;
                }
            }
            branch = parent;
        }
        false
    }
    pub fn web_input_disabled(&self, id: u64) -> Result<bool, String> {
        Ok(self.input_disabled(self.web_index(id)?))
    }
    pub fn web_input_user_editable(&self, id: u64) -> Result<bool, String> {
        let index = self.input_index(id)?;
        Ok(self.is_text_input(index)
            && !self.input_disabled(index)
            && !self.nodes[index].attrs.contains_key("readonly"))
    }
    pub fn web_set_custom_validity(&mut self, id: u64, message: &str) -> Result<(), String> {
        let index = self.input_index(id)?;
        if message.len() > 4096 {
            return Err(crate::error::INPUT_CUSTOM_VALIDITY.into());
        }
        if message.contains('\0') {
            return Err("custom validity message must contain no NUL characters".into());
        }
        let released = self.nodes[index].custom_validity.len();
        self.check_mutation_bytes(message.len(), released)?;
        self.retained_dom_bytes = self.retained_dom_bytes - released + message.len();
        self.nodes[index].custom_validity = message.into();
        Ok(())
    }
    pub fn web_input_validity(&self, id: u64) -> Result<InputValidity, String> {
        let index = self.input_index(id)?;
        let node = &self.nodes[index];
        let kind = input_type(node);
        if self.is_text_input(index)
            && ["pattern", "minlength", "maxlength"]
                .iter()
                .any(|name| node.attrs.contains_key(*name))
        {
            return Err("pattern and length constraint validation are not implemented".into());
        }
        let value = self.web_input_value(id)?;
        let mutable = !self.input_disabled(index)
            && !(self.is_text_input(index) && node.attrs.contains_key("readonly"));
        let value_missing = node.attrs.contains_key("required")
            && if kind == "checkbox" {
                !node.is_checked()
            } else {
                mutable && value.is_empty()
            };
        let type_mismatch = !value.is_empty()
            && match kind {
                "email" if node.attrs.contains_key("multiple") => {
                    value.split(',').any(|item| !valid_email(item))
                }
                "email" => !valid_email(&value),
                "url" => url::Url::parse(&value).is_err(),
                _ => false,
            };
        let custom_error = !node.custom_validity.is_empty();
        let valid = !(value_missing || type_mismatch || custom_error);
        let mut ancestor = node.parent;
        let mut in_datalist = false;
        while let Some(index) = ancestor {
            self.charge_web_work(1, 0);
            in_datalist |= self.nodes[index].tag == "datalist";
            ancestor = self.nodes[index].parent;
        }
        let will_validate = (self.is_text_input(index) || kind == "checkbox")
            && !self.input_disabled(index)
            && !(self.is_text_input(index) && node.attrs.contains_key("readonly"))
            && !in_datalist;
        let validation_message = if !will_validate || valid {
            String::new()
        } else if custom_error {
            node.custom_validity.clone()
        } else if value_missing {
            "Please fill out this field.".into()
        } else if kind == "email" {
            "Please enter an email address.".into()
        } else {
            "Please enter a URL.".into()
        };
        Ok(InputValidity {
            value_missing,
            type_mismatch,
            custom_error,
            valid,
            will_validate,
            validation_message,
        })
    }
}
