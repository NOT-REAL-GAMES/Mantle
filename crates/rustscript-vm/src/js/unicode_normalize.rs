//! Unicode normalization forms (UAX #15) for `String.prototype.normalize`,
//! driven by the generated Unicode tables.
use super::unicode_tables as tables;

const S_BASE: u32 = 0xac00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11a7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const S_COUNT: u32 = L_COUNT * V_COUNT * T_COUNT;

/// Normalize UTF-16 text. `compatibility` selects the K forms and `compose`
/// the C forms. Lone surrogates pass through unchanged.
pub(super) fn normalize(text: &[u16], compatibility: bool, compose: bool) -> Vec<u16> {
    let mut points = Vec::with_capacity(text.len());
    for unit in char::decode_utf16(text.iter().copied()) {
        match unit {
            Ok(character) => decompose(character as u32, compatibility, &mut points),
            Err(error) => points.push(u32::from(error.unpaired_surrogate())),
        }
    }
    reorder(&mut points);
    if compose {
        compose_in_place(&mut points);
    }
    let mut output = Vec::with_capacity(points.len());
    for point in points {
        match char::from_u32(point) {
            Some(character) => {
                let mut units = [0u16; 2];
                output.extend_from_slice(character.encode_utf16(&mut units));
            }
            None => output.push(point as u16),
        }
    }
    output
}

fn decompose(point: u32, compatibility: bool, output: &mut Vec<u32>) {
    if point < 0xc0 && !(compatibility && point >= 0xa0) {
        output.push(point);
        return;
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&point) {
        let index = point - S_BASE;
        output.push(L_BASE + index / (V_COUNT * T_COUNT));
        output.push(V_BASE + index % (V_COUNT * T_COUNT) / T_COUNT);
        if !index.is_multiple_of(T_COUNT) {
            output.push(T_BASE + index % T_COUNT);
        }
        return;
    }
    let index = tables::DECOMPOSITION_INDEX;
    let (mut low, mut high) = (0, index.len() / 2);
    while low < high {
        let middle = (low + high) / 2;
        if index[middle * 2] < point {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    if low < index.len() / 2 && index[low * 2] == point {
        let entry = index[low * 2 + 1];
        if compatibility || entry & 1 == 0 {
            let (offset, length) = ((entry >> 6) as usize, (entry >> 1 & 31) as usize);
            for mapped in &tables::DECOMPOSITION_DATA[offset..offset + length] {
                decompose(*mapped, compatibility, output);
            }
            return;
        }
    }
    output.push(point);
}

fn combining_class(point: u32) -> u32 {
    if point < 0x300 {
        return 0;
    }
    let table = tables::COMBINING_CLASS;
    let (mut low, mut high) = (0, table.len() / 3);
    while low < high {
        let middle = (low + high) / 2;
        if table[middle * 3 + 1] < point {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    if low < table.len() / 3 && table[low * 3] <= point {
        table[low * 3 + 2]
    } else {
        0
    }
}

/// Canonical ordering: a stable sort of every run of combining marks.
fn reorder(points: &mut [u32]) {
    let mut index = 0;
    while index < points.len() {
        if combining_class(points[index]) == 0 {
            index += 1;
            continue;
        }
        let start = index;
        while index < points.len() && combining_class(points[index]) != 0 {
            index += 1;
        }
        points[start..index].sort_by_key(|point| combining_class(*point));
    }
}

fn compose_pair(first: u32, second: u32) -> Option<u32> {
    if (L_BASE..L_BASE + L_COUNT).contains(&first) && (V_BASE..V_BASE + V_COUNT).contains(&second) {
        return Some(S_BASE + ((first - L_BASE) * V_COUNT + (second - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&first)
        && (first - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&second)
    {
        return Some(first + (second - T_BASE));
    }
    let table = tables::COMPOSITION;
    let (mut low, mut high) = (0, table.len() / 3);
    while low < high {
        let middle = (low + high) / 2;
        if (table[middle * 3], table[middle * 3 + 1]) < (first, second) {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    (low < table.len() / 3 && table[low * 3] == first && table[low * 3 + 1] == second)
        .then(|| table[low * 3 + 2])
}

fn compose_in_place(points: &mut Vec<u32>) {
    let mut starter: Option<usize> = None;
    // Class of the last mark kept after the starter, or None when the next
    // character is adjacent to it.
    let mut last: Option<u32> = None;
    let mut length = 0;
    for index in 0..points.len() {
        let point = points[index];
        let class = combining_class(point);
        if let Some(position) = starter
            && last.is_none_or(|last| last < class)
            && let Some(composite) = compose_pair(points[position], point)
        {
            points[position] = composite;
            continue;
        }
        if class == 0 {
            starter = Some(length);
            last = None;
        } else {
            last = Some(class);
        }
        points[length] = point;
        length += 1;
    }
    points.truncate(length);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn forms(text: &str) -> [String; 4] {
        let units: Vec<u16> = text.encode_utf16().collect();
        [(false, true), (false, false), (true, true), (true, false)]
            .map(|(k, c)| String::from_utf16(&normalize(&units, k, c)).unwrap())
    }
    #[test]
    fn composes_decomposes_and_orders_marks() {
        assert_eq!(
            forms("\u{1e9b}\u{323}"),
            [
                "\u{1e9b}\u{323}".to_owned(),
                "\u{17f}\u{323}\u{307}".to_owned(),
                "\u{1e69}".to_owned(),
                "s\u{323}\u{307}".to_owned(),
            ]
        );
        assert_eq!(forms("\u{c5}")[1], "A\u{30a}");
        assert_eq!(forms("\u{212b}")[0], "\u{c5}");
        assert_eq!(forms("\u{fb01}")[2], "fi");
        // Hangul syllables are handled arithmetically.
        assert_eq!(forms("\u{d4db}")[1], "\u{1111}\u{1171}\u{11b6}");
        assert_eq!(forms("\u{1111}\u{1171}\u{11b6}")[0], "\u{d4db}");
        // Marks reorder by class and a blocked mark does not compose.
        assert_eq!(
            forms("a\u{315}\u{300}\u{5ae}\u{62}")[0],
            "\u{e0}\u{5ae}\u{315}b"
        );
        // Composition exclusions stay decomposed.
        assert_eq!(forms("\u{958}")[0], "\u{915}\u{93c}");
    }
    #[test]
    fn lone_surrogates_pass_through() {
        let units = [0x41, 0xd800, 0x30a, 0xdc00];
        assert_eq!(normalize(&units, false, true), units);
    }
    /// Runs the official conformance file when its path is supplied:
    /// `UNICODE_NORMALIZATION_TEST=…/NormalizationTest.txt cargo test -p
    /// rustscript-vm normalization_conformance -- --ignored`.
    #[test]
    #[ignore = "needs NormalizationTest.txt; see tools/unicode/README.md"]
    fn normalization_conformance() {
        let path = std::env::var("UNICODE_NORMALIZATION_TEST").expect("set the test file path");
        let text = std::fs::read_to_string(path).unwrap();
        let mut checked = 0;
        for line in text.lines() {
            let line = line.split('#').next().unwrap().trim();
            if line.is_empty() || line.starts_with('@') {
                continue;
            }
            let columns: Vec<Vec<u16>> = line
                .split(';')
                .take(5)
                .map(|column| {
                    column
                        .split_whitespace()
                        .flat_map(|point| {
                            let point = u32::from_str_radix(point, 16).unwrap();
                            let mut units = [0u16; 2];
                            char::from_u32(point)
                                .unwrap()
                                .encode_utf16(&mut units)
                                .to_vec()
                        })
                        .collect()
                })
                .collect();
            let [c1, c2, c3, c4, c5] = &columns[..] else {
                panic!("malformed line {line}")
            };
            for source in [c1, c2, c3] {
                assert_eq!(&normalize(source, false, true), c2, "NFC {line}");
                assert_eq!(&normalize(source, false, false), c3, "NFD {line}");
            }
            for source in [c4, c5] {
                assert_eq!(&normalize(source, false, true), c4, "NFC {line}");
                assert_eq!(&normalize(source, false, false), c5, "NFD {line}");
            }
            for source in [c1, c2, c3, c4, c5] {
                assert_eq!(&normalize(source, true, true), c4, "NFKC {line}");
                assert_eq!(&normalize(source, true, false), c5, "NFKD {line}");
            }
            checked += 1;
        }
        assert!(checked > 15_000);
    }
}
