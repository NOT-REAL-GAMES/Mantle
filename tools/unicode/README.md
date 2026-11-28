# Unicode tables for the JavaScript VM

`generate.py` builds `crates/rustscript-vm/src/js/unicode_tables.rs` from the
official Unicode 16.0.0 data files. The tables back RegExp property escapes,
case-insensitive matching, `v`-mode properties of strings and
`String.prototype.normalize`. `rustscript-vm` keeps zero dependencies: the
generated file is plain `const` data and is checked in.

## Inputs

Download these four files into one directory, keeping the layout shown:

| Path in the data directory | Source |
| --- | --- |
| `UCD.zip` | `https://www.unicode.org/Public/16.0.0/ucd/UCD.zip` |
| `emoji-16.0/emoji-sequences.txt` | `https://www.unicode.org/Public/emoji/16.0/emoji-sequences.txt` |
| `emoji-16.0/emoji-zwj-sequences.txt` | `https://www.unicode.org/Public/emoji/16.0/emoji-zwj-sequences.txt` |
| `emoji-16.0/emoji-test.txt` | `https://www.unicode.org/Public/emoji/16.0/emoji-test.txt` |

`SHA256SUMS` pins the exact bytes. The generator refuses to run when a file
does not match, and it reads `UCD.zip` in place without unpacking it. The data
files are inputs only: nothing from them is executed. They are covered by the
Unicode License (`https://www.unicode.org/license.txt`) and are not checked in.

## Regenerating

The generator uses only the Python standard library.

```sh
python3 -I tools/unicode/generate.py --data /path/to/unicode-data/16.0.0
python3 -I tools/unicode/generate.py --data /path/to/unicode-data/16.0.0 --check
```

The first command rewrites the table file. The second verifies that the
checked-in file is exactly what the generator produces and changes nothing.
Output is deterministic, so a regeneration with unchanged inputs yields no diff.

Moving to a newer Unicode version means updating `VERSION` and the emoji
directory name in `generate.py`, replacing `SHA256SUMS`, regenerating, and
re-running the tests below. ECMA-262 fixes the list of binary properties and
properties of strings; a new edition may add names to the lists in the script.

## Tests

```sh
cargo test -p rustscript-vm regexp
cargo test -p rustscript-vm unicode_normalize
cargo test -p rustscript-js --test regexp_unicode
```

The full Unicode normalization conformance file is not checked in. Unpack
`NormalizationTest.txt` from `UCD.zip` and run the ignored test against it:

```sh
UNICODE_NORMALIZATION_TEST=/path/to/NormalizationTest.txt \
  cargo test -p rustscript-vm normalization_conformance -- --ignored
```
