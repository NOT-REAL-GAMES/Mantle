//! Character sets for the bounded regular-expression engine: sorted code
//! point ranges, the set algebra the `v` flag needs, case closure and the
//! Unicode property lookups backed by the generated tables.
use super::unicode_tables as tables;

pub(super) const MAX_CODE_POINT: u32 = 0x10ffff;

/// A set of code points (or of UTF-16 code units when neither `u` nor `v` is
/// present) held as sorted, non-adjacent inclusive ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct CodeSet {
    ranges: Vec<(u32, u32)>,
}

/// Which characters `Canonicalize` treats as equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Folding {
    /// `u` or `v`: Unicode simple case folding.
    Unicode,
    /// Neither flag: `toUppercase` of a single UTF-16 code unit.
    Legacy,
}

impl CodeSet {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn single(value: u32) -> Self {
        Self {
            ranges: vec![(value, value)],
        }
    }
    pub fn range(first: u32, last: u32) -> Self {
        Self {
            ranges: vec![(first, last)],
        }
    }
    /// Build a set from a generated flat `first, last` table.
    pub fn from_table(table: &[u32]) -> Self {
        Self {
            ranges: pairs(table).collect(),
        }
    }
    pub fn from_ranges(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (first, last) in ranges {
            match merged.last_mut() {
                Some(previous) if first <= previous.1.saturating_add(1) => {
                    previous.1 = previous.1.max(last)
                }
                _ => merged.push((first, last)),
            }
        }
        Self { ranges: merged }
    }
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
    pub fn bytes(&self) -> usize {
        self.ranges.len() * 8 + 24
    }
    pub fn contains(&self, value: u32) -> bool {
        // Most pattern classes are a handful of ranges; a short scan beats a
        // binary search there and large property sets take the search.
        if self.ranges.len() <= 8 {
            return self
                .ranges
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&value));
        }
        let index = self.ranges.partition_point(|(_, last)| *last < value);
        self.ranges
            .get(index)
            .is_some_and(|(first, _)| *first <= value)
    }
    pub fn add(&mut self, first: u32, last: u32) {
        self.ranges.push((first, last));
        if self.ranges.len() > 1 {
            *self = Self::from_ranges(std::mem::take(&mut self.ranges));
        }
    }
    pub fn union(&self, other: &Self) -> Self {
        let mut ranges = self.ranges.clone();
        ranges.extend_from_slice(&other.ranges);
        Self::from_ranges(ranges)
    }
    /// Everything in `universe` that is not in this set.
    pub fn complement(&self, universe: &Self) -> Self {
        universe.subtract(self)
    }
    pub fn subtract(&self, other: &Self) -> Self {
        let mut result = Vec::new();
        let mut index = 0;
        for (first, last) in &self.ranges {
            let mut cursor = *first;
            while index < other.ranges.len() && other.ranges[index].1 < cursor {
                index += 1;
            }
            let mut probe = index;
            let mut open = true;
            while probe < other.ranges.len() && other.ranges[probe].0 <= *last {
                let (start, end) = other.ranges[probe];
                if start > cursor {
                    result.push((cursor, start - 1));
                }
                if end >= *last {
                    open = false;
                    break;
                }
                cursor = end + 1;
                probe += 1;
            }
            if open && cursor <= *last {
                result.push((cursor, *last));
            }
        }
        Self { ranges: result }
    }
    pub fn intersect(&self, other: &Self) -> Self {
        let mut result = Vec::new();
        let (mut left, mut right) = (0, 0);
        while left < self.ranges.len() && right < other.ranges.len() {
            let (a, b) = self.ranges[left];
            let (c, d) = other.ranges[right];
            let (first, last) = (a.max(c), b.min(d));
            if first <= last {
                result.push((first, last));
            }
            if b < d {
                left += 1;
            } else {
                right += 1;
            }
        }
        Self { ranges: result }
    }
    /// Add every character whose canonical form equals that of a member, so a
    /// plain membership test answers "is there a member `a` with
    /// `Canonicalize(a) == Canonicalize(ch)`".
    pub fn case_closure(&self, folding: Folding) -> Self {
        let orbits = match folding {
            Folding::Unicode => tables::SIMPLE_CASE_FOLDING_ORBITS,
            Folding::Legacy => tables::LEGACY_UPPERCASE_ORBITS,
        };
        let mut extra = Vec::new();
        let mut index = 0;
        while index < orbits.len() {
            let length = orbits[index] as usize;
            let members = &orbits[index + 1..index + 1 + length];
            if members.iter().any(|member| self.contains(*member)) {
                extra.extend(members.iter().map(|member| (*member, *member)));
            }
            index += length + 1;
        }
        if extra.is_empty() {
            return self.clone();
        }
        extra.extend_from_slice(&self.ranges);
        Self::from_ranges(extra)
    }
    /// `MaybeSimpleCaseFolding` for single code points: map every member to
    /// its simple case folding.
    pub fn simple_fold(&self) -> Self {
        let folding = tables::SIMPLE_CASE_FOLDING;
        let mut removed = Vec::new();
        let mut added = Vec::new();
        for (from, to) in pairs(folding) {
            if self.contains(from) {
                removed.push((from, from));
                added.push((to, to));
            }
        }
        if removed.is_empty() {
            return self.clone();
        }
        self.subtract(&Self::from_ranges(removed))
            .union(&Self::from_ranges(added))
    }
    /// The code points that are their own simple case folding: the universe
    /// of a case-insensitive `v`-mode complement.
    pub fn fold_fixed_points() -> Self {
        let keys = pairs(tables::SIMPLE_CASE_FOLDING)
            .map(|(from, _)| (from, from))
            .collect();
        Self::range(0, MAX_CODE_POINT).subtract(&Self::from_ranges(keys))
    }
}

fn mapped(table: &[u32], value: u32) -> u32 {
    let (mut low, mut high) = (0, table.len() / 2);
    while low < high {
        let middle = (low + high) / 2;
        match table[middle * 2].cmp(&value) {
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
            std::cmp::Ordering::Equal => return table[middle * 2 + 1],
        }
    }
    value
}

/// `scf(value)`: Unicode simple case folding.
pub(super) fn simple_fold(value: u32) -> u32 {
    if value < 128 {
        return if (65..=90).contains(&value) {
            value + 32
        } else {
            value
        };
    }
    mapped(tables::SIMPLE_CASE_FOLDING, value)
}

/// `Canonicalize` without `u` or `v`: the single-unit uppercase mapping.
pub(super) fn legacy_upper(value: u32) -> u32 {
    if value < 128 {
        return if (97..=122).contains(&value) {
            value - 32
        } else {
            value
        };
    }
    mapped(tables::LEGACY_UPPERCASE, value)
}

pub(super) fn canonical(value: u32, folding: Folding) -> u32 {
    match folding {
        Folding::Unicode => simple_fold(value),
        Folding::Legacy => legacy_upper(value),
    }
}

/// A resolved `\p{…}` expression.
pub(super) enum Property {
    Set(CodeSet),
    /// A property of strings: the sequences of its tables.
    Strings(&'static [&'static [u32]]),
}

fn find<T: Copy>(table: &[(&str, T)], name: &str) -> Option<T> {
    table
        .binary_search_by(|(candidate, _)| (*candidate).cmp(name))
        .ok()
        .map(|index| table[index].1)
}

/// The entries of a generated flat table of pairs.
fn pairs(table: &[u32]) -> impl Iterator<Item = (u32, u32)> + '_ {
    table
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| (pair[0], pair[1]))
}
fn general_category(value: &str) -> Option<CodeSet> {
    let members = find(tables::GENERAL_CATEGORY_VALUES, value)?;
    let mut ranges = Vec::new();
    for table in members {
        ranges.extend(pairs(table));
    }
    Some(CodeSet::from_ranges(ranges))
}

/// Resolve `\p{name}` or `\p{name=value}` exactly as ECMA-262 lists them:
/// names and values are case sensitive and never loosely matched.
pub(super) fn property(name: &str, value: Option<&str>, strings: bool) -> Option<Property> {
    if let Some(value) = value {
        return match name {
            "General_Category" | "gc" => general_category(value).map(Property::Set),
            "Script" | "sc" => tables::SCRIPT_VALUES
                .binary_search_by(|entry| entry.0.cmp(value))
                .ok()
                .map(|index| Property::Set(CodeSet::from_table(tables::SCRIPT_VALUES[index].1))),
            "Script_Extensions" | "scx" => tables::SCRIPT_VALUES
                .binary_search_by(|entry| entry.0.cmp(value))
                .ok()
                .map(|index| Property::Set(CodeSet::from_table(tables::SCRIPT_VALUES[index].2))),
            _ => None,
        };
    }
    if let Some(set) = general_category(name) {
        return Some(Property::Set(set));
    }
    match name {
        "Any" => return Some(Property::Set(CodeSet::range(0, MAX_CODE_POINT))),
        "ASCII" => return Some(Property::Set(CodeSet::range(0, 127))),
        "Assigned" => {
            return Some(Property::Set(
                CodeSet::from_table(tables::GC_CN).complement(&CodeSet::range(0, MAX_CODE_POINT)),
            ));
        }
        _ => {}
    }
    if let Some(table) = find(tables::BINARY_PROPERTIES, name) {
        return Some(Property::Set(CodeSet::from_table(table)));
    }
    if strings && let Some(members) = find(tables::STRING_PROPERTIES, name) {
        return Some(Property::Strings(members));
    }
    None
}

/// True when `name` is a property of strings, whatever the current mode.
pub(super) fn is_string_property(name: &str) -> bool {
    find(tables::STRING_PROPERTIES, name).is_some()
}

pub(super) fn id_start(value: u32) -> bool {
    value == 36 || value == 95 || table_contains(tables::BIN_ID_START, value)
}

pub(super) fn id_continue(value: u32) -> bool {
    value == 36
        || value == 0x200c
        || value == 0x200d
        || table_contains(tables::BIN_ID_CONTINUE, value)
}

/// Membership in a generated flat range table.
pub(super) fn table_contains(table: &[u32], value: u32) -> bool {
    let (mut low, mut high) = (0, table.len() / 2);
    while low < high {
        let middle = (low + high) / 2;
        if table[middle * 2 + 1] < value {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low < table.len() / 2 && table[low * 2] <= value
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn set_algebra_matches_per_point_definitions() {
        let a = CodeSet::from_ranges(vec![(1, 5), (10, 20), (30, 30), (40, 60)]);
        let b = CodeSet::from_ranges(vec![(0, 1), (4, 12), (20, 45), (60, 70)]);
        let universe = CodeSet::range(0, 80);
        for point in 0..=80 {
            let (in_a, in_b) = (a.contains(point), b.contains(point));
            assert_eq!(a.union(&b).contains(point), in_a || in_b, "union {point}");
            assert_eq!(
                a.intersect(&b).contains(point),
                in_a && in_b,
                "intersect {point}"
            );
            assert_eq!(
                a.subtract(&b).contains(point),
                in_a && !in_b,
                "subtract {point}"
            );
            assert_eq!(a.complement(&universe).contains(point), !in_a);
        }
        assert_eq!(a.subtract(&a), CodeSet::new());
        assert_eq!(a.union(&a), a);
    }
    #[test]
    fn case_tables_follow_the_two_canonicalize_definitions() {
        // Kelvin sign and long s fold to ASCII letters only in Unicode mode.
        assert_eq!(simple_fold(0x212a), 0x6b);
        assert_eq!(legacy_upper(0x212a), 0x212a);
        assert_eq!(simple_fold(0x17f), 0x73);
        assert_eq!(legacy_upper(0x17f), 0x17f);
        // Sharp s has no single-unit uppercase; final sigma shares sigma's.
        assert_eq!(legacy_upper(0xdf), 0xdf);
        assert_eq!(legacy_upper(0x3c2), 0x3a3);
        assert_eq!(simple_fold(0x3c2), 0x3c3);
        let closure = CodeSet::single(0x6b).case_closure(Folding::Unicode);
        assert!(closure.contains(0x4b) && closure.contains(0x212a));
        let legacy = CodeSet::single(0x6b).case_closure(Folding::Legacy);
        assert!(legacy.contains(0x4b) && !legacy.contains(0x212a));
        let folded = CodeSet::range(0x41, 0x5a).simple_fold();
        assert_eq!(folded, CodeSet::range(0x61, 0x7a));
        assert!(!CodeSet::fold_fixed_points().contains(0x41));
        assert!(CodeSet::fold_fixed_points().contains(0x61));
    }
    #[test]
    fn properties_resolve_only_exact_listed_names() {
        let set = |name, value| match property(name, value, false) {
            Some(Property::Set(set)) => set,
            _ => panic!("{name} did not resolve"),
        };
        assert!(set("Lu", None).contains(0x41));
        assert!(set("Letter", None).contains(0x61));
        assert!(set("gc", Some("Nd")).contains(0x39));
        assert!(set("Script", Some("Greek")).contains(0x3b1));
        assert!(set("scx", Some("Grek")).contains(0x342));
        assert!(!set("sc", Some("Grek")).contains(0x342));
        assert!(set("AHex", None).contains(0x46));
        assert!(!set("Assigned", None).contains(0x378));
        assert!(set("Any", None).contains(MAX_CODE_POINT));
        assert!(property("lu", None, false).is_none());
        assert!(property("Script", None, false).is_none());
        assert!(property("General_Category", Some("Greek"), false).is_none());
        assert!(property("RGI_Emoji", None, false).is_none());
        assert!(matches!(
            property("RGI_Emoji", None, true),
            Some(Property::Strings(tables)) if tables.len() == 6
        ));
        assert!(id_start(0x61) && id_start(36) && !id_start(0x30) && id_continue(0x30));
        assert_eq!(tables::UNICODE_VERSION, "16.0.0");
    }
}
