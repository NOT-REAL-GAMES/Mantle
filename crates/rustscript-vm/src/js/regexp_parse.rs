//! Pattern parser for the bounded regular-expression engine.
//!
//! Follows the ECMA-262 2025 Pattern grammar: the Annex B web-compatibility
//! grammar without `u` or `v`, the strict grammar with either, class set
//! notation with `v`, named groups (duplicates allowed in different
//! alternatives), lookbehind and modifier groups. Modifier and flag state is
//! resolved here, so every leaf of the tree carries its own matching mode.
use super::JsException;
use super::regexp_sets::{self as sets, CodeSet, Folding, MAX_CODE_POINT, Property};

pub(super) const UNBOUNDED: u32 = u32::MAX;
/// Capture groups, terms and nesting of groups or class sets one pattern may
/// have. The pinned Test262 ES2025 corpus needs 200 groups, 205 terms and 200
/// nested groups (`S15.10.2.8_A3_T15`).
const MAX_GROUPS: usize = 256;
const MAX_TERMS: usize = 256;
pub(super) const MAX_DEPTH: usize = 256;
/// Nesting a pattern may have and still be built on its caller's stack. A
/// deeper pattern is built on a stack of its own (`Regex::new`).
pub(super) const INLINE_DEPTH: usize = 32;
/// Lookarounds one inside another. The matcher runs each lookaround body as
/// a nested call on the stack of the thread that runs the script, so this
/// bound stays where the nesting bound was.
const MAX_LOOK_DEPTH: usize = 32;

#[derive(Clone, Debug)]
pub(super) enum Node {
    Empty,
    Char {
        value: u32,
        fold: bool,
    },
    Any {
        dot_all: bool,
    },
    Set {
        set: usize,
        invert: bool,
    },
    /// Strings of two or more characters from a `v`-mode class, tried longest
    /// first.
    Strings {
        strings: usize,
        fold: bool,
    },
    Start {
        multiline: bool,
    },
    End {
        multiline: bool,
    },
    Boundary {
        negated: bool,
        fold: bool,
    },
    Group {
        node: Box<Node>,
        index: Option<usize>,
    },
    Look {
        node: Box<Node>,
        behind: bool,
        negative: bool,
    },
    Backref {
        groups: Vec<usize>,
        fold: bool,
    },
    NamedBackref {
        name: Vec<u16>,
        fold: bool,
    },
    Repeat {
        node: Box<Node>,
        min: u32,
        max: u32,
        greedy: bool,
        /// Capture groups inside the repeated atom, as `first..=last`.
        groups: (usize, usize),
    },
    Concat(Vec<Node>),
    Alternate(Vec<Node>),
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Flags {
    pub ignore_case: bool,
    pub multiline: bool,
    pub dot_all: bool,
    /// `u` or `v`: patterns and input are sequences of code points.
    pub unicode: bool,
    /// `v`: class set notation and properties of strings.
    pub sets: bool,
}

pub(super) struct Parsed {
    pub node: Node,
    pub sets: Vec<CodeSet>,
    pub strings: Vec<Vec<Vec<u32>>>,
    pub groups: usize,
    /// The name of each capture group, indexed by group number.
    pub names: Vec<Option<Vec<u16>>>,
}

/// The (disjunction, alternative) pairs that enclose a position.
type AlternativePath = Vec<(usize, usize)>;

struct Parser {
    input: Vec<u32>,
    position: usize,
    flags: Flags,
    /// Whether `\k` is a named backreference rather than an identity escape.
    named: bool,
    total_groups: usize,
    groups: usize,
    terms: usize,
    sets: Vec<CodeSet>,
    strings: Vec<Vec<Vec<u32>>>,
    names: Vec<Option<Vec<u16>>>,
    /// For each named group, the alternatives that enclose it.
    name_paths: Vec<(Vec<u16>, AlternativePath)>,
    path: AlternativePath,
    disjunctions: usize,
    references: Vec<Vec<u16>>,
    /// Nesting this parse may reach, and whether it stopped there.
    max_depth: usize,
    too_deep: bool,
    /// Lookarounds that enclose the current position.
    looks: usize,
}

/// One element of a `v`-mode class: single code points plus longer (or
/// empty) strings.
#[derive(Clone, Default)]
struct ClassValue {
    set: CodeSet,
    strings: Vec<Vec<u32>>,
}

enum ClassAtom {
    Char(u32),
    Set(CodeSet),
}

const fn ch(value: char) -> u32 {
    value as u32
}

fn syntax(message: &str) -> JsException {
    JsException::syntax_error(message)
}

fn is_digit(value: u32) -> bool {
    (48..=57).contains(&value)
}

fn hex_value(value: u32) -> Option<u32> {
    char::from_u32(value).and_then(|value| value.to_digit(16))
}

fn is_syntax_character(value: u32) -> bool {
    char::from_u32(value).is_some_and(|value| "^$\\.*+?()[]{}|".contains(value))
}

fn white_space() -> CodeSet {
    CodeSet::from_ranges(vec![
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
    ])
}

/// Count capturing groups and detect group names lexically, as the grammar
/// needs both before the pattern can be parsed.
fn scan_groups(input: &[u32], class_sets: bool) -> (usize, bool) {
    let (mut count, mut named, mut index) = (0, false, 0);
    while index < input.len() {
        match input[index] {
            92 => index += 1,
            91 => {
                let mut depth = 1;
                index += 1;
                while index < input.len() && depth > 0 {
                    match input[index] {
                        92 => index += 1,
                        91 if class_sets => depth += 1,
                        93 => depth -= 1,
                        _ => {}
                    }
                    index += 1;
                }
                continue;
            }
            40 => {
                if input.get(index + 1) != Some(&63) {
                    count += 1;
                } else if input.get(index + 2) == Some(&60)
                    && !matches!(input.get(index + 3), Some(61 | 33))
                {
                    count += 1;
                    named = true;
                }
            }
            _ => {}
        }
        index += 1;
    }
    (count, named)
}

/// Parse `source` with nesting up to `max_depth` (at most `MAX_DEPTH`).
/// `Ok(None)` means the pattern nests deeper than `max_depth` and that bound
/// is below `MAX_DEPTH`: the caller may parse again with more stack.
pub(super) fn parse(
    source: &[u16],
    flags: Flags,
    max_depth: usize,
) -> Result<Option<Parsed>, JsException> {
    let input: Vec<u32> = if flags.unicode {
        let mut input = Vec::with_capacity(source.len());
        let mut index = 0;
        while index < source.len() {
            let unit = u32::from(source[index]);
            if (0xd800..=0xdbff).contains(&unit)
                && let Some(next) = source.get(index + 1)
                && (0xdc00..=0xdfff).contains(next)
            {
                input.push(0x10000 + ((unit - 0xd800) << 10) + (u32::from(*next) - 0xdc00));
                index += 2;
            } else {
                input.push(unit);
                index += 1;
            }
        }
        input
    } else {
        source.iter().map(|unit| u32::from(*unit)).collect()
    };
    let (total_groups, has_names) = scan_groups(&input, flags.sets);
    if total_groups > MAX_GROUPS {
        return Err(JsException::resource(
            "regular expression capture limit exceeded",
        ));
    }
    let mut parser = Parser {
        input,
        position: 0,
        flags,
        named: flags.unicode || has_names,
        total_groups,
        groups: 0,
        terms: 0,
        sets: Vec::new(),
        strings: Vec::new(),
        names: vec![None; total_groups + 1],
        name_paths: Vec::new(),
        path: Vec::new(),
        disjunctions: 0,
        references: Vec::new(),
        max_depth: max_depth.min(MAX_DEPTH),
        too_deep: false,
        looks: 0,
    };
    let node = match parser.disjunction(0) {
        Ok(node) => node,
        Err(_) if parser.too_deep && parser.max_depth < MAX_DEPTH => return Ok(None),
        Err(error) => return Err(error),
    };
    if parser.position != parser.input.len() {
        return Err(syntax("unmatched ')' in regular expression"));
    }
    for reference in &parser.references {
        if !parser.name_paths.iter().any(|(name, _)| name == reference) {
            return Err(syntax("named backreference to an undefined group"));
        }
    }
    Ok(Some(Parsed {
        node,
        sets: parser.sets,
        strings: parser.strings,
        groups: parser.groups,
        names: parser.names,
    }))
}

impl Parser {
    fn peek(&self) -> Option<u32> {
        self.input.get(self.position).copied()
    }
    fn peek_at(&self, offset: usize) -> Option<u32> {
        self.input.get(self.position + offset).copied()
    }
    fn next(&mut self) -> Option<u32> {
        let value = self.peek();
        self.position += usize::from(value.is_some());
        value
    }
    fn eat(&mut self, value: u32) -> bool {
        let matched = self.peek() == Some(value);
        self.position += usize::from(matched);
        matched
    }
    fn folding(&self) -> Folding {
        if self.flags.unicode {
            Folding::Unicode
        } else {
            Folding::Legacy
        }
    }
    /// `AllCharacters(rer)`: the universe a complement is taken in.
    fn universe(&self) -> CodeSet {
        if self.flags.sets && self.flags.ignore_case {
            CodeSet::fold_fixed_points()
        } else if self.flags.unicode {
            CodeSet::range(0, MAX_CODE_POINT)
        } else {
            CodeSet::range(0, 0xffff)
        }
    }
    /// `MaybeSimpleCaseFolding(rer, A)` for single code points.
    fn maybe_fold(&self, set: CodeSet) -> CodeSet {
        if self.flags.sets && self.flags.ignore_case {
            set.simple_fold()
        } else {
            set
        }
    }
    fn maybe_fold_point(&self, value: u32) -> u32 {
        if self.flags.sets && self.flags.ignore_case {
            sets::simple_fold(value)
        } else {
            value
        }
    }
    /// A `CharacterSetMatcher` for `set`: under ignoreCase the stored set is
    /// closed over canonical equivalence so matching is a membership test.
    fn set_node(&mut self, set: CodeSet, invert: bool) -> Node {
        let set = if self.flags.ignore_case {
            set.case_closure(self.folding())
        } else {
            set
        };
        self.sets.push(set);
        Node::Set {
            set: self.sets.len() - 1,
            invert,
        }
    }
    fn char_node(&self, value: u32) -> Node {
        if self.flags.ignore_case {
            let folding = self.folding();
            let canonical = sets::canonical(value, folding);
            // Only characters that share their canonical form with another
            // need the folding comparison.
            if canonical != value
                || !CodeSet::single(value)
                    .case_closure(folding)
                    .eq(&CodeSet::single(value))
            {
                return Node::Char {
                    value: canonical,
                    fold: true,
                };
            }
        }
        Node::Char { value, fold: false }
    }

    fn disjunction(&mut self, depth: usize) -> Result<Node, JsException> {
        if depth > self.max_depth {
            self.too_deep = true;
            return Err(JsException::resource(
                "regular expression parse nesting exceeded",
            ));
        }
        let id = self.disjunctions;
        self.disjunctions += 1;
        let mut alternatives = Vec::new();
        loop {
            self.path.push((id, alternatives.len()));
            let alternative = self.alternative(depth);
            self.path.pop();
            alternatives.push(alternative?);
            if !self.eat(ch('|')) {
                break;
            }
        }
        if alternatives.len() == 1 {
            return Ok(alternatives.remove(0));
        }
        // Alternatives that each match exactly one character are one set:
        // the same matches, without a backtracking state per alternative.
        let mut merged = Some(CodeSet::new());
        for alternative in &alternatives {
            merged = match (merged, alternative) {
                (Some(set), Node::Char { value, fold }) => {
                    let single = CodeSet::single(*value);
                    Some(set.union(&if *fold {
                        single.case_closure(self.folding())
                    } else {
                        single
                    }))
                }
                (
                    Some(set),
                    Node::Set {
                        set: other,
                        invert: false,
                    },
                ) => Some(set.union(&self.sets[*other])),
                _ => None,
            };
        }
        Ok(match merged {
            Some(set) => {
                self.sets.push(set);
                Node::Set {
                    set: self.sets.len() - 1,
                    invert: false,
                }
            }
            None => Node::Alternate(alternatives),
        })
    }
    fn alternative(&mut self, depth: usize) -> Result<Node, JsException> {
        let mut terms = Vec::new();
        while self.peek().is_some_and(|c| c != ch(')') && c != ch('|')) {
            self.terms += 1;
            if self.terms > MAX_TERMS {
                return Err(JsException::resource(
                    "regular expression term limit exceeded",
                ));
            }
            terms.push(self.term(depth)?);
        }
        Ok(match terms.len() {
            0 => Node::Empty,
            1 => terms.remove(0),
            _ => Node::Concat(terms),
        })
    }
    fn term(&mut self, depth: usize) -> Result<Node, JsException> {
        let groups_before = self.groups;
        let unit = self.next().ok_or_else(|| syntax("missing atom"))?;
        let mut quantifiable = true;
        let atom = match char::from_u32(unit).unwrap_or('\u{fffd}') {
            '^' => {
                quantifiable = false;
                Node::Start {
                    multiline: self.flags.multiline,
                }
            }
            '$' => {
                quantifiable = false;
                Node::End {
                    multiline: self.flags.multiline,
                }
            }
            '.' => Node::Any {
                dot_all: self.flags.dot_all,
            },
            '[' => self.class(depth)?,
            '\\' => match self.peek() {
                Some(98 | 66) => {
                    quantifiable = false;
                    Node::Boundary {
                        negated: self.next() == Some(66),
                        fold: self.flags.unicode && self.flags.ignore_case,
                    }
                }
                _ => self.atom_escape()?,
            },
            '(' => {
                let (node, quantify) = self.group(depth)?;
                quantifiable = quantify;
                node
            }
            '*' | '+' | '?' => return Err(syntax("quantifier has nothing to repeat")),
            '{' => {
                if self.flags.unicode {
                    return Err(syntax("lone quantifier bracket"));
                }
                let saved = self.position;
                self.position -= 1;
                let braced = self.braces()?.is_some();
                self.position = saved;
                if braced {
                    return Err(syntax("quantifier has nothing to repeat"));
                }
                self.char_node(unit)
            }
            '}' | ']' if self.flags.unicode => {
                return Err(syntax("lone quantifier bracket"));
            }
            _ => self.char_node(unit),
        };
        if !quantifiable {
            return Ok(atom);
        }
        let Some((min, max)) = self.quantifier()? else {
            return Ok(atom);
        };
        let greedy = !self.eat(ch('?'));
        Ok(Node::Repeat {
            node: Box::new(atom),
            min,
            max,
            greedy,
            groups: (groups_before + 1, self.groups),
        })
    }
    fn quantifier(&mut self) -> Result<Option<(u32, u32)>, JsException> {
        Ok(match self.peek() {
            Some(42) => {
                self.next();
                Some((0, UNBOUNDED))
            }
            Some(43) => {
                self.next();
                Some((1, UNBOUNDED))
            }
            Some(63) => {
                self.next();
                Some((0, 1))
            }
            Some(123) => {
                let braces = self.braces()?;
                if braces.is_none() && self.flags.unicode {
                    return Err(syntax("incomplete quantifier"));
                }
                braces
            }
            _ => None,
        })
    }
    /// Parse `{n}`, `{n,}` or `{n,m}` at the cursor. Anything else leaves the
    /// cursor alone so Annex B can read the brace as a literal.
    fn braces(&mut self) -> Result<Option<(u32, u32)>, JsException> {
        let saved = self.position;
        self.next();
        let Some(min) = self.decimal() else {
            self.position = saved;
            return Ok(None);
        };
        let mut max = Some(min);
        if self.eat(ch(',')) {
            max = self.decimal();
            if max.is_none() && self.peek() != Some(125) {
                self.position = saved;
                return Ok(None);
            }
        }
        if !self.eat(ch('}')) {
            self.position = saved;
            return Ok(None);
        }
        if max.is_some_and(|max| max < min) {
            return Err(syntax("numbers out of order in quantifier"));
        }
        let clamp = |value: u64| value.min(u64::from(UNBOUNDED - 1)) as u32;
        Ok(Some((clamp(min), max.map_or(UNBOUNDED, clamp))))
    }
    fn decimal(&mut self) -> Option<u64> {
        let mut value = 0u64;
        let mut any = false;
        while let Some(digit) = self.peek().filter(|value| is_digit(*value)) {
            any = true;
            value = value
                .saturating_mul(10)
                .saturating_add(u64::from(digit - 48));
            self.next();
        }
        any.then_some(value)
    }

    /// Parse the rest of a group after `(`. Returns the node and whether a
    /// quantifier may follow it.
    fn group(&mut self, depth: usize) -> Result<(Node, bool), JsException> {
        let mut capture = true;
        let mut look = None;
        let mut name = None;
        let saved = self.flags;
        if self.eat(ch('?')) {
            capture = false;
            match self.next().and_then(char::from_u32) {
                Some(':') => {}
                Some('=') => look = Some((false, false)),
                Some('!') => look = Some((false, true)),
                Some('<') => match self.peek().and_then(char::from_u32) {
                    Some('=') => {
                        self.next();
                        look = Some((true, false))
                    }
                    Some('!') => {
                        self.next();
                        look = Some((true, true))
                    }
                    _ => {
                        capture = true;
                        name = Some(self.group_name()?);
                    }
                },
                Some('i' | 'm' | 's' | '-') => {
                    self.position -= 1;
                    self.modifiers()?;
                }
                _ => return Err(syntax("invalid group")),
            }
        }
        let index = if capture {
            self.groups += 1;
            if self.groups > MAX_GROUPS {
                return Err(JsException::resource(
                    "regular expression capture limit exceeded",
                ));
            }
            Some(self.groups)
        } else {
            None
        };
        if let (Some(name), Some(index)) = (name, index) {
            for (other, path) in &self.name_paths {
                // Two groups may share a name only when they sit in different
                // alternatives of some enclosing disjunction.
                if *other == name
                    && !path.iter().any(|(id, alternative)| {
                        self.path
                            .iter()
                            .any(|(mine, here)| mine == id && here != alternative)
                    })
                {
                    return Err(syntax("duplicate capture group name"));
                }
            }
            self.name_paths.push((name.clone(), self.path.clone()));
            if let Some(slot) = self.names.get_mut(index) {
                *slot = Some(name);
            }
        }
        if look.is_some() {
            self.looks += 1;
            if self.looks > MAX_LOOK_DEPTH {
                return Err(JsException::resource(
                    "regular expression parse nesting exceeded",
                ));
            }
        }
        let node = self.disjunction(depth + 1)?;
        self.looks -= usize::from(look.is_some());
        self.flags = saved;
        if !self.eat(ch(')')) {
            return Err(syntax("unterminated group"));
        }
        Ok(match look {
            Some((behind, negative)) => (
                Node::Look {
                    node: Box::new(node),
                    behind,
                    negative,
                },
                // Annex B lets a lookahead take a quantifier without `u`/`v`.
                !behind && !self.flags.unicode,
            ),
            // A non-capturing group only scopes its alternatives and
            // modifiers, both already resolved.
            None if index.is_none() => (node, true),
            None => (
                Node::Group {
                    node: Box::new(node),
                    index,
                },
                true,
            ),
        })
    }
    /// `(?ims-ims:` with the cursor on the first modifier.
    fn modifiers(&mut self) -> Result<(), JsException> {
        let mut add = Vec::new();
        let mut remove = Vec::new();
        let mut removing = false;
        loop {
            match self.next().and_then(char::from_u32) {
                Some(':') => break,
                Some('-') if !removing => removing = true,
                Some(flag @ ('i' | 'm' | 's')) => {
                    if add.contains(&flag) || remove.contains(&flag) {
                        return Err(syntax("repeated regular expression modifier"));
                    }
                    if removing {
                        remove.push(flag)
                    } else {
                        add.push(flag)
                    }
                }
                _ => return Err(syntax("invalid regular expression modifiers")),
            }
        }
        if removing && add.is_empty() && remove.is_empty() {
            return Err(syntax("empty regular expression modifiers"));
        }
        for (flags, value) in [(add, true), (remove, false)] {
            for flag in flags {
                match flag {
                    'i' => self.flags.ignore_case = value,
                    'm' => self.flags.multiline = value,
                    _ => self.flags.dot_all = value,
                }
            }
        }
        Ok(())
    }
    /// `GroupName` after its `<`, through the closing `>`.
    fn group_name(&mut self) -> Result<Vec<u16>, JsException> {
        let mut name = Vec::new();
        let mut first = true;
        loop {
            let mut value = self
                .next()
                .ok_or_else(|| syntax("unterminated group name"))?;
            if value == ch('>') {
                break;
            }
            if value == ch('\\') {
                if !self.eat(ch('u')) {
                    return Err(syntax("invalid escape in group name"));
                }
                value = self
                    .unicode_escape(true)?
                    .ok_or_else(|| syntax("invalid Unicode escape in group name"))?;
            } else if (0xd800..=0xdbff).contains(&value)
                && let Some(trail) = self.peek().filter(|v| (0xdc00..=0xdfff).contains(v))
            {
                self.next();
                value = 0x10000 + ((value - 0xd800) << 10) + (trail - 0xdc00);
            }
            let valid = if first {
                sets::id_start(value)
            } else {
                sets::id_continue(value)
            };
            if !valid {
                return Err(syntax("invalid capture group name"));
            }
            first = false;
            let mut units = [0u16; 2];
            let character = char::from_u32(value).ok_or_else(|| syntax("invalid group name"))?;
            name.extend_from_slice(character.encode_utf16(&mut units));
        }
        if name.is_empty() {
            return Err(syntax("empty capture group name"));
        }
        Ok(name)
    }

    fn atom_escape(&mut self) -> Result<Node, JsException> {
        let unit = self.peek().ok_or_else(|| syntax("\\ at end of pattern"))?;
        if (49..=57).contains(&unit) {
            let saved = self.position;
            let number = self.decimal().unwrap_or(0);
            if number <= self.total_groups as u64 {
                return Ok(Node::Backref {
                    groups: vec![number as usize],
                    fold: self.flags.ignore_case,
                });
            }
            if self.flags.unicode {
                return Err(syntax("backreference to an undefined group"));
            }
            self.position = saved;
        }
        if unit == ch('k') && self.named {
            self.next();
            if !self.eat(ch('<')) {
                return Err(syntax("invalid named backreference"));
            }
            let name = self.group_name()?;
            self.references.push(name.clone());
            return Ok(Node::NamedBackref {
                name,
                fold: self.flags.ignore_case,
            });
        }
        if let Some(set) = self.class_escape()? {
            return Ok(match set {
                Property::Set(set) => self.set_node(set, false),
                Property::Strings(tables) => {
                    let value = self.string_property(tables);
                    self.class_set_node(value)
                }
            });
        }
        let value = self.character_escape(false)?;
        Ok(self.char_node(value))
    }
    /// `\d \D \s \S \w \W \p{…} \P{…}` with the cursor on the letter. Returns
    /// `None` without consuming anything for every other escape.
    fn class_escape(&mut self) -> Result<Option<Property>, JsException> {
        let Some(unit) = self.peek().and_then(char::from_u32) else {
            return Ok(None);
        };
        let set = match unit {
            'd' | 'D' => CodeSet::range(48, 57),
            's' | 'S' => white_space(),
            'w' | 'W' => {
                let mut word = CodeSet::from_ranges(vec![(48, 57), (65, 90), (95, 95), (97, 122)]);
                if self.flags.unicode && self.flags.ignore_case {
                    // WordCharacters(rer): characters whose canonical form is
                    // a basic word character.
                    word.add(0x17f, 0x17f);
                    word.add(0x212a, 0x212a);
                }
                self.maybe_fold(word)
            }
            'p' | 'P' if self.flags.unicode => {
                self.next();
                return self.property_escape(unit == 'P').map(Some);
            }
            _ => return Ok(None),
        };
        self.next();
        Ok(Some(Property::Set(if unit.is_ascii_uppercase() {
            set.complement(&self.universe())
        } else {
            set
        })))
    }
    fn property_escape(&mut self, negated: bool) -> Result<Property, JsException> {
        if !self.eat(ch('{')) {
            return Err(syntax("invalid property escape"));
        }
        let mut name = String::new();
        let mut value: Option<String> = None;
        loop {
            let unit = self
                .next()
                .and_then(char::from_u32)
                .ok_or_else(|| syntax("unterminated property escape"))?;
            match unit {
                '}' => break,
                '=' if value.is_none() => value = Some(String::new()),
                unit if unit.is_ascii_alphanumeric() || unit == '_' => {
                    value.as_mut().unwrap_or(&mut name).push(unit)
                }
                _ => return Err(syntax("invalid property escape")),
            }
        }
        if name.is_empty() || value.as_ref().is_some_and(String::is_empty) {
            return Err(syntax("invalid property escape"));
        }
        if !self.flags.sets && value.is_none() && sets::is_string_property(&name) {
            return Err(syntax("property of strings requires the v flag"));
        }
        match sets::property(&name, value.as_deref(), self.flags.sets) {
            Some(Property::Set(set)) => {
                let set = self.maybe_fold(set);
                Ok(Property::Set(if negated {
                    set.complement(&self.universe())
                } else {
                    set
                }))
            }
            Some(Property::Strings(_)) if negated => Err(syntax("negated property of strings")),
            Some(strings) => Ok(strings),
            None => Err(syntax("unknown Unicode property name or value")),
        }
    }
    /// `CharacterEscape` with the cursor after the backslash.
    fn character_escape(&mut self, class: bool) -> Result<u32, JsException> {
        let unit = self.next().ok_or_else(|| syntax("\\ at end of pattern"))?;
        let unicode = self.flags.unicode;
        Ok(match char::from_u32(unit).unwrap_or('\u{fffd}') {
            't' => 9,
            'n' => 10,
            'v' => 11,
            'f' => 12,
            'r' => 13,
            'c' => {
                let letter = self.peek().and_then(char::from_u32);
                match letter {
                    Some(letter) if letter.is_ascii_alphabetic() => {
                        self.next();
                        letter as u32 % 32
                    }
                    Some(letter)
                        if class && !unicode && (letter.is_ascii_digit() || letter == '_') =>
                    {
                        self.next();
                        letter as u32 % 32
                    }
                    _ if unicode => return Err(syntax("invalid control escape")),
                    _ => {
                        // Annex B: the backslash is a literal and `c` is read
                        // again as an ordinary character.
                        self.position -= 1;
                        92
                    }
                }
            }
            '0' if !self.peek().is_some_and(is_digit) => 0,
            '0'..='7' if !unicode => {
                // LegacyOctalEscapeSequence
                let mut value = unit - 48;
                let limit = if value <= 3 { 2 } else { 1 };
                for _ in 0..limit {
                    match self.peek() {
                        Some(digit @ 48..=55) => {
                            value = value * 8 + (digit - 48);
                            self.next();
                        }
                        _ => break,
                    }
                }
                value
            }
            '0'..='9' if unicode => return Err(syntax("invalid decimal escape")),
            'x' => {
                let digits = (
                    self.peek().and_then(hex_value),
                    self.peek_at(1).and_then(hex_value),
                );
                match digits {
                    (Some(high), Some(low)) => {
                        self.position += 2;
                        high * 16 + low
                    }
                    _ if unicode => return Err(syntax("invalid hexadecimal escape")),
                    _ => unit,
                }
            }
            'u' => match self.unicode_escape(unicode)? {
                Some(value) => value,
                None if unicode => return Err(syntax("invalid Unicode escape")),
                None => unit,
            },
            '-' if unicode && class => unit,
            _ if unicode => {
                if is_syntax_character(unit) || unit == ch('/') {
                    unit
                } else {
                    return Err(syntax("invalid identity escape"));
                }
            }
            'k' if self.named => return Err(syntax("invalid named backreference")),
            _ => unit,
        })
    }
    /// `RegExpUnicodeEscapeSequence` after `\u`. Returns `None` and leaves the
    /// cursor in place when no escape follows.
    fn unicode_escape(&mut self, unicode: bool) -> Result<Option<u32>, JsException> {
        let four = |parser: &Self, offset: usize| -> Option<u32> {
            let mut value = 0;
            for index in 0..4 {
                value = value * 16 + parser.peek_at(offset + index).and_then(hex_value)?;
            }
            Some(value)
        };
        if unicode && self.peek() == Some(ch('{')) {
            let saved = self.position;
            self.next();
            let mut value = 0u32;
            let mut any = false;
            while let Some(digit) = self.peek().and_then(hex_value) {
                value = value.saturating_mul(16).saturating_add(digit);
                if value > MAX_CODE_POINT {
                    return Err(syntax("Unicode escape is out of range"));
                }
                any = true;
                self.next();
            }
            if !any || !self.eat(ch('}')) {
                self.position = saved;
                return Err(syntax("invalid Unicode escape"));
            }
            return Ok(Some(value));
        }
        let Some(value) = four(self, 0) else {
            return Ok(None);
        };
        self.position += 4;
        if unicode
            && (0xd800..=0xdbff).contains(&value)
            && self.peek() == Some(ch('\\'))
            && self.peek_at(1) == Some(ch('u'))
            && let Some(trail) = four(self, 2).filter(|trail| (0xdc00..=0xdfff).contains(trail))
        {
            self.position += 6;
            return Ok(Some(0x10000 + ((value - 0xd800) << 10) + (trail - 0xdc00)));
        }
        Ok(Some(value))
    }

    fn class(&mut self, depth: usize) -> Result<Node, JsException> {
        let negative = self.eat(ch('^'));
        if self.flags.sets {
            let mut value = self.class_set(depth + 1)?;
            if negative {
                if value.may_contain_strings() {
                    return Err(syntax("negated class may contain strings"));
                }
                value.set = value.set.complement(&self.universe());
            }
            return Ok(self.class_set_node(value));
        }
        let mut set = CodeSet::new();
        while let Some(first) = self.class_atom()? {
            // A dash is a range operator only between two atoms.
            if self.peek() == Some(ch('-')) && self.peek_at(1).is_some_and(|v| v != ch(']')) {
                self.next();
                let second = self
                    .class_atom()?
                    .ok_or_else(|| syntax("unterminated character class"))?;
                match (first, second) {
                    (ClassAtom::Char(first), ClassAtom::Char(last)) => {
                        if first > last {
                            return Err(syntax("range out of order in character class"));
                        }
                        set.add(first, last);
                    }
                    _ if self.flags.unicode => {
                        return Err(syntax("invalid character class range"));
                    }
                    (first, second) => {
                        // Annex B: a class escape as an endpoint makes the
                        // dash literal.
                        for atom in [first, second] {
                            match atom {
                                ClassAtom::Char(value) => set.add(value, value),
                                ClassAtom::Set(other) => set = set.union(&other),
                            }
                        }
                        set.add(45, 45);
                    }
                }
                continue;
            }
            match first {
                ClassAtom::Char(value) => set.add(value, value),
                ClassAtom::Set(other) => set = set.union(&other),
            }
        }
        Ok(self.set_node(set, negative))
    }
    /// One `ClassAtom`, or `None` once the closing bracket is consumed.
    fn class_atom(&mut self) -> Result<Option<ClassAtom>, JsException> {
        let unit = self
            .next()
            .ok_or_else(|| syntax("unterminated character class"))?;
        if unit == ch(']') {
            return Ok(None);
        }
        if unit != ch('\\') {
            return Ok(Some(ClassAtom::Char(unit)));
        }
        let unicode = self.flags.unicode;
        if let Some(property) = self.class_escape()? {
            return match property {
                Property::Set(set) => Ok(Some(ClassAtom::Set(set))),
                Property::Strings(_) => Err(syntax("property of strings requires the v flag")),
            };
        }
        Ok(Some(ClassAtom::Char(
            match self.peek().and_then(char::from_u32) {
                Some('b') => {
                    self.next();
                    8
                }
                Some('B') if unicode => return Err(syntax("invalid class escape")),
                _ => self.character_escape(true)?,
            },
        )))
    }

    /// `ClassSetExpression` through the closing bracket.
    fn class_set(&mut self, depth: usize) -> Result<ClassValue, JsException> {
        if depth > self.max_depth {
            self.too_deep = true;
            return Err(JsException::resource(
                "regular expression parse nesting exceeded",
            ));
        }
        if self.eat(ch(']')) {
            return Ok(ClassValue::default());
        }
        let (mut value, mut operand) = self.class_set_item(depth, true)?;
        let operator = self.class_set_operator();
        match operator {
            Some(operator) => {
                if !operand {
                    return Err(syntax("invalid class set operand"));
                }
                while !self.eat(ch(']')) {
                    if self.class_set_operator() != Some(operator) {
                        return Err(syntax("mixed class set operators"));
                    }
                    self.position += 2;
                    if operator == ch('&') && self.peek() == Some(ch('&')) {
                        return Err(syntax("invalid class set intersection"));
                    }
                    let (other, _) = self.class_set_item(depth, false)?;
                    value = if operator == ch('&') {
                        value.intersect(&other)
                    } else {
                        value.subtract(&other)
                    };
                }
            }
            None => {
                while !self.eat(ch(']')) {
                    if self.class_set_operator().is_some() {
                        return Err(syntax("mixed class set operators"));
                    }
                    let (other, single) = self.class_set_item(depth, true)?;
                    operand = single;
                    value = value.union(&other);
                }
                let _ = operand;
            }
        }
        Ok(value)
    }
    fn class_set_operator(&self) -> Option<u32> {
        match (self.peek(), self.peek_at(1)) {
            (Some(38), Some(38)) => Some(38),
            (Some(45), Some(45)) => Some(45),
            _ => None,
        }
    }
    /// A `ClassSetOperand` or, where allowed, a `ClassSetRange`. The flag is
    /// false when a range was read.
    fn class_set_item(
        &mut self,
        depth: usize,
        allow_range: bool,
    ) -> Result<(ClassValue, bool), JsException> {
        let unit = self
            .peek()
            .ok_or_else(|| syntax("unterminated character class"))?;
        if unit == ch('[') {
            self.next();
            let negative = self.eat(ch('^'));
            let mut value = self.class_set(depth + 1)?;
            if negative {
                if value.may_contain_strings() {
                    return Err(syntax("negated class may contain strings"));
                }
                value.set = value.set.complement(&self.universe());
            }
            return Ok((value, true));
        }
        if unit == ch('\\') {
            if self.peek_at(1) == Some(ch('q')) && self.peek_at(2) == Some(ch('{')) {
                self.position += 3;
                return self.class_strings().map(|value| (value, true));
            }
            self.next();
            if let Some(property) = self.class_escape()? {
                return Ok((
                    match property {
                        Property::Set(set) => ClassValue {
                            set,
                            strings: Vec::new(),
                        },
                        Property::Strings(tables) => self.string_property(tables),
                    },
                    true,
                ));
            }
            self.position -= 1;
        }
        let first = self.class_set_character()?;
        if self.peek() == Some(ch('-')) && self.peek_at(1) != Some(ch('-')) {
            if !allow_range {
                return Err(syntax("invalid class set operand"));
            }
            self.next();
            let last = self.class_set_character()?;
            if first > last {
                return Err(syntax("range out of order in character class"));
            }
            return Ok((
                ClassValue {
                    set: self.maybe_fold(CodeSet::range(first, last)),
                    strings: Vec::new(),
                },
                false,
            ));
        }
        Ok((
            ClassValue {
                set: CodeSet::single(self.maybe_fold_point(first)),
                strings: Vec::new(),
            },
            true,
        ))
    }
    fn class_set_character(&mut self) -> Result<u32, JsException> {
        let unit = self
            .next()
            .ok_or_else(|| syntax("unterminated character class"))?;
        let Some(character) = char::from_u32(unit) else {
            return Ok(unit);
        };
        if character == '\\' {
            return match self.peek().and_then(char::from_u32) {
                Some('b') => {
                    self.next();
                    Ok(8)
                }
                Some(next) if "&-!#%,:;<=>@`~".contains(next) => {
                    self.next();
                    Ok(next as u32)
                }
                _ => self.character_escape(false),
            };
        }
        if "()[]{}/-|".contains(character) {
            return Err(syntax("invalid character in class set"));
        }
        if "&!#$%*+,.:;<=>?@^`~".contains(character) && self.peek() == Some(unit) {
            return Err(syntax("reserved double punctuator in class set"));
        }
        Ok(unit)
    }
    /// `\q{…}` after its opening brace.
    fn class_strings(&mut self) -> Result<ClassValue, JsException> {
        let mut value = ClassValue::default();
        let mut current = Vec::new();
        loop {
            match self.peek() {
                None => return Err(syntax("unterminated class string disjunction")),
                Some(unit) if unit == ch('}') || unit == ch('|') => {
                    self.next();
                    let string = std::mem::take(&mut current);
                    if string.len() == 1 {
                        value.set.add(string[0], string[0]);
                    } else if !value.strings.contains(&string) {
                        value.strings.push(string);
                    }
                    if unit == ch('}') {
                        return Ok(value);
                    }
                }
                Some(_) => {
                    let character = self.class_set_character()?;
                    current.push(self.maybe_fold_point(character));
                }
            }
        }
    }
    fn string_property(&self, tables: &'static [&'static [u32]]) -> ClassValue {
        let mut value = ClassValue::default();
        let mut singles = Vec::new();
        for table in tables {
            let mut index = 0;
            while index < table.len() {
                let length = table[index] as usize;
                let sequence = &table[index + 1..index + 1 + length];
                if length == 1 {
                    let point = self.maybe_fold_point(sequence[0]);
                    singles.push((point, point));
                } else {
                    value.strings.push(
                        sequence
                            .iter()
                            .map(|point| self.maybe_fold_point(*point))
                            .collect(),
                    );
                }
                index += length + 1;
            }
        }
        value.set = CodeSet::from_ranges(singles);
        value.strings.sort_unstable();
        value.strings.dedup();
        value
    }
    fn class_set_node(&mut self, value: ClassValue) -> Node {
        let mut strings: Vec<Vec<u32>> = value
            .strings
            .iter()
            .filter(|string| !string.is_empty())
            .cloned()
            .collect();
        let empty = value.strings.iter().any(Vec::is_empty);
        if strings.is_empty() && !empty {
            return self.set_node(value.set, false);
        }
        let mut alternatives = Vec::new();
        if !strings.is_empty() {
            // Longest first; equal lengths are ordered for binary search.
            strings.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
            strings.dedup();
            self.strings.push(strings);
            alternatives.push(Node::Strings {
                strings: self.strings.len() - 1,
                fold: self.flags.ignore_case,
            });
        }
        if !value.set.is_empty() {
            alternatives.push(self.set_node(value.set, false));
        }
        if empty {
            alternatives.push(Node::Empty);
        }
        if alternatives.len() == 1 {
            alternatives.remove(0)
        } else {
            Node::Alternate(alternatives)
        }
    }
}

impl ClassValue {
    fn may_contain_strings(&self) -> bool {
        !self.strings.is_empty()
    }
    fn union(mut self, other: &Self) -> Self {
        self.set = self.set.union(&other.set);
        for string in &other.strings {
            if !self.strings.contains(string) {
                self.strings.push(string.clone());
            }
        }
        self
    }
    fn intersect(mut self, other: &Self) -> Self {
        self.set = self.set.intersect(&other.set);
        self.strings.retain(|string| other.strings.contains(string));
        self
    }
    fn subtract(mut self, other: &Self) -> Self {
        self.set = self.set.subtract(&other.set);
        self.strings
            .retain(|string| !other.strings.contains(string));
        self
    }
}
