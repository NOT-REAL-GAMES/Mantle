#!/usr/bin/env python3
"""Generate crates/rustscript-vm/src/js/unicode_tables.rs from the Unicode data files.

The VM has no dependencies, so the Unicode data its regular expressions and
String.prototype.normalize need is generated into the repository by this
script. Inputs are the official, unmodified Unicode files listed in
SHA256SUMS next to this script; see README.md for where they come from.

    python3 tools/unicode/generate.py --data artifacts/unicode/16.0.0
    python3 tools/unicode/generate.py --data artifacts/unicode/16.0.0 --check

Only the Python standard library is used.
"""

import argparse
import hashlib
import io
import os
import sys
import zipfile

VERSION = "16.0.0"
HERE = os.path.dirname(os.path.abspath(__file__))
OUTPUT = os.path.normpath(
    os.path.join(HERE, "..", "..", "crates", "rustscript-vm", "src", "js", "unicode_tables.rs")
)
MAX = 0x10FFFF

# ECMA-262 2025, table "Binary Unicode property aliases and their canonical
# property names". Any, ASCII and Assigned are derived by the VM.
BINARY_PROPERTIES = """
ASCII_Hex_Digit Alphabetic Bidi_Control Bidi_Mirrored Case_Ignorable Cased
Changes_When_Casefolded Changes_When_Casemapped Changes_When_Lowercased
Changes_When_NFKC_Casefolded Changes_When_Titlecased Changes_When_Uppercased
Dash Default_Ignorable_Code_Point Deprecated Diacritic Emoji Emoji_Component
Emoji_Modifier Emoji_Modifier_Base Emoji_Presentation Extended_Pictographic
Extender Grapheme_Base Grapheme_Extend Hex_Digit IDS_Binary_Operator
IDS_Trinary_Operator ID_Continue ID_Start Ideographic Join_Control
Logical_Order_Exception Lowercase Math Noncharacter_Code_Point Pattern_Syntax
Pattern_White_Space Quotation_Mark Radical Regional_Indicator Sentence_Terminal
Soft_Dotted Terminal_Punctuation Unified_Ideograph Uppercase Variation_Selector
White_Space XID_Continue XID_Start
""".split()

# ECMA-262 2025, table "Binary Unicode properties of strings".
STRING_PROPERTIES = [
    "Basic_Emoji",
    "Emoji_Keycap_Sequence",
    "RGI_Emoji_Modifier_Sequence",
    "RGI_Emoji_Flag_Sequence",
    "RGI_Emoji_Tag_Sequence",
    "RGI_Emoji_ZWJ_Sequence",
    "RGI_Emoji",
]


def fail(message):
    sys.exit(f"generate.py: {message}")


class Inputs:
    """The pinned input files, verified against SHA256SUMS before use."""

    def __init__(self, root):
        self.root = root
        sums = {}
        with open(os.path.join(HERE, "SHA256SUMS"), encoding="ascii") as handle:
            for line in handle:
                digest, name = line.split()
                sums[name] = digest
        for name, digest in sums.items():
            path = os.path.join(root, name)
            if not os.path.isfile(path):
                fail(f"missing input {path}")
            with open(path, "rb") as handle:
                actual = hashlib.sha256(handle.read()).hexdigest()
            if actual != digest:
                fail(f"{name} does not match SHA256SUMS")
        self.ucd = zipfile.ZipFile(os.path.join(root, "UCD.zip"))

    def ucd_lines(self, name):
        with self.ucd.open(name) as handle:
            yield from io.TextIOWrapper(handle, encoding="utf-8")

    def emoji_lines(self, name):
        with open(os.path.join(self.root, "emoji-16.0", name), encoding="utf-8") as handle:
            yield from handle


def fields(lines):
    """Yield the semicolon-separated fields of each data line."""
    for line in lines:
        line = line.split("#", 1)[0].strip()
        if line:
            yield [part.strip() for part in line.split(";")]


def code_range(text):
    first, _, last = text.partition("..")
    return int(first, 16), int(last or first, 16)


def to_ranges(points):
    """Sorted, merged inclusive ranges for a set of code points."""
    ranges = []
    for point in sorted(points):
        if ranges and ranges[-1][1] + 1 == point:
            ranges[-1][1] = point
        else:
            ranges.append([point, point])
    return ranges


def property_file(lines):
    """Map property name -> set of code points for a `range ; Name` file."""
    table = {}
    for row in fields(lines):
        first, last = code_range(row[0])
        table.setdefault(row[1], set()).update(range(first, last + 1))
    return table


class Writer:
    def __init__(self):
        self.out = []

    def line(self, text=""):
        self.out.append(text)

    def numbers(self, name, values, doc):
        self.line(f"/// {doc}")
        self.line("#[rustfmt::skip]")
        self.line(f"pub(in crate::js) static {name}: &[u32] = &[")
        row = "   "
        for value in values:
            item = f" 0x{value:X}," if value > 9 else f" {value},"
            if len(row) + len(item) > 98:
                self.line(row)
                row = "   "
            row += item
        if row.strip():
            self.line(row)
        self.line("];")

    def ranges(self, name, ranges, doc):
        self.numbers(name, [value for pair in ranges for value in pair], doc)

    def text(self):
        return "\n".join(self.out) + "\n"


def ident(name):
    return "".join(ch if ch.isalnum() else "_" for ch in name).upper()


def general_categories(inputs, writer):
    table = property_file(inputs.ucd_lines("extracted/DerivedGeneralCategory.txt"))
    covered = sum(len(points) for points in table.values())
    if covered != MAX + 1:
        fail("General_Category does not partition the code space")
    aliases = []  # (alias, [leaf short names])
    for line in inputs.ucd_lines("PropertyValueAliases.txt"):
        if not line.startswith("gc ;"):
            continue
        body, _, comment = line.partition("#")
        names = [part.strip() for part in body.split(";")][1:]
        names = [name for name in names if name]
        leaves = [part.strip() for part in comment.split("|")] if comment.strip() else [names[0]]
        for leaf in leaves:
            if leaf not in table:
                fail(f"unknown General_Category {leaf}")
        for name in names:
            aliases.append((name, leaves))
    leaves = sorted(table)
    for leaf in leaves:
        writer.ranges(f"GC_{ident(leaf)}", to_ranges(table[leaf]), f"General_Category={leaf}.")
    writer.line("/// Every General_Category value name and alias, sorted by name, with the")
    writer.line("/// tables whose union is that value.")
    writer.line("#[rustfmt::skip]")
    writer.line("pub(in crate::js) static GENERAL_CATEGORY_VALUES: &[(&str, &[&[u32]])] = &[")
    for name, members in sorted(aliases):
        tables = ", ".join(f"GC_{ident(member)}" for member in members)
        writer.line(f'    ("{name}", &[{tables}]),')
    writer.line("];")
    return table


def scripts(inputs, writer):
    script = property_file(inputs.ucd_lines("Scripts.txt"))
    names = []  # (short, [all names])
    for row in fields(inputs.ucd_lines("PropertyValueAliases.txt")):
        if row[0] == "sc":
            names.append((row[1], [name for name in row[1:] if name]))
    long_of = {short: all_names[1] for short, all_names in names}
    short_of = {long: short for short, long in long_of.items()}
    assigned = set()
    for points in script.values():
        assigned |= points
    script["Unknown"] = set(range(MAX + 1)) - assigned
    script.setdefault("Katakana_Or_Hiragana", set())
    for long in script:
        if long not in short_of:
            fail(f"script {long} has no alias entry")
    # Script_Extensions: explicit sets replace the Script value of a code point.
    extensions = {long: set(points) for long, points in script.items()}
    for row in fields(inputs.ucd_lines("ScriptExtensions.txt")):
        first, last = code_range(row[0])
        listed = [long_of[short] for short in row[1].split()]
        for point in range(first, last + 1):
            for points in extensions.values():
                points.discard(point)
            for long in listed:
                extensions[long].add(point)
    entries = []
    for short, all_names in sorted(names):
        long = long_of[short]
        base = f"SC_{ident(short)}"
        writer.ranges(base, to_ranges(script[long]), f"Script={long}.")
        if extensions[long] == script[long]:
            extended = base
        else:
            extended = f"SCX_{ident(short)}"
            writer.ranges(extended, to_ranges(extensions[long]), f"Script_Extensions={long}.")
        for name in all_names:
            entries.append((name, base, extended))
    writer.line("/// Every Script value name and alias, sorted by name, with its Script and")
    writer.line("/// Script_Extensions tables.")
    writer.line("#[rustfmt::skip]")
    writer.line("pub(in crate::js) static SCRIPT_VALUES: &[(&str, &[u32], &[u32])] = &[")
    for name, base, extended in sorted(entries):
        writer.line(f'    ("{name}", {base}, {extended}),')
    writer.line("];")


def binary_properties(inputs, writer):
    table = {}
    for name in ("PropList.txt", "DerivedCoreProperties.txt", "emoji/emoji-data.txt"):
        for row in fields(inputs.ucd_lines(name)):
            first, last = code_range(row[0])
            # DerivedCoreProperties also lists valued properties (InCB).
            if len(row) == 2:
                table.setdefault(row[1], set()).update(range(first, last + 1))
    for row in fields(inputs.ucd_lines("DerivedNormalizationProps.txt")):
        if len(row) == 2 and row[1] in ("Changes_When_NFKC_Casefolded", "Full_Composition_Exclusion"):
            first, last = code_range(row[0])
            table.setdefault(row[1], set()).update(range(first, last + 1))
    for row in fields(inputs.ucd_lines("extracted/DerivedBinaryProperties.txt")):
        first, last = code_range(row[0])
        table.setdefault(row[1], set()).update(range(first, last + 1))
    aliases = {}
    for row in fields(inputs.ucd_lines("PropertyAliases.txt")):
        for name in row[1:]:
            aliases[name] = [alias for alias in row if alias]
    entries = []
    for name in BINARY_PROPERTIES:
        if name not in table or name not in aliases:
            fail(f"binary property {name} is missing from the data files")
        static = f"BIN_{ident(name)}"
        writer.ranges(static, to_ranges(table[name]), f"Binary property {name}.")
        for alias in dict.fromkeys(aliases[name]):
            entries.append((alias, static))
    writer.line("/// Every supported binary property name and alias, sorted by name.")
    writer.line("#[rustfmt::skip]")
    writer.line("pub(in crate::js) static BINARY_PROPERTIES: &[(&str, &[u32])] = &[")
    for alias, static in sorted(entries):
        writer.line(f'    ("{alias}", {static}),')
    writer.line("];")
    return table


def string_properties(inputs, writer):
    table = {name: [] for name in STRING_PROPERTIES}
    for name in ("emoji-sequences.txt", "emoji-zwj-sequences.txt"):
        for row in fields(inputs.emoji_lines(name)):
            target = table.get(row[1])
            if target is None:
                fail(f"unexpected emoji sequence type {row[1]}")
            if ".." in row[0]:
                first, last = code_range(row[0])
                target.extend([point] for point in range(first, last + 1))
            else:
                target.append([int(part, 16) for part in row[0].split()])
    writer.line("/// Binary properties of strings. Each table is a list of sequences, every one")
    writer.line("/// preceded by its length in code points.")
    for name in STRING_PROPERTIES[:-1]:
        sequences = sorted({tuple(sequence) for sequence in table[name]})
        flat = []
        for sequence in sequences:
            flat.append(len(sequence))
            flat.extend(sequence)
        writer.numbers(f"STR_{ident(name)}", flat, f"Property of strings {name}.")
    writer.line("/// Every property of strings, sorted by name, with the tables whose union it")
    writer.line("/// is. RGI_Emoji is the union of the six other properties.")
    writer.line("#[rustfmt::skip]")
    writer.line("pub(in crate::js) static STRING_PROPERTIES: &[(&str, &[&[u32]])] = &[")
    every = ", ".join(f"STR_{ident(name)}" for name in STRING_PROPERTIES[:-1])
    for name in sorted(STRING_PROPERTIES):
        tables = every if name == "RGI_Emoji" else f"STR_{ident(name)}"
        writer.line(f'    ("{name}", &[{tables}]),')
    writer.line("];")


def orbits(mapping, universe):
    """Groups of code points that share a canonical value, for groups larger than one."""
    groups = {}
    for point in universe:
        groups.setdefault(mapping.get(point, point), []).append(point)
    flat = []
    for canonical in sorted(groups):
        members = sorted(groups[canonical])
        if len(members) > 1:
            flat.append(len(members))
            flat.extend(members)
    return flat


def case_tables(inputs, writer):
    # scf(): simple case folding, statuses C and S of CaseFolding.txt.
    folding = {}
    for row in fields(inputs.ucd_lines("CaseFolding.txt")):
        if row[1] in ("C", "S"):
            folding[int(row[0], 16)] = int(row[2], 16)
    writer.numbers(
        "SIMPLE_CASE_FOLDING",
        [value for point in sorted(folding) for value in (point, folding[point])],
        "Simple case folding (scf) as `code point, folded` pairs sorted by code point.",
    )
    involved = set(folding) | set(folding.values())
    writer.numbers(
        "SIMPLE_CASE_FOLDING_ORBITS",
        orbits(folding, involved),
        "Code points that share a simple case folding: length-prefixed groups.",
    )
    # Canonicalize() without the u or v flag: toUppercase of one UTF-16 code
    # unit, kept only when the result is one code unit and does not turn a
    # non-ASCII unit into an ASCII one.
    simple_upper = {}
    for row in fields(inputs.ucd_lines("UnicodeData.txt")):
        if row[12]:
            simple_upper[int(row[0], 16)] = [int(row[12], 16)]
    for row in fields(inputs.ucd_lines("SpecialCasing.txt")):
        # Entries with a condition list are language or context sensitive.
        if len(row) > 4 and row[4]:
            continue
        simple_upper[int(row[0], 16)] = [int(part, 16) for part in row[3].split()]
    legacy = {}
    for point, upper in simple_upper.items():
        if point > 0xFFFF or len(upper) != 1 or upper[0] > 0xFFFF or upper[0] == point:
            continue
        if point >= 128 and upper[0] < 128:
            continue
        legacy[point] = upper[0]
    writer.numbers(
        "LEGACY_UPPERCASE",
        [value for point in sorted(legacy) for value in (point, legacy[point])],
        "Canonicalize without u or v as `code unit, canonical` pairs sorted by code unit.",
    )
    writer.numbers(
        "LEGACY_UPPERCASE_ORBITS",
        orbits(legacy, set(legacy) | set(legacy.values())),
        "Code units that share a legacy canonical value: length-prefixed groups.",
    )


def normalization_tables(inputs, writer, excluded):
    classes = {}
    canonical = {}
    compatibility = {}
    for row in fields(inputs.ucd_lines("UnicodeData.txt")):
        point = int(row[0], 16)
        if row[1].endswith(", First>") or row[1].endswith(", Last>"):
            continue
        if int(row[3]):
            classes[point] = int(row[3])
        if row[5]:
            parts = row[5].split()
            if parts[0].startswith("<"):
                compatibility[point] = [int(part, 16) for part in parts[1:]]
            else:
                canonical[point] = [int(part, 16) for part in parts]
    triples = []
    for first, last in to_ranges(classes):
        start = first
        for point in range(first, last + 2):
            if point > last or classes[point] != classes[start]:
                triples.extend((start, point - 1, classes[start]))
                start = point
    writer.numbers(
        "COMBINING_CLASS",
        triples,
        "Nonzero Canonical_Combining_Class as `first, last, class` triples.",
    )
    index = []
    data = []
    for point in sorted(set(canonical) | set(compatibility)):
        mapping = canonical.get(point) or compatibility[point]
        index.extend((point, len(data) << 6 | len(mapping) << 1 | (point in compatibility)))
        if len(mapping) > 31:
            fail("decomposition is longer than the index encoding allows")
        data.extend(mapping)
    writer.numbers(
        "DECOMPOSITION_INDEX",
        index,
        "Decomposition mappings as `code point, offset << 6 | length << 1 | compatibility`.",
    )
    writer.numbers("DECOMPOSITION_DATA", data, "Code points of the decomposition mappings.")
    pairs = []
    for point, mapping in canonical.items():
        if len(mapping) == 2 and point not in excluded:
            pairs.append((mapping[0], mapping[1], point))
    writer.numbers(
        "COMPOSITION",
        [value for triple in sorted(pairs) for value in triple],
        "Primary composites as `first, second, composite` triples sorted by the pair.",
    )


def generate(inputs):
    writer = Writer()
    writer.line(f"//! Unicode {VERSION} data for regular expressions and string normalization.")
    writer.line("//!")
    writer.line("//! @generated by tools/unicode/generate.py from the official Unicode data")
    writer.line("//! files pinned in tools/unicode/SHA256SUMS. Do not edit by hand.")
    writer.line("//!")
    writer.line("//! Range tables are flat lists of inclusive `first, last` pairs in ascending")
    writer.line("//! order.")
    writer.line()
    writer.line("/// The Unicode version of every table in this file.")
    writer.line("#[cfg(test)]")
    writer.line(f'pub(in crate::js) const UNICODE_VERSION: &str = "{VERSION}";')
    general_categories(inputs, writer)
    scripts(inputs, writer)
    binary = binary_properties(inputs, writer)
    string_properties(inputs, writer)
    case_tables(inputs, writer)
    normalization_tables(inputs, writer, binary["Full_Composition_Exclusion"])
    return writer.text()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--data", required=True, help="directory holding the files in SHA256SUMS")
    parser.add_argument("--check", action="store_true", help="fail if the checked-in file is stale")
    arguments = parser.parse_args()
    text = generate(Inputs(arguments.data))
    if arguments.check:
        with open(OUTPUT, encoding="utf-8") as handle:
            if handle.read() != text:
                fail(f"{OUTPUT} is out of date; run without --check")
        print("unicode_tables.rs is up to date")
        return
    with open(OUTPUT, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(text)
    print(f"wrote {OUTPUT} ({len(text)} bytes)")


if __name__ == "__main__":
    main()
