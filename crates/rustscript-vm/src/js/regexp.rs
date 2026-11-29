//! Bounded UTF-16 regular expressions.
//!
//! Patterns are parsed by `regexp_parse` into a tree, compiled here into a
//! small backtracking program and run under explicit fuel, state and nesting
//! bounds. Unsupported syntax is rejected, never translated into a different
//! regular-expression dialect.
use super::regexp_parse::{self as parse, Flags, Node};
use super::regexp_sets::{self as sets, CodeSet, Folding};
use super::{JsError, JsException};
use std::sync::Arc;

/// Code units of pattern source one RegExp may have. Generated Unicode
/// identifier patterns reach 9,114 units (Test262 `nativeFunctionMatcher.js`);
/// the parse bounds on groups, terms, nesting and program size still apply.
pub(crate) const MAX_SOURCE_UNITS: usize = 16_384;

/// Structural bounds of one pattern and of one search, part of `JsLimits`.
/// They apply to a RegExp built while the script runs and to every search.
/// A literal in source text is also checked against the defaults when it is
/// compiled and verified, whatever the runtime allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsRegExpLimits {
    /// Capture groups in one pattern.
    pub groups: usize,
    /// Terms in one pattern.
    pub terms: usize,
    /// Nesting of groups, lookarounds and class sets.
    pub nesting: usize,
    /// Live backtracking states one search may hold.
    pub states: usize,
}
impl JsRegExpLimits {
    /// The bounds of a conformance run, and the ceilings `JsRuntime::new`
    /// clamps to. The pinned Test262 ES2025 corpus needs 200 groups nested
    /// 200 deep (`S15.10.2.8_A3_T15`), 205 terms and 7,878 live states
    /// (`RGI_Emoji` over every emoji sequence at once).
    pub const fn conformance() -> Self {
        Self {
            groups: 256,
            terms: 256,
            nesting: 256,
            states: 8192,
        }
    }
    pub(super) fn clamped(self) -> Self {
        let ceiling = Self::conformance();
        Self {
            groups: self.groups.min(ceiling.groups),
            terms: self.terms.min(ceiling.terms),
            nesting: self.nesting.min(ceiling.nesting),
            states: self.states.clamp(1, ceiling.states),
        }
    }
}
impl Default for JsRegExpLimits {
    fn default() -> Self {
        Self {
            groups: 32,
            terms: 128,
            nesting: 32,
            states: 4096,
        }
    }
}
/// Undo records one search may hold for captures and loop counters.
const MAX_TRAIL: usize = 65_536;
const UNSET: u32 = u32::MAX;

#[derive(Clone, Debug)]
pub(super) struct Regex {
    pub source: Vec<u16>,
    pub global: bool,
    pub sticky: bool,
    pub ignore_case: bool,
    pub multiline: bool,
    dot_all: bool,
    has_indices: bool,
    unicode: bool,
    unicode_sets: bool,
    /// Live backtracking states one search of this pattern may hold.
    states: usize,
    /// Terms and deepest nesting of the pattern, as the bounds count them.
    terms: usize,
    nesting: usize,
    program: Arc<Program>,
}
#[derive(Debug)]
struct Program {
    code: Vec<Inst>,
    sets: Vec<CodeSet>,
    strings: Vec<StringSet>,
    groups: usize,
    names: Vec<Option<Vec<u16>>>,
    registers: usize,
    /// `u` or `v`: the input is read as code points.
    unicode: bool,
    prefix: Vec<u16>,
    prefix_failure: Vec<usize>,
    prefix_fold: bool,
}
/// Strings of one `v`-mode class grouped by length, longest first, each group
/// sorted for binary search.
#[derive(Debug)]
struct StringSet {
    groups: Vec<(usize, Vec<Vec<u32>>)>,
}
#[derive(Clone, Copy, Debug)]
enum Single {
    Char { value: u32, fold: bool },
    Any { dot_all: bool },
    Set { set: u32, invert: bool },
}
#[derive(Clone, Debug)]
enum Inst {
    Single {
        atom: Single,
        back: bool,
    },
    Strings {
        strings: u32,
        fold: bool,
        back: bool,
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
    Save(u32),
    /// Reset capture groups `first..=last` at the start of a loop iteration.
    Clear {
        first: u32,
        last: u32,
    },
    Backref {
        groups: Box<[u32]>,
        fold: bool,
        back: bool,
    },
    Split {
        first: u32,
        second: u32,
    },
    Jump(u32),
    /// A lookaround: its body follows and ends with `Accept`.
    Look {
        negative: bool,
        next: u32,
    },
    Accept,
    LoopStart {
        register: u32,
    },
    LoopHead {
        register: u32,
        min: u32,
        max: u32,
        greedy: bool,
        exit: u32,
    },
    LoopMark {
        register: u32,
    },
    LoopEnd {
        register: u32,
        min: u32,
        head: u32,
    },
    /// A quantified single-character atom, matched without one state per
    /// repetition.
    Run {
        atom: Single,
        min: u32,
        max: u32,
        greedy: bool,
        back: bool,
    },
}
#[derive(Clone, Debug)]
pub(super) struct Match {
    pub start: usize,
    pub end: usize,
    pub captures: Vec<Option<(usize, usize)>>,
}
#[derive(Clone, Copy, Debug)]
enum Choice {
    Branch {
        pc: u32,
        position: u32,
        trail: u32,
    },
    /// Give one character back from a greedy run and continue at `next`.
    RunGreedy {
        next: u32,
        position: u32,
        floor: u32,
        back: bool,
        trail: u32,
    },
    /// Take one more character in a lazy run at `pc`.
    RunLazy {
        pc: u32,
        position: u32,
        count: u32,
        trail: u32,
    },
    /// Try the next shorter group of a string set.
    Strings {
        pc: u32,
        position: u32,
        group: u32,
        trail: u32,
    },
}
struct Machine<'a> {
    program: &'a Program,
    text: &'a [u16],
    /// Capture boundaries (two per group) followed by loop registers.
    slots: Vec<u32>,
    trail: Vec<(u32, u32)>,
    stack: Vec<Choice>,
    /// Entries `stack` may hold, and the most it has held.
    states: usize,
    peak: usize,
    /// Lookaround nesting of the running sub-match.
    depth: usize,
}
impl Regex {
    /// A pattern under the default bounds, as a literal in source text is.
    pub fn new(source: Vec<u16>, flags: &[u16]) -> Result<Self, JsException> {
        Self::with_limits(source, flags, JsRegExpLimits::default())
    }
    pub fn with_limits(
        source: Vec<u16>,
        flags: &[u16],
        limits: JsRegExpLimits,
    ) -> Result<Self, JsException> {
        if source.len() > MAX_SOURCE_UNITS {
            return Err(JsException::resource(
                "regular expression source limit exceeded",
            ));
        }
        let mut seen = [false; 8];
        for flag in flags {
            let index = match *flag {
                100 => 0,
                103 => 1,
                105 => 2,
                109 => 3,
                115 => 4,
                117 => 5,
                118 => 6,
                121 => 7,
                _ => return Err(syntax("invalid regular expression flag")),
            };
            if seen[index] {
                return Err(syntax("duplicate regular expression flag"));
            }
            seen[index] = true;
        }
        let [
            has_indices,
            global,
            ignore_case,
            multiline,
            dot_all,
            unicode,
            unicode_sets,
            sticky,
        ] = seen;
        if unicode && unicode_sets {
            return Err(syntax(
                "u and v regular expression flags are mutually exclusive",
            ));
        }
        let flags = Flags {
            ignore_case,
            multiline,
            dot_all,
            unicode: unicode || unicode_sets,
            sets: unicode_sets,
        };
        let parsed = parse::parse(&source, flags, limits)?;
        let (terms, nesting) = (parsed.terms, parsed.nesting);
        let program = Compiler::compile(parsed, flags)?;
        Ok(Self {
            source,
            global,
            sticky,
            ignore_case,
            multiline,
            dot_all,
            has_indices,
            unicode,
            unicode_sets,
            states: limits.states,
            terms,
            nesting,
            program: Arc::new(program),
        })
    }
    /// Capture groups, terms and deepest nesting: what `JsRegExpLimits`
    /// bounds in a pattern.
    pub fn structure(&self) -> [usize; 3] {
        [self.program.groups, self.terms, self.nesting]
    }
    pub fn dot_all(&self) -> bool {
        self.dot_all
    }
    pub fn has_indices(&self) -> bool {
        self.has_indices
    }
    pub fn unicode(&self) -> bool {
        self.unicode
    }
    pub fn unicode_sets(&self) -> bool {
        self.unicode_sets
    }
    /// True with `u` or `v`: matching and index advances work on code points.
    pub fn full_unicode(&self) -> bool {
        self.program.unicode
    }
    /// The name of each capture group, indexed by group number.
    pub fn group_names(&self) -> &[Option<Vec<u16>>] {
        &self.program.names
    }
    /// Retained bytes of the compiled matcher, for heap accounting.
    pub fn bytes(&self) -> usize {
        let program = &self.program;
        self.source.len() * 2
            + program.code.len() * std::mem::size_of::<Inst>()
            + program.sets.iter().map(CodeSet::bytes).sum::<usize>()
            + program
                .strings
                .iter()
                .flat_map(|set| &set.groups)
                .map(|(length, strings)| strings.len() * (length * 4 + 24))
                .sum::<usize>()
            + program.names.len() * 24
    }
    /// Heap bytes charged for a RegExp object: the long-standing source-based
    /// floor, or the compiled matcher when its character sets are larger.
    pub fn heap_bytes(&self) -> usize {
        (self.source.len() * 16 + 4096).max(self.bytes())
    }
    pub fn flags(&self) -> String {
        let mut flags = String::new();
        for (set, flag) in [
            (self.has_indices, 'd'),
            (self.global, 'g'),
            (self.ignore_case, 'i'),
            (self.multiline, 'm'),
            (self.dot_all, 's'),
            (self.unicode, 'u'),
            (self.unicode_sets, 'v'),
            (self.sticky, 'y'),
        ] {
            if set {
                flags.push(flag)
            }
        }
        flags
    }
    #[cfg(test)]
    pub fn execute(
        &self,
        text: &[u16],
        start: usize,
        max_units: u64,
    ) -> Result<(Option<Match>, u64), JsError> {
        self.execute_observed(text, start, max_units)
            .map(|(result, units, _)| (result, units))
    }
    /// One search from `start`, charged against `max_units`. Returns the
    /// match, the units used and the most backtracking states held at once.
    pub fn execute_observed(
        &self,
        text: &[u16],
        start: usize,
        max_units: u64,
    ) -> Result<(Option<Match>, u64, usize), JsError> {
        let mut budget = Budget {
            units: 0,
            limit: max_units.min(10_000_000),
            states: 0,
        };
        let result = self.search(text, start, &mut budget);
        match result {
            Ok(result) => Ok((result, budget.units, budget.states)),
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
        if text.len() >= UNSET as usize {
            return Err(limit("regular expression input limit exceeded"));
        }
        let program = &*self.program;
        let mut machine = Machine {
            program,
            text,
            slots: vec![UNSET; (program.groups + 1) * 2 + program.registers],
            trail: Vec::new(),
            stack: Vec::new(),
            states: self.states,
            peak: 0,
            depth: 0,
        };
        let inside_pair = |position: usize| {
            program.unicode
                && position > 0
                && position < text.len()
                && (0xdc00..=0xdfff).contains(&text[position])
                && (0xd800..=0xdbff).contains(&text[position - 1])
        };
        let mut position = start;
        // With u or v the character holding lastIndex is matched as a whole,
        // while the reported index stays lastIndex.
        if inside_pair(position) {
            budget.tick()?;
            if let Some(matched) = machine.attempt(position - 1, position, budget)? {
                return Ok(Some(matched));
            }
            if self.sticky {
                return Ok(None);
            }
            position += 1;
        }
        // A literal prefix common to every alternative is a necessary match
        // condition. KMP finds candidate offsets in linear time without
        // running the matcher at each rejected code unit. The full matcher
        // still checks every candidate, preserving anchors, captures,
        // alternation priority and greedy/lazy choices.
        if !self.sticky && !program.prefix.is_empty() {
            let mut matched = 0;
            for (index, unit) in text.iter().copied().enumerate().skip(position) {
                budget.tick()?;
                let unit = if program.prefix_fold {
                    sets::legacy_upper(u32::from(unit)) as u16
                } else {
                    unit
                };
                while matched != 0 && program.prefix[matched] != unit {
                    budget.tick()?;
                    matched = program.prefix_failure[matched - 1];
                }
                if program.prefix[matched] == unit {
                    matched += 1;
                }
                if matched == program.prefix.len() {
                    let candidate = index + 1 - matched;
                    if !inside_pair(candidate)
                        && let Some(result) = machine.attempt(candidate, candidate, budget)?
                    {
                        return Ok(Some(result));
                    }
                    matched = program.prefix_failure[matched - 1];
                }
            }
            return Ok(None);
        }
        while position <= text.len() {
            budget.tick()?;
            if let Some(result) = machine.attempt(position, position, budget)? {
                return Ok(Some(result));
            }
            if self.sticky {
                break;
            }
            position = machine
                .forward(position)
                .map_or(position + 1, |(_, next)| next);
        }
        Ok(None)
    }
}
impl<'a> Machine<'a> {
    /// Run the program at `position`, reporting the match as starting at
    /// `reported`.
    fn attempt(
        &mut self,
        position: usize,
        reported: usize,
        budget: &mut Budget,
    ) -> Result<Option<Match>, JsError> {
        self.slots.fill(UNSET);
        self.trail.clear();
        self.stack.clear();
        self.depth = 0;
        let ran = self.run(0, position, budget);
        budget.states = budget.states.max(self.peak);
        let Some(end) = ran? else {
            return Ok(None);
        };
        let groups = self.program.groups;
        let mut captures = Vec::with_capacity(groups + 1);
        captures.push(Some((reported, end.max(reported))));
        for group in 1..=groups {
            let (first, last) = (self.slots[group * 2], self.slots[group * 2 + 1]);
            captures
                .push((first != UNSET && last != UNSET).then_some((first as usize, last as usize)));
        }
        Ok(Some(Match {
            start: reported,
            end: end.max(reported),
            captures,
        }))
    }
    fn forward(&self, position: usize) -> Option<(u32, usize)> {
        let unit = u32::from(*self.text.get(position)?);
        if self.program.unicode
            && (0xd800..=0xdbff).contains(&unit)
            && let Some(next) = self.text.get(position + 1)
            && (0xdc00..=0xdfff).contains(next)
        {
            return Some((
                0x10000 + ((unit - 0xd800) << 10) + (u32::from(*next) - 0xdc00),
                position + 2,
            ));
        }
        Some((unit, position + 1))
    }
    fn backward(&self, position: usize) -> Option<(u32, usize)> {
        let unit = u32::from(*self.text.get(position.checked_sub(1)?)?);
        if self.program.unicode
            && (0xdc00..=0xdfff).contains(&unit)
            && position >= 2
            && (0xd800..=0xdbff).contains(&self.text[position - 2])
        {
            let high = u32::from(self.text[position - 2]);
            return Some((
                0x10000 + ((high - 0xd800) << 10) + (unit - 0xdc00),
                position - 2,
            ));
        }
        Some((unit, position - 1))
    }
    fn read(&self, position: usize, back: bool) -> Option<(u32, usize)> {
        if back {
            self.backward(position)
        } else {
            self.forward(position)
        }
    }
    fn folding(&self) -> Folding {
        if self.program.unicode {
            Folding::Unicode
        } else {
            Folding::Legacy
        }
    }
    fn single(&self, atom: &Single, value: u32) -> bool {
        match *atom {
            Single::Char {
                value: expected,
                fold,
            } => value == expected || fold && sets::canonical(value, self.folding()) == expected,
            Single::Any { dot_all } => dot_all || !line_terminator(value),
            Single::Set { set, invert } => {
                self.program.sets[set as usize].contains(value) != invert
            }
        }
    }
    fn write(&mut self, slot: usize, value: u32) -> Result<(), JsError> {
        // Nothing can undo a write made with no choice point and no
        // enclosing lookaround, so it needs no undo record.
        if !self.stack.is_empty() || self.depth != 0 {
            if self.trail.len() >= MAX_TRAIL {
                return Err(limit("regular expression state limit exceeded"));
            }
            self.trail.push((slot as u32, self.slots[slot]));
        }
        self.slots[slot] = value;
        Ok(())
    }
    fn undo(&mut self, mark: usize) {
        while self.trail.len() > mark {
            let (slot, value) = self.trail.pop().expect("trail length checked");
            self.slots[slot as usize] = value;
        }
    }
    fn push(&mut self, choice: Choice) -> Result<(), JsError> {
        if self.stack.len() >= self.states {
            return Err(limit("regular expression state limit exceeded"));
        }
        self.stack.push(choice);
        self.peak = self.peak.max(self.stack.len());
        Ok(())
    }
    /// Match one string of a class string set at `position`, trying length
    /// groups from `group` on, and remember the next group as a choice.
    fn strings(
        &mut self,
        pc: usize,
        position: usize,
        group: usize,
        budget: &mut Budget,
    ) -> Result<Option<usize>, JsError> {
        let program = self.program;
        let Inst::Strings {
            strings,
            fold,
            back,
        } = program.code[pc]
        else {
            return Err(JsError::Internal(
                "regular expression string choice lost its instruction".into(),
            ));
        };
        let set = &program.strings[strings as usize];
        let longest = set.groups.get(group).map_or(0, |(length, _)| *length);
        let mut read = Vec::with_capacity(longest);
        let mut ends = Vec::with_capacity(longest);
        let mut cursor = position;
        while read.len() < longest {
            budget.tick()?;
            let Some((value, next)) = self.read(cursor, back) else {
                break;
            };
            read.push(if fold {
                sets::canonical(value, Folding::Unicode)
            } else {
                value
            });
            ends.push(next);
            cursor = next;
        }
        let mut candidate = Vec::with_capacity(longest);
        for (index, (length, members)) in set.groups.iter().enumerate().skip(group) {
            budget.tick()?;
            if *length > read.len() {
                continue;
            }
            candidate.clear();
            if back {
                candidate.extend(read[..*length].iter().rev());
            } else {
                candidate.extend_from_slice(&read[..*length]);
            }
            if members.binary_search(&candidate).is_ok() {
                if index + 1 < set.groups.len() {
                    self.push(Choice::Strings {
                        pc: pc as u32,
                        position: position as u32,
                        group: index as u32 + 1,
                        trail: self.trail.len() as u32,
                    })?;
                }
                return Ok(Some(ends[*length - 1]));
            }
        }
        Ok(None)
    }
    /// Run from `pc` until the enclosing `Accept`, backtracking only into
    /// choices made by this call. Returns the end position of the match.
    fn run(
        &mut self,
        mut pc: usize,
        mut position: usize,
        budget: &mut Budget,
    ) -> Result<Option<usize>, JsError> {
        let program = self.program;
        let base = self.stack.len();
        loop {
            budget.tick()?;
            let advanced = match &program.code[pc] {
                Inst::Single { atom, back } => match self.read(position, *back) {
                    Some((value, next)) if self.single(atom, value) => {
                        position = next;
                        pc += 1;
                        true
                    }
                    _ => false,
                },
                Inst::Strings { .. } => match self.strings(pc, position, 0, budget)? {
                    Some(next) => {
                        position = next;
                        pc += 1;
                        true
                    }
                    None => false,
                },
                Inst::Start { multiline } => {
                    pc += 1;
                    position == 0
                        || *multiline && line_terminator(u32::from(self.text[position - 1]))
                }
                Inst::End { multiline } => {
                    pc += 1;
                    position == self.text.len()
                        || *multiline && line_terminator(u32::from(self.text[position]))
                }
                Inst::Boundary { negated, fold } => {
                    let before = position > 0 && word(self.text[position - 1], *fold);
                    let after = position < self.text.len() && word(self.text[position], *fold);
                    pc += 1;
                    (before != after) != *negated
                }
                Inst::Save(slot) => {
                    self.write(*slot as usize, position as u32)?;
                    pc += 1;
                    true
                }
                Inst::Clear { first, last } => {
                    for slot in *first * 2..=*last * 2 + 1 {
                        if self.slots[slot as usize] != UNSET {
                            self.write(slot as usize, UNSET)?;
                        }
                    }
                    pc += 1;
                    true
                }
                Inst::Backref { groups, fold, back } => {
                    let capture = groups.iter().find_map(|group| {
                        let first = self.slots[*group as usize * 2];
                        let last = self.slots[*group as usize * 2 + 1];
                        (first != UNSET && last != UNSET).then_some((first as usize, last as usize))
                    });
                    pc += 1;
                    match capture {
                        None => true,
                        Some((first, last)) => {
                            let folding = self.folding();
                            let same = |a: u32, b: u32| {
                                a == b
                                    || *fold
                                        && sets::canonical(a, folding)
                                            == sets::canonical(b, folding)
                            };
                            let mut matched = true;
                            let (mut source, mut cursor) = if *back {
                                (last, position)
                            } else {
                                (first, position)
                            };
                            while if *back { source > first } else { source < last } {
                                budget.tick()?;
                                let expected = self.read(source, *back);
                                let actual = self.read(cursor, *back);
                                match (expected, actual) {
                                    (Some((a, next_source)), Some((b, next))) if same(a, b) => {
                                        source = next_source;
                                        cursor = next;
                                    }
                                    _ => {
                                        matched = false;
                                        break;
                                    }
                                }
                            }
                            if matched {
                                position = cursor;
                            }
                            matched
                        }
                    }
                }
                Inst::Split { first, second } => {
                    self.push(Choice::Branch {
                        pc: *second,
                        position: position as u32,
                        trail: self.trail.len() as u32,
                    })?;
                    pc = *first as usize;
                    true
                }
                Inst::Jump(target) => {
                    pc = *target as usize;
                    true
                }
                Inst::Look { negative, next } => {
                    let mark = self.trail.len();
                    self.depth += 1;
                    let matched = self.run(pc + 1, position, budget)?.is_some();
                    self.depth -= 1;
                    // A negative lookaround never keeps captures; a failed
                    // positive one must not leave partial writes behind.
                    if *negative || !matched {
                        self.undo(mark);
                    }
                    pc = *next as usize;
                    matched != *negative
                }
                Inst::Accept => {
                    self.stack.truncate(base);
                    return Ok(Some(position));
                }
                Inst::LoopStart { register } => {
                    self.write(*register as usize, 0)?;
                    pc += 1;
                    true
                }
                Inst::LoopHead {
                    register,
                    min,
                    max,
                    greedy,
                    exit,
                } => {
                    let count = self.slots[*register as usize];
                    if count < *min {
                        pc += 1;
                    } else if count >= *max {
                        pc = *exit as usize;
                    } else {
                        let (taken, other) = if *greedy {
                            (pc + 1, *exit as usize)
                        } else {
                            (*exit as usize, pc + 1)
                        };
                        self.push(Choice::Branch {
                            pc: other as u32,
                            position: position as u32,
                            trail: self.trail.len() as u32,
                        })?;
                        pc = taken;
                    }
                    true
                }
                Inst::LoopMark { register } => {
                    self.write(*register as usize + 1, position as u32)?;
                    pc += 1;
                    true
                }
                Inst::LoopEnd {
                    register,
                    min,
                    head,
                } => {
                    let count = self.slots[*register as usize];
                    // An optional iteration that consumed nothing ends the
                    // loop instead of repeating forever.
                    if count >= *min && self.slots[*register as usize + 1] == position as u32 {
                        false
                    } else {
                        self.write(*register as usize, count.saturating_add(1).min(UNSET - 1))?;
                        pc = *head as usize;
                        true
                    }
                }
                Inst::Run {
                    atom,
                    min,
                    max,
                    greedy,
                    back,
                } => {
                    let mut count = 0u32;
                    let mut cursor = position;
                    let mut floor = position;
                    let target = if *greedy { *max } else { *min };
                    while count < target {
                        budget.tick()?;
                        match self.read(cursor, *back) {
                            Some((value, next)) if self.single(atom, value) => {
                                cursor = next;
                                count += 1;
                                if count == *min {
                                    floor = cursor;
                                }
                            }
                            _ => break,
                        }
                    }
                    if count < *min {
                        false
                    } else {
                        if *greedy && cursor != floor {
                            self.push(Choice::RunGreedy {
                                next: pc as u32 + 1,
                                position: cursor as u32,
                                floor: floor as u32,
                                back: *back,
                                trail: self.trail.len() as u32,
                            })?;
                        } else if !*greedy && count < *max {
                            self.push(Choice::RunLazy {
                                pc: pc as u32,
                                position: cursor as u32,
                                count,
                                trail: self.trail.len() as u32,
                            })?;
                        }
                        position = cursor;
                        pc += 1;
                        true
                    }
                }
            };
            if advanced {
                continue;
            }
            // Backtrack to the most recent choice made by this call.
            loop {
                if self.stack.len() == base {
                    return Ok(None);
                }
                budget.tick()?;
                let top = self.stack.len() - 1;
                match self.stack[top] {
                    Choice::Branch {
                        pc: target,
                        position: saved,
                        trail,
                    } => {
                        self.stack.pop();
                        self.undo(trail as usize);
                        pc = target as usize;
                        position = saved as usize;
                        break;
                    }
                    Choice::RunGreedy {
                        next,
                        position: saved,
                        floor,
                        back,
                        trail,
                    } => {
                        self.undo(trail as usize);
                        // Step one character back towards the floor.
                        let stepped = self
                            .read(saved as usize, !back)
                            .map_or(floor as usize, |(_, previous)| previous);
                        if stepped == floor as usize {
                            self.stack.pop();
                        } else if let Choice::RunGreedy { position, .. } = &mut self.stack[top] {
                            *position = stepped as u32;
                        }
                        pc = next as usize;
                        position = stepped;
                        break;
                    }
                    Choice::RunLazy {
                        pc: run,
                        position: saved,
                        count,
                        trail,
                    } => {
                        self.undo(trail as usize);
                        let Inst::Run {
                            atom, max, back, ..
                        } = &program.code[run as usize]
                        else {
                            return Err(JsError::Internal(
                                "regular expression lazy choice lost its instruction".into(),
                            ));
                        };
                        match self.read(saved as usize, *back) {
                            Some((value, next)) if self.single(atom, value) => {
                                if count + 1 < *max {
                                    if let Choice::RunLazy {
                                        position, count, ..
                                    } = &mut self.stack[top]
                                    {
                                        *position = next as u32;
                                        *count += 1;
                                    }
                                } else {
                                    self.stack.pop();
                                }
                                pc = run as usize + 1;
                                position = next;
                                break;
                            }
                            _ => {
                                self.stack.pop();
                            }
                        }
                    }
                    Choice::Strings {
                        pc: target,
                        position: saved,
                        group,
                        trail,
                    } => {
                        self.stack.pop();
                        self.undo(trail as usize);
                        if let Some(next) =
                            self.strings(target as usize, saved as usize, group as usize, budget)?
                        {
                            pc = target as usize + 1;
                            position = next;
                            break;
                        }
                    }
                }
            }
        }
    }
}
struct Compiler {
    code: Vec<Inst>,
    names: Vec<Option<Vec<u16>>>,
    registers: usize,
    groups: usize,
}
impl Compiler {
    fn compile(parsed: parse::Parsed, flags: Flags) -> Result<Program, JsException> {
        let mut compiler = Compiler {
            code: Vec::new(),
            names: parsed.names,
            registers: 0,
            groups: parsed.groups,
        };
        compiler.node(&parsed.node, false)?;
        compiler.code.push(Inst::Accept);
        let (prefix, prefix_fold) = literal_prefix(&parsed.node, flags.unicode);
        let prefix_failure = prefix_failure_table(&prefix);
        let strings = parsed
            .strings
            .into_iter()
            .map(|strings| {
                // The parser orders strings longest first, then by content.
                let mut groups: Vec<(usize, Vec<Vec<u32>>)> = Vec::new();
                for string in strings {
                    match groups.last_mut() {
                        Some((length, members)) if *length == string.len() => members.push(string),
                        _ => groups.push((string.len(), vec![string])),
                    }
                }
                StringSet { groups }
            })
            .collect();
        Ok(Program {
            code: compiler.code,
            sets: parsed.sets,
            strings,
            groups: parsed.groups,
            names: compiler.names,
            registers: compiler.registers,
            unicode: flags.unicode,
            prefix,
            prefix_failure,
            prefix_fold,
        })
    }
    fn here(&self) -> u32 {
        self.code.len() as u32
    }
    fn single(node: &Node) -> Option<Single> {
        Some(match node {
            Node::Char { value, fold } => Single::Char {
                value: *value,
                fold: *fold,
            },
            Node::Any { dot_all } => Single::Any { dot_all: *dot_all },
            Node::Set { set, invert } => Single::Set {
                set: *set as u32,
                invert: *invert,
            },
            _ => return None,
        })
    }
    fn node(&mut self, node: &Node, back: bool) -> Result<(), JsException> {
        if self.code.len() > 65_536 {
            return Err(JsException::resource(
                "regular expression program limit exceeded",
            ));
        }
        if let Some(atom) = Self::single(node) {
            self.code.push(Inst::Single { atom, back });
            return Ok(());
        }
        match node {
            Node::Empty | Node::Char { .. } | Node::Any { .. } | Node::Set { .. } => {}
            Node::Strings { strings, fold } => self.code.push(Inst::Strings {
                strings: *strings as u32,
                fold: *fold,
                back,
            }),
            Node::Start { multiline } => self.code.push(Inst::Start {
                multiline: *multiline,
            }),
            Node::End { multiline } => self.code.push(Inst::End {
                multiline: *multiline,
            }),
            Node::Boundary { negated, fold } => self.code.push(Inst::Boundary {
                negated: *negated,
                fold: *fold,
            }),
            Node::Group { node, index } => {
                let slots = index.map(|index| (index as u32 * 2, index as u32 * 2 + 1));
                // Captures always record start before end, whichever way the
                // enclosing lookaround reads.
                if let Some((first, last)) = slots {
                    self.code.push(Inst::Save(if back { last } else { first }));
                }
                self.node(node, back)?;
                if let Some((first, last)) = slots {
                    self.code.push(Inst::Save(if back { first } else { last }));
                }
            }
            Node::Look {
                node,
                behind,
                negative,
            } => {
                let look = self.code.len();
                self.code.push(Inst::Look {
                    negative: *negative,
                    next: 0,
                });
                self.node(node, *behind)?;
                self.code.push(Inst::Accept);
                let after = self.here();
                if let Inst::Look { next, .. } = &mut self.code[look] {
                    *next = after;
                }
            }
            Node::Backref { groups, fold } => self.code.push(Inst::Backref {
                groups: groups.iter().map(|group| *group as u32).collect(),
                fold: *fold,
                back,
            }),
            Node::NamedBackref { name, fold } => {
                let groups: Box<[u32]> = self
                    .names
                    .iter()
                    .enumerate()
                    .filter(|(_, candidate)| candidate.as_ref() == Some(name))
                    .map(|(index, _)| index as u32)
                    .collect();
                self.code.push(Inst::Backref {
                    groups,
                    fold: *fold,
                    back,
                });
            }
            Node::Repeat {
                node,
                min,
                max,
                greedy,
                groups,
            } => {
                if *max == 0 {
                    return Ok(());
                }
                if let Some(atom) = Self::single(node) {
                    self.code.push(Inst::Run {
                        atom,
                        min: *min,
                        max: *max,
                        greedy: *greedy,
                        back,
                    });
                    return Ok(());
                }
                let register = ((self.groups + 1) * 2 + self.registers) as u32;
                self.registers += 2;
                self.code.push(Inst::LoopStart { register });
                let head = self.code.len();
                self.code.push(Inst::LoopHead {
                    register,
                    min: *min,
                    max: *max,
                    greedy: *greedy,
                    exit: 0,
                });
                self.code.push(Inst::LoopMark { register });
                if groups.0 <= groups.1 {
                    self.code.push(Inst::Clear {
                        first: groups.0 as u32,
                        last: groups.1 as u32,
                    });
                }
                self.node(node, back)?;
                self.code.push(Inst::LoopEnd {
                    register,
                    min: *min,
                    head: head as u32,
                });
                let after = self.here();
                if let Inst::LoopHead { exit, .. } = &mut self.code[head] {
                    *exit = after;
                }
            }
            Node::Concat(nodes) => {
                if back {
                    for node in nodes.iter().rev() {
                        self.node(node, back)?;
                    }
                } else {
                    for node in nodes {
                        self.node(node, back)?;
                    }
                }
            }
            Node::Alternate(nodes) => {
                let mut jumps = Vec::new();
                for (index, node) in nodes.iter().enumerate() {
                    let split = self.code.len();
                    let last = index + 1 == nodes.len();
                    if !last {
                        self.code.push(Inst::Split {
                            first: split as u32 + 1,
                            second: 0,
                        });
                    }
                    self.node(node, back)?;
                    if !last {
                        jumps.push(self.code.len());
                        self.code.push(Inst::Jump(0));
                        let after = self.here();
                        if let Inst::Split { second, .. } = &mut self.code[split] {
                            *second = after;
                        }
                    }
                }
                let end = self.here();
                for jump in jumps {
                    self.code[jump] = Inst::Jump(end);
                }
            }
        }
        Ok(())
    }
}
struct Budget {
    units: u64,
    limit: u64,
    /// The most backtracking states any attempt of this search held.
    states: usize,
}
/// The UTF-16 units every match must start with, and whether they compare
/// through the legacy canonical mapping.
fn literal_prefix(node: &Node, unicode: bool) -> (Vec<u16>, bool) {
    fn trivial(value: u32) -> bool {
        CodeSet::single(value).case_closure(Folding::Legacy) == CodeSet::single(value)
    }
    /// Collect leading literals; false once something else follows.
    fn walk(node: &Node, out: &mut Vec<(u32, bool)>) -> bool {
        if out.len() >= 64 {
            return false;
        }
        match node {
            Node::Empty => true,
            Node::Char { value, fold } => {
                out.push((*value, *fold));
                true
            }
            Node::Group { node, .. } => walk(node, out),
            Node::Concat(nodes) => nodes.iter().all(|node| walk(node, out)),
            Node::Repeat { node, min, max, .. } => {
                if let Node::Char { value, fold } = **node {
                    // A short prefix is sufficient for filtering, and
                    // quantified literals must never allocate based on an
                    // authored repeat count.
                    let count = (*min as usize).min(64 - out.len());
                    out.extend(std::iter::repeat_n((value, fold), count));
                    min == max && out.len() < 64
                } else {
                    false
                }
            }
            Node::Alternate(nodes) => {
                let mut common: Option<Vec<(u32, bool)>> = None;
                for node in nodes {
                    let mut prefix = Vec::new();
                    walk(node, &mut prefix);
                    common = Some(match common {
                        None => prefix,
                        Some(mut common) => {
                            let length = common
                                .iter()
                                .zip(&prefix)
                                .take_while(|(a, b)| a == b)
                                .count();
                            common.truncate(length);
                            common
                        }
                    });
                }
                out.extend(common.unwrap_or_default());
                false
            }
            _ => false,
        }
    }
    let mut literals = Vec::new();
    walk(node, &mut literals);
    literals.truncate(64);
    // KMP needs one equality for the whole prefix: exact units, or (without
    // u or v) units compared through the legacy canonical mapping.
    let fold = !unicode && literals.first().is_some_and(|(_, fold)| *fold);
    let mut prefix = Vec::new();
    for (value, folded) in literals {
        let compatible = if fold {
            folded || trivial(value)
        } else {
            !folded
        };
        if !compatible {
            break;
        }
        let Some(character) = char::from_u32(value) else {
            // A lone surrogate literal; with u or v it must not match half
            // of a pair, which the full matcher decides.
            if unicode {
                break;
            }
            prefix.push(value as u16);
            continue;
        };
        let mut units = [0u16; 2];
        prefix.extend_from_slice(character.encode_utf16(&mut units));
    }
    (prefix, fold)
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
}
fn line_terminator(value: u32) -> bool {
    matches!(value, 10 | 13 | 0x2028 | 0x2029)
}
fn word(unit: u16, fold: bool) -> bool {
    (48..=57).contains(&unit)
        || (65..=90).contains(&unit)
        || (97..=122).contains(&unit)
        || unit == 95
        || fold && (unit == 0x17f || unit == 0x212a)
}
fn syntax(message: &str) -> JsException {
    JsException::syntax_error(message)
}
fn limit(message: &str) -> JsError {
    JsError::Resource(message.into())
}

#[cfg(test)]
#[path = "regexp_tests.rs"]
mod tests;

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
