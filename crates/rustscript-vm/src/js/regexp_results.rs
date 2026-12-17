//! RegExp match results: the match array with its `groups` and `indices`
//! properties, named capture lookups for replacement templates and code
//! point index advances.
use super::*;

/// `AdvanceStringIndex`: one code unit, or one code point with `u` or `v`.
pub(super) fn advance_string_index(text: &[u16], index: usize, unicode: bool) -> usize {
    if unicode
        && index + 1 < text.len()
        && (0xd800..=0xdbff).contains(&text[index])
        && (0xdc00..=0xdfff).contains(&text[index + 1])
    {
        index + 2
    } else {
        index + 1
    }
}

/// The capture a replacement template's `$<name>` refers to: the group of
/// that name that took part in the match, if any.
pub(super) fn named_capture(
    regex: &Regex,
    matched: &Match,
    name: &[u16],
) -> Option<(usize, usize)> {
    regex
        .group_names()
        .iter()
        .zip(&matched.captures)
        .filter(|(candidate, _)| candidate.as_deref() == Some(name))
        .find_map(|(_, capture)| *capture)
}

/// Expand `$<name>` at `index` of a replacement template. Returns the
/// captured range (if the group took part) and the template units consumed,
/// or `None` when the text is not a named reference for this pattern.
pub(super) fn named_reference(
    regex: Option<&Regex>,
    matched: &Match,
    replacement: &[u16],
    index: usize,
) -> Option<(Option<(usize, usize)>, usize)> {
    let regex = regex.filter(|regex| regex.group_names().iter().any(Option::is_some))?;
    let close = replacement[index + 2..]
        .iter()
        .position(|unit| *unit == 62)?;
    let name = &replacement[index + 2..index + 2 + close];
    Some((named_capture(regex, matched, name), close + 3))
}

impl JsRuntime {
    pub(super) fn match_array(
        &mut self,
        matched: Option<Match>,
        text: &Arc<[u16]>,
        pattern: &JsValue,
    ) -> ResultValue {
        let Some(matched) = matched else {
            return Ok(JsValue::Null);
        };
        self.charge_category(
            matched
                .captures
                .iter()
                .flatten()
                .map(|(start, end)| (end - start) as u64)
                .sum(),
            ChargeKind::String,
        )?;
        let array = self.array(
            matched
                .captures
                .iter()
                .map(|capture| {
                    Some(capture.map_or(JsValue::Undefined, |(a, b)| {
                        JsValue::utf16(text[a..b].to_vec())
                    }))
                })
                .collect(),
        )?;
        let JsValue::Object(id) = array else {
            unreachable!()
        };
        self.own_set(id, key("index"), JsValue::Number(matched.start as f64))?;
        self.own_set(id, key("input"), JsValue::utf16(text.clone()))?;
        let regex = self.regex(pattern);
        let groups = match &regex {
            Some(regex) => self.regex_groups(regex, &matched, |_, _, (a, b)| {
                Ok(JsValue::utf16(text[a..b].to_vec()))
            })?,
            None => JsValue::Undefined,
        };
        self.own_set(id, key("groups"), groups)?;
        if let Some(regex) = regex.filter(Regex::has_indices) {
            let mut pairs = Vec::with_capacity(matched.captures.len());
            for capture in &matched.captures {
                pairs.push(Some(match capture {
                    Some((a, b)) => self.array(vec![
                        Some(JsValue::Number(*a as f64)),
                        Some(JsValue::Number(*b as f64)),
                    ])?,
                    None => JsValue::Undefined,
                }));
            }
            let groups = self.regex_groups(&regex, &matched, |_, index, _| {
                Ok(pairs[index].clone().unwrap_or(JsValue::Undefined))
            })?;
            let indices = self.array(pairs.clone())?;
            let JsValue::Object(indices_id) = indices else {
                unreachable!()
            };
            self.own_set(indices_id, key("groups"), groups)?;
            self.own_set(id, key("indices"), indices)?;
        }
        Ok(array)
    }

    /// The `groups` object of a match: a null-prototype object with one
    /// property per group name in pattern order, or undefined when the
    /// pattern has no named groups. `value` builds the value of a group that
    /// took part.
    pub(super) fn regex_groups(
        &mut self,
        regex: &Regex,
        matched: &Match,
        mut value: impl FnMut(&mut Self, usize, (usize, usize)) -> ResultValue,
    ) -> ResultValue {
        let names = regex.group_names();
        if !names.iter().any(Option::is_some) {
            return Ok(JsValue::Undefined);
        }
        let groups = self.object(ObjectKind::Ordinary, None)?;
        let JsValue::Object(id) = groups else {
            unreachable!()
        };
        let mut taken: Vec<&[u16]> = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let Some(name) = name else { continue };
            // With duplicate names only one group can take part; later
            // groups must not reset its value to undefined.
            if taken.contains(&name.as_slice()) {
                continue;
            }
            let capture = matched.captures.get(index).copied().flatten();
            let property = match capture {
                Some(range) => {
                    taken.push(name);
                    value(self, index, range)?
                }
                None => JsValue::Undefined,
            };
            self.own_set(id, name.clone(), property)?;
        }
        Ok(groups)
    }
}
