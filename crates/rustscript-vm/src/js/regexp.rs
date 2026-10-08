//! Bounded UTF-16 regular expressions. Unsupported syntax is rejected, never
//! translated into a different regular-expression dialect.
use super::{JsError, JsException};
#[derive(Clone, Debug)]
pub(super) struct Regex {
    pub source: Vec<u16>,
    pub global: bool,
    pub sticky: bool,
    pub ignore_case: bool,
    pub multiline: bool,
    dot_all: bool,
    expression: Expression,
    groups: usize,
    prefix: Vec<u16>,
    prefix_failure: Vec<usize>,
}
#[derive(Clone, Debug)]
struct Expression(Vec<Vec<Term>>);
#[derive(Clone, Debug)]
struct Term {
    atom: Atom,
    min: usize,
    max: usize,
    greedy: bool,
}
#[derive(Clone, Debug)]
enum Atom {
    Literal(u16),
    Any,
    Class(Vec<(u16, u16)>, bool),
    Start,
    End,
    Boundary(bool),
    Group(Expression, Option<usize>),
    Lookahead(Expression, bool),
    Backref(usize),
}
#[derive(Clone, Debug)]
pub(super) struct Match {
    pub start: usize,
    pub end: usize,
    pub captures: Vec<Option<(usize, usize)>>,
}
#[derive(Clone)]
struct State {
    position: usize,
    captures: Vec<Option<(usize, usize)>>,
}
struct Parser<'a> {
    input: &'a [u16],
    position: usize,
    groups: usize,
    largest_backref: usize,
    terms: usize,
}
impl Regex {
    pub fn new(source: Vec<u16>, flags: &[u16]) -> Result<Self, JsException> {
        if source.len() > 4096 {
            return Err(JsException::resource(
                "regular expression source limit exceeded",
            ));
        }
        let mut global = false;
        let mut sticky = false;
        let mut ignore_case = false;
        let mut multiline = false;
        let mut dot_all = false;
        let mut seen = Vec::new();
        for flag in flags {
            if seen.contains(flag) {
                return Err(syntax("duplicate regular expression flag"));
            }
            seen.push(*flag);
            match *flag {
                103 => global = true,
                121 => sticky = true,
                105 => ignore_case = true,
                109 => multiline = true,
                115 => dot_all = true,
                100 | 117 | 118 => {}
                _ => return Err(syntax("invalid regular expression flag")),
            }
        }
        // Validate the complete flag set before capability admission. Duplicates,
        // unknown flags and mutually exclusive Unicode modes are genuine errors
        // even when another flag names an unimplemented feature.
        if seen.contains(&117) && seen.contains(&118) {
            return Err(syntax(
                "u and v regular expression flags are mutually exclusive",
            ));
        }
        if seen.contains(&117) || seen.contains(&118) {
            return Err(JsException::unsupported(
                "Unicode regular expression modes u/v are not implemented",
            ));
        }
        if seen.contains(&100) {
            return Err(JsException::unsupported(
                "regular expression match indices (d flag) are not implemented",
            ));
        }
        let mut parser = Parser {
            input: &source,
            position: 0,
            groups: 0,
            largest_backref: 0,
            terms: 0,
        };
        let expression = parser.expression(0)?;
        if parser.position != source.len() {
            return Err(syntax("unexpected regular expression delimiter"));
        }
        let groups = parser.groups;
        if parser.largest_backref > groups {
            // Non-Unicode decimal escapes beyond the capture count use Annex B
            // octal/identity rules. Treating them as an unmatched backreference
            // silently matches the empty string instead.
            return Err(JsException::unsupported(
                "legacy decimal/octal regular expression escapes are not implemented",
            ));
        }
        let prefix = mandatory_prefix(&expression, ignore_case);
        let prefix_failure = prefix_failure_table(&prefix);
        Ok(Self {
            source,
            global,
            sticky,
            ignore_case,
            multiline,
            dot_all,
            expression,
            groups,
            prefix,
            prefix_failure,
        })
    }
    pub fn dot_all(&self) -> bool {
        self.dot_all
    }
    pub fn flags(&self) -> String {
        let mut flags = String::new();
        if self.global {
            flags.push('g')
        }
        if self.ignore_case {
            flags.push('i')
        }
        if self.multiline {
            flags.push('m')
        }
        if self.dot_all {
            flags.push('s')
        }
        if self.sticky {
            flags.push('y')
        }
        flags
    }
    pub fn execute(
        &self,
        text: &[u16],
        start: usize,
        max_units: u64,
    ) -> Result<(Option<Match>, u64), JsError> {
        let mut budget = Budget {
            units: 0,
            limit: max_units.min(10_000_000),
            states: 0,
        };
        let result = self.search(text, start, &mut budget);
        match result {
            Ok(result) => Ok((result, budget.units)),
            Err(JsError::Resource(message)) => Err(JsError::Resource(format!(
                "{message} (pattern {:?}/{}, input units {}, start {}, consumed {}, available {})",
                String::from_utf16_lossy(&self.source[..self.source.len().min(96)]),
                self.flags(),
                text.len(),
                start,
                budget.units,
                budget.limit
            ))),
            Err(error) => Err(error),
        }
    }
    fn search(
        &self,
        text: &[u16],
        start: usize,
        budget: &mut Budget,
    ) -> Result<Option<Match>, JsError> {
        if start > text.len() {
            return Ok(None);
        }
        // A literal prefix common to every alternative is a necessary match
        // condition. KMP finds candidate offsets in linear time without
        // allocating backtracking/capture states at each rejected code unit.
        // The full matcher still checks every candidate, preserving anchors,
        // captures, alternation priority and greedy/lazy choices.
        if !self.sticky && !self.prefix.is_empty() {
            let mut matched = 0;
            for (position, unit) in text.iter().copied().enumerate().skip(start) {
                budget.tick()?;
                let unit = if self.ignore_case { fold(unit) } else { unit };
                while matched != 0 && self.prefix[matched] != unit {
                    budget.tick()?;
                    matched = self.prefix_failure[matched - 1];
                }
                if self.prefix[matched] == unit {
                    matched += 1;
                }
                if matched == self.prefix.len() {
                    if let Some(result) = self.match_at(text, position + 1 - matched, budget)? {
                        return Ok(Some(result));
                    }
                    matched = self.prefix_failure[matched - 1];
                }
            }
            return Ok(None);
        }
        for position in start..=text.len() {
            budget.tick()?;
            if let Some(result) = self.match_at(text, position, budget)? {
                return Ok(Some(result));
            }
            if self.sticky {
                break;
            }
        }
        Ok(None)
    }
    fn match_at(
        &self,
        text: &[u16],
        position: usize,
        budget: &mut Budget,
    ) -> Result<Option<Match>, JsError> {
        let state = State {
            position,
            captures: vec![None; self.groups + 1],
        };
        let mut matches = self.expression(&self.expression, text, state, budget, 0)?;
        Ok(matches.drain(..).next().map(|mut matched| {
            matched.captures[0] = Some((position, matched.position));
            Match {
                start: position,
                end: matched.position,
                captures: matched.captures,
            }
        }))
    }
    fn expression(
        &self,
        expression: &Expression,
        text: &[u16],
        state: State,
        budget: &mut Budget,
        depth: usize,
    ) -> Result<Vec<State>, JsError> {
        budget.tick()?;
        if depth > 128 {
            return Err(limit("regular expression nesting exceeded"));
        }
        let mut result = Vec::new();
        for sequence in &expression.0 {
            result.extend(self.sequence(sequence, 0, text, state.clone(), budget, depth + 1)?);
            if result.len() > 4096 {
                return Err(limit("regular expression state limit exceeded"));
            }
        }
        Ok(result)
    }
    fn sequence(
        &self,
        sequence: &[Term],
        index: usize,
        text: &[u16],
        state: State,
        budget: &mut Budget,
        depth: usize,
    ) -> Result<Vec<State>, JsError> {
        budget.tick()?;
        if depth > 128 {
            return Err(limit("regular expression nesting exceeded"));
        }
        let Some(term) = sequence.get(index) else {
            return Ok(vec![state]);
        };
        let mut levels = vec![vec![state]];
        for count in 0..term.max.min(text.len() + 1) {
            let mut next = Vec::new();
            for state in &levels[count] {
                for matched in self.atom(&term.atom, text, state.clone(), budget, depth + 1)? {
                    if matched.position == state.position && count >= term.min {
                        continue;
                    }
                    budget.state()?;
                    next.push(matched)
                }
            }
            if next.is_empty() {
                break;
            }
            levels.push(next);
        }
        let mut result = Vec::new();
        let counts: Box<dyn Iterator<Item = usize>> = if term.greedy {
            Box::new((term.min..levels.len()).rev())
        } else {
            Box::new(term.min..levels.len())
        };
        for count in counts {
            for state in &levels[count] {
                result.extend(self.sequence(
                    sequence,
                    index + 1,
                    text,
                    state.clone(),
                    budget,
                    depth + 1,
                )?);
                if result.len() > 4096 {
                    return Err(limit("regular expression state limit exceeded"));
                }
            }
        }
        Ok(result)
    }
    fn atom(
        &self,
        atom: &Atom,
        text: &[u16],
        mut state: State,
        budget: &mut Budget,
        depth: usize,
    ) -> Result<Vec<State>, JsError> {
        budget.tick()?;
        let at = state.position;
        let current = text.get(at).copied();
        let matches = match atom {
            Atom::Literal(expected) => {
                current.is_some_and(|actual| same(actual, *expected, self.ignore_case))
            }
            Atom::Any => current.is_some_and(|actual| self.dot_all || !line_terminator(actual)),
            Atom::Class(ranges, negative) => current.is_some_and(|actual| {
                ranges.iter().any(|(start, end)| {
                    (*start..=*end).contains(&actual)
                        || self.ignore_case
                            && ((*start..=*end).contains(&fold(actual))
                                || (*start..=*end).contains(&lower_fold(actual)))
                }) != *negative
            }),
            Atom::Start => {
                return Ok(
                    if at == 0 || self.multiline && at > 0 && line_terminator(text[at - 1]) {
                        vec![state]
                    } else {
                        Vec::new()
                    },
                );
            }
            Atom::End => {
                return Ok(
                    if at == text.len() || self.multiline && current.is_some_and(line_terminator) {
                        vec![state]
                    } else {
                        Vec::new()
                    },
                );
            }
            Atom::Boundary(positive) => {
                let previous = at > 0 && word(text[at - 1]);
                let next = current.is_some_and(word);
                return Ok(if (previous != next) == *positive {
                    vec![state]
                } else {
                    Vec::new()
                });
            }
            Atom::Group(expression, index) => {
                let mut states = self.expression(expression, text, state, budget, depth + 1)?;
                if let Some(index) = index {
                    for state in &mut states {
                        state.captures[*index] = Some((at, state.position));
                    }
                }
                return Ok(states);
            }
            Atom::Lookahead(expression, positive) => {
                let states = self.expression(expression, text, state.clone(), budget, depth + 1)?;
                if *positive {
                    if let Some(mut matched) = states.into_iter().next() {
                        matched.position = at;
                        return Ok(vec![matched]);
                    }
                    return Ok(Vec::new());
                }
                return Ok(if states.is_empty() {
                    vec![state]
                } else {
                    Vec::new()
                });
            }
            Atom::Backref(index) => {
                let Some(Some((start, end))) = state.captures.get(*index) else {
                    return Ok(vec![state]);
                };
                let size = end - start;
                if let Some(slice) = text.get(at..at + size) {
                    for (actual, expected) in slice.iter().zip(&text[*start..*end]) {
                        budget.tick()?;
                        if !same(*actual, *expected, self.ignore_case) {
                            return Ok(Vec::new());
                        }
                    }
                    state.position += size;
                    return Ok(vec![state]);
                }
                return Ok(Vec::new());
            }
        };
        if matches {
            state.position += 1;
            Ok(vec![state])
        } else {
            Ok(Vec::new())
        }
    }
}
struct Budget {
    units: u64,
    limit: u64,
    states: usize,
}
fn mandatory_prefix(expression: &Expression, insensitive: bool) -> Vec<u16> {
    let mut common: Option<Vec<u16>> = None;
    for sequence in &expression.0 {
        let mut prefix = Vec::new();
        for term in sequence {
            let Atom::Literal(unit) = term.atom else {
                break;
            };
            let unit = if insensitive { fold(unit) } else { unit };
            // A short prefix is sufficient for filtering, and quantified
            // literals must never allocate based on an authored repeat count.
            let count = term.min.min(64 - prefix.len());
            prefix.extend(std::iter::repeat_n(unit, count));
            if term.min != term.max || prefix.len() == 64 {
                break;
            }
        }
        if let Some(common) = &mut common {
            let length = common
                .iter()
                .zip(&prefix)
                .take_while(|(a, b)| a == b)
                .count();
            common.truncate(length);
        } else {
            common = Some(prefix);
        }
        if common.as_ref().is_some_and(Vec::is_empty) {
            break;
        }
    }
    common.unwrap_or_default()
}
fn prefix_failure_table(prefix: &[u16]) -> Vec<usize> {
    let mut table = vec![0; prefix.len()];
    let mut matched = 0;
    for index in 1..prefix.len() {
        while matched != 0 && prefix[matched] != prefix[index] {
            matched = table[matched - 1];
        }
        if prefix[matched] == prefix[index] {
            matched += 1;
        }
        table[index] = matched;
    }
    table
}
impl Budget {
    fn tick(&mut self) -> Result<(), JsError> {
        self.units += 1;
        if self.units > self.limit {
            Err(limit("regular expression execution fuel exhausted"))
        } else {
            Ok(())
        }
    }
    fn state(&mut self) -> Result<(), JsError> {
        self.states += 1;
        if self.states > 4096 {
            Err(limit("regular expression state allocation limit exceeded"))
        } else {
            Ok(())
        }
    }
}
impl Parser<'_> {
    fn peek(&self) -> Option<u16> {
        self.input.get(self.position).copied()
    }
    fn next(&mut self) -> Option<u16> {
        let value = self.peek();
        self.position += usize::from(value.is_some());
        value
    }
    fn expression(&mut self, depth: usize) -> Result<Expression, JsException> {
        if depth > 32 {
            return Err(JsException::resource(
                "regular expression parse nesting exceeded",
            ));
        }
        let mut alternatives = Vec::new();
        loop {
            let mut sequence = Vec::new();
            while self.peek().is_some_and(|c| c != 41 && c != 124) {
                self.terms += 1;
                if self.terms > 128 {
                    return Err(JsException::resource(
                        "regular expression term limit exceeded",
                    ));
                }
                sequence.push(self.term(depth)?);
            }
            alternatives.push(sequence);
            if self.peek() == Some(124) {
                self.next();
            } else {
                break;
            }
        }
        Ok(Expression(alternatives))
    }
    fn term(&mut self, depth: usize) -> Result<Term, JsException> {
        let atom = match self.next().ok_or_else(|| syntax("missing atom"))? {
            46 => Atom::Any,
            94 => Atom::Start,
            36 => Atom::End,
            91 => self.class()?,
            92 => self.escape(false)?,
            40 => {
                let mut capture = true;
                let mut lookahead = None;
                if self.peek() == Some(63) {
                    self.next();
                    match self.next() {
                        Some(58) => capture = false,
                        Some(61) => {
                            capture = false;
                            lookahead = Some(true)
                        }
                        Some(33) => {
                            capture = false;
                            lookahead = Some(false)
                        }
                        Some(60) => {
                            return Err(JsException::unsupported(
                                "named captures and lookbehind are not implemented",
                            ));
                        }
                        Some(105 | 109 | 115 | 45) => {
                            return Err(JsException::unsupported(
                                "regular expression modifier groups are not implemented",
                            ));
                        }
                        _ => return Err(syntax("invalid group syntax")),
                    }
                }
                let index = if capture {
                    self.groups += 1;
                    if self.groups > 32 {
                        return Err(JsException::resource(
                            "regular expression capture limit exceeded",
                        ));
                    }
                    Some(self.groups)
                } else {
                    None
                };
                let expression = self.expression(depth + 1)?;
                if self.next() != Some(41) {
                    return Err(syntax("unclosed group"));
                }
                if let Some(positive) = lookahead {
                    Atom::Lookahead(expression, positive)
                } else {
                    Atom::Group(expression, index)
                }
            }
            42 | 43 | 63 => return Err(syntax("quantifier has no atom")),
            literal => Atom::Literal(literal),
        };
        let (mut min, mut max) = (1, 1);
        match self.peek() {
            Some(42) => {
                self.next();
                min = 0;
                max = usize::MAX
            }
            Some(43) => {
                self.next();
                max = usize::MAX
            }
            Some(63) => {
                self.next();
                min = 0
            }
            Some(123) => {
                let saved = self.position;
                self.next();
                if let Some(first) = self.integer() {
                    min = first;
                    max = first;
                    if self.peek() == Some(44) {
                        self.next();
                        max = self.integer().unwrap_or(usize::MAX)
                    }
                    if self.next() != Some(125) {
                        self.position = saved;
                        min = 1;
                        max = 1
                    } else if max < min {
                        return Err(syntax("invalid quantifier range"));
                    }
                } else {
                    self.position = saved
                }
            }
            _ => {}
        }
        let greedy = if self.peek() == Some(63) && (min != 1 || max != 1) {
            self.next();
            false
        } else {
            true
        };
        Ok(Term {
            atom,
            min,
            max,
            greedy,
        })
    }
    fn integer(&mut self) -> Option<usize> {
        let mut value = 0usize;
        let mut any = false;
        while self.peek().is_some_and(|v| (48..=57).contains(&v)) {
            any = true;
            value = value
                .saturating_mul(10)
                .saturating_add(usize::from(self.next()? - 48));
        }
        if any { Some(value) } else { None }
    }
    fn escape(&mut self, class: bool) -> Result<Atom, JsException> {
        let unit = self.next().ok_or_else(|| syntax("trailing escape"))?;
        Ok(match unit {
            100 => Atom::Class(vec![(48, 57)], false),
            68 => Atom::Class(vec![(48, 57)], true),
            119 => Atom::Class(vec![(48, 57), (65, 90), (95, 95), (97, 122)], false),
            87 => Atom::Class(vec![(48, 57), (65, 90), (95, 95), (97, 122)], true),
            115 => Atom::Class(whitespace(), false),
            83 => Atom::Class(whitespace(), true),
            98 => {
                if class {
                    Atom::Literal(8)
                } else {
                    Atom::Boundary(true)
                }
            }
            66 => {
                if class {
                    Atom::Literal(66)
                } else {
                    Atom::Boundary(false)
                }
            }
            110 => Atom::Literal(10),
            114 => Atom::Literal(13),
            116 => Atom::Literal(9),
            118 => Atom::Literal(11),
            102 => Atom::Literal(12),
            48 => {
                if self.peek().is_some_and(|unit| (48..=57).contains(&unit)) {
                    return Err(JsException::unsupported(
                        "legacy octal regular expression escapes are not implemented",
                    ));
                }
                Atom::Literal(0)
            }
            120 | 117 => {
                let count = if unit == 120 { 2 } else { 4 };
                let mut value = 0u16;
                for _ in 0..count {
                    let digit = self
                        .next()
                        .and_then(|c| char::from_u32(u32::from(c)))
                        .and_then(|c| c.to_digit(16))
                        .ok_or_else(|| {
                            JsException::unsupported(
                                "legacy non-hexadecimal x/u escapes are not implemented",
                            )
                        })?;
                    value = (value << 4) | digit as u16;
                }
                Atom::Literal(value)
            }
            49..=57 => {
                let mut index = usize::from(unit - 48);
                while self.peek().is_some_and(|c| (48..=57).contains(&c)) {
                    index = index
                        .saturating_mul(10)
                        .saturating_add(usize::from(self.next().unwrap_or(48) - 48))
                }
                if class {
                    return Err(JsException::unsupported(
                        "legacy octal/identity class escapes are not implemented",
                    ));
                }
                self.largest_backref = self.largest_backref.max(index);
                Atom::Backref(index)
            }
            99 => {
                let letter = self.next().ok_or_else(|| {
                    JsException::unsupported("legacy nonletter control escapes are not implemented")
                })?;
                if !((65..=90).contains(&letter) || (97..=122).contains(&letter)) {
                    return Err(JsException::unsupported(
                        "legacy nonletter control escapes are not implemented",
                    ));
                }
                Atom::Literal(letter % 32)
            }
            literal => Atom::Literal(literal),
        })
    }
    fn class(&mut self) -> Result<Atom, JsException> {
        let negative = self.peek() == Some(94);
        if negative {
            self.next();
        }
        let mut ranges = Vec::new();
        while self.peek() != Some(93) {
            let Some(unit) = self.next() else {
                return Err(syntax("unclosed character class"));
            };
            let atom = if unit == 92 {
                self.escape(true)?
            } else {
                Atom::Literal(unit)
            };
            match atom {
                Atom::Literal(start) => {
                    if self.peek() == Some(45) && self.input.get(self.position + 1) != Some(&93) {
                        self.next();
                        let end = self.next().ok_or_else(|| syntax("unclosed range"))?;
                        let end = if end == 92 {
                            match self.escape(true)? {
                                Atom::Literal(value) => value,
                                _ => {
                                    return Err(JsException::unsupported(
                                        "legacy class-escape range endpoints are not implemented",
                                    ));
                                }
                            }
                        } else {
                            end
                        };
                        if end < start {
                            return Err(syntax("reversed character range"));
                        }
                        ranges.push((start, end))
                    } else {
                        ranges.push((start, start))
                    }
                }
                Atom::Class(mut nested, false) => ranges.append(&mut nested),
                Atom::Class(nested, true) => {
                    ranges.extend(complement(nested));
                }
                _ => return Err(JsException::unsupported("unsupported class atom")),
            }
        }
        self.next();
        Ok(Atom::Class(ranges, negative))
    }
}
fn whitespace() -> Vec<(u16, u16)> {
    vec![
        (9, 13),
        (32, 32),
        (160, 160),
        (0x1680, 0x1680),
        (0x2000, 0x200a),
        (0x2028, 0x2029),
        (0x202f, 0x202f),
        (0x205f, 0x205f),
        (0x3000, 0x3000),
        (0xfeff, 0xfeff),
    ]
}
fn line_terminator(unit: u16) -> bool {
    matches!(unit, 10 | 13 | 0x2028 | 0x2029)
}
fn word(unit: u16) -> bool {
    (48..=57).contains(&unit)
        || (65..=90).contains(&unit)
        || (97..=122).contains(&unit)
        || unit == 95
}
fn fold(unit: u16) -> u16 {
    char::from_u32(u32::from(unit))
        .and_then(|c| {
            let mut folded = c.to_uppercase();
            let result = folded.next()?;
            if folded.next().is_none()
                && result as u32 <= 0xffff
                && !(unit >= 128 && (result as u32) < 128)
            {
                Some(result as u16)
            } else {
                None
            }
        })
        .unwrap_or(unit)
}
fn same(a: u16, b: u16, insensitive: bool) -> bool {
    a == b || insensitive && fold(a) == fold(b)
}
fn syntax(message: &str) -> JsException {
    JsException::syntax_error(message)
}
fn limit(message: &str) -> JsError {
    JsError::Resource(message.into())
}

fn complement(mut ranges: Vec<(u16, u16)>) -> Vec<(u16, u16)> {
    ranges.sort_unstable();
    let mut result = Vec::new();
    let mut cursor = 0u32;
    for (start, end) in ranges {
        if u32::from(start) > cursor {
            result.push((cursor as u16, start - 1));
        }
        cursor = cursor.max(u32::from(end) + 1);
    }
    if cursor <= 65535 {
        result.push((cursor as u16, 65535));
    }
    result
}
fn lower_fold(unit: u16) -> u16 {
    char::from_u32(u32::from(unit))
        .and_then(|ch| {
            let mut chars = ch.to_lowercase();
            let first = chars.next()?;
            if chars.next().is_none()
                && first as u32 <= 65535
                && !(unit >= 128 && (first as u32) < 128)
            {
                Some(first as u16)
            } else {
                None
            }
        })
        .unwrap_or(unit)
}

#[cfg(test)]
mod prefix_tests {
    use super::*;
    fn matched(pattern: &str, flags: &str, text: &str, start: usize) -> Option<(usize, usize)> {
        Regex::new(
            pattern.encode_utf16().collect(),
            &flags.encode_utf16().collect::<Vec<_>>(),
        )
        .unwrap()
        .execute(&text.encode_utf16().collect::<Vec<_>>(), start, 100_000)
        .unwrap()
        .0
        .map(|m| (m.start, m.end))
    }
    #[test]
    fn prefix_preserves_alternatives_overlaps_quantifiers_and_case() {
        assert_eq!(matched("abca|abcb", "", "xxabcb", 0), Some((2, 6)));
        assert_eq!(matched("ab|abc", "", "xxabc", 0), Some((2, 4)));
        assert_eq!(matched("a{2,3}b", "", "aaaab", 0), Some((1, 5)));
        assert_eq!(matched("a?b", "", "xxb", 0), Some((2, 3)));
        assert_eq!(matched("a{0}b", "", "xxb", 0), Some((2, 3)));
        assert_eq!(matched("Ab|aC", "i", "xxaC", 0), Some((2, 4)));
        assert_eq!(matched("éx", "i", "xxÉX", 0), Some((2, 4)));
        assert_eq!(matched("needle", "y", "xneedle", 0), None);
        assert_eq!(matched("needle", "y", "xneedle", 1), Some((1, 7)));
        assert_eq!(matched("", "", "x", 1), Some((1, 1)));
    }
    #[test]
    fn prefix_search_skips_non_candidates_with_linear_charged_work() {
        let regex = Regex::new("entry.key=(-?[0-9]+)".encode_utf16().collect(), &[]).unwrap();
        let text = format!("{}entry.key=123", "x".repeat(10_000))
            .encode_utf16()
            .collect::<Vec<_>>();
        let (result, units) = regex.execute(&text, 0, 12_000).unwrap();
        let result = result.unwrap();
        assert_eq!((result.start, result.end), (10_000, text.len()));
        assert_eq!(result.captures[1], Some((10_010, 10_013)));
        assert!(units < 12_000);
    }
    #[test]
    fn prefix_search_still_enforces_and_describes_quotas() {
        let regex = Regex::new("needle".encode_utf16().collect(), &[]).unwrap();
        let error = regex
            .execute(&vec![120; 1000], 0, 10)
            .unwrap_err()
            .to_string();
        assert!(error.contains("pattern \"needle\""));
        assert!(error.contains("input units 1000"));
        assert!(error.contains("available 10"));
    }
    #[test]
    fn backreference_comparisons_consume_proportional_fuel() {
        let first = Regex::new("^(a{64})$".encode_utf16().collect(), &[]).unwrap();
        let repeated = Regex::new("^(a{64})\\1$".encode_utf16().collect(), &[]).unwrap();
        let (_, baseline) = first.execute(&[97; 64], 0, 100_000).unwrap();
        let (result, charged) = repeated.execute(&[97; 128], 0, 100_000).unwrap();
        assert!(result.is_some());
        assert!(charged >= baseline + 64);
        assert!(matches!(
            repeated.execute(&[97; 128], 0, baseline + 32),
            Err(JsError::Resource(_))
        ));
    }
}
