//! Pinned, source-once modern corpus. All three passes stream a single gzip member;
//! no source runs before full validation and no inflated file is materialized.
use flate2::bufread::GzDecoder;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(super) const COMMIT: &str = "6a73fa8f114611269ce4442e8f19a31239cb3827";
pub(super) const TEST_SHA: &str =
    "ce3630bc2fb8d9fa50a11282760a8a444ef89532daa188777c15124401035b97";
pub(super) const HARNESS_SHA: &str =
    "0df9cdc58ec82f1d4d5d4aff5b608fbc0c592146537e8713d8379fca7ac20e14";
pub(super) const SPEC_SHA: &str =
    "6a28f9423133ed7b7c59a40baf620c2740f12f0bc9c251042f2a85b9cc5ed713";
pub(super) const POLICY: &str = "es2025-frozen-edition16-v1";
pub(super) const POLICY_SHA: &str =
    "ba5373cf9ab3ca26a5d560bfb25796a4dff957c76f7b10bd297e0936c68e31d2";
pub(super) const HEADER_SHA: &str =
    "0728a033b0e806e4b2fdbd3e509cc863e23e98784354c6d622796f62b1ddbd11";
pub(super) const BODY_SHA: &str =
    "44305eb0831db37ab10e98ffef13d76dc7a84f6babacb9fe51317812ff6a3881";
pub(super) const TOTAL: usize = 80_410;
pub(super) const SOURCES: usize = 42_126;
pub(super) const RESOURCES: usize = 242;
pub(super) const MAX_COMPRESSED: u64 = 16 * 1024 * 1024;
pub(super) const MAX_DECODED: u64 = 128 * 1024 * 1024;
pub(super) const MAX_LINE: usize = 2 * 1024 * 1024;
pub(super) const MAX_SOURCE_BUFFERS: usize = 16 * 1024 * 1024;
const BUFFER: usize = 32768;
// Input/output buffers plus a conservative allowance for the DEFLATE window
// and decoder state; these diagnostic buffers are separate from guest heap.
const STREAM_BYTES: usize = BUFFER * 4;
const FORMAT: &str = "mantle-test262-es2025-sources-v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Variant {
    Sloppy,
    Strict,
    Raw,
    Module,
}
impl Variant {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Sloppy => "sloppy",
            Self::Strict => "strict",
            Self::Raw => "raw",
            Self::Module => "module",
        }
    }
}

struct Pins {
    header_sha: String,
    body_sha: String,
    harness_sha: String,
    decoded_bytes: u64,
    sources: usize,
    variants: usize,
    resources: usize,
}
impl Pins {
    fn pinned() -> Self {
        Self {
            header_sha: HEADER_SHA.into(),
            body_sha: BODY_SHA.into(),
            harness_sha: HARNESS_SHA.into(),
            decoded_bytes: 110_140_397,
            sources: SOURCES,
            variants: TOTAL,
            resources: RESOURCES,
        }
    }
}

struct Limited<R> {
    inner: R,
    bytes: u64,
    limit: u64,
}
impl<R: Read> Read for Limited<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let length = output
            .len()
            .min(self.limit.saturating_sub(self.bytes).saturating_add(1) as usize);
        let n = self.inner.read(&mut output[..length])?;
        self.bytes = self.bytes.saturating_add(n as u64);
        if self.bytes > self.limit {
            return Err(io::Error::other(
                "Test262 package stream byte limit exceeded",
            ));
        }
        Ok(n)
    }
}
type Decoder = BufReader<Limited<GzDecoder<BufReader<Limited<File>>>>>;

fn decoder(mut file: File) -> Result<Decoder, String> {
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_COMPRESSED {
        return Err("Test262 compressed package exceeds 16 MiB".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut header = [0; 10];
    file.read_exact(&mut header)
        .map_err(|e| format!("Invalid gzip header: {e}"))?;
    // The deterministic package has no optional header fields. Refuse names,
    // comments and extras before a decoder could allocate unbounded headers.
    if header[..4] != [0x1f, 0x8b, 8, 0] {
        return Err("Test262 package requires a gzip member without optional header fields".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let input = BufReader::with_capacity(
        BUFFER,
        Limited {
            inner: file,
            bytes: 0,
            limit: MAX_COMPRESSED,
        },
    );
    Ok(BufReader::with_capacity(
        BUFFER,
        Limited {
            inner: GzDecoder::new(input),
            bytes: 0,
            limit: MAX_DECODED,
        },
    ))
}
fn finish_decoder(mut reader: Decoder, expected_bytes: u64) -> Result<File, String> {
    if !reader.fill_buf().map_err(|e| e.to_string())?.is_empty() {
        return Err("Test262 package has unread decoded bytes".into());
    }
    let decoded = reader.into_inner();
    if decoded.bytes != expected_bytes {
        return Err("Test262 decoded package length changed".into());
    }
    // GzDecoder checks CRC and ISIZE before reporting EOF, but deliberately
    // stops after one member. Inspect its still-buffered input to reject both
    // appended members and arbitrary trailing data.
    let mut input = decoded.inner.into_inner();
    if !input.fill_buf().map_err(|e| e.to_string())?.is_empty() {
        return Err("Test262 gzip has trailing data or extra members".into());
    }
    Ok(input.into_inner().inner)
}
fn line(
    reader: &mut Decoder,
    allowed: &mut impl FnMut() -> bool,
) -> Result<Option<Vec<u8>>, String> {
    let mut output = Vec::new();
    loop {
        if !allowed() {
            return Err("Run cancelled while reading Test262 package".into());
        }
        let bytes = reader
            .fill_buf()
            .map_err(|e| format!("Invalid Test262 gzip: {e}"))?;
        if bytes.is_empty() {
            return if output.is_empty() {
                Ok(None)
            } else {
                Err("Test262 package line is incomplete".into())
            };
        }
        let newline = bytes.iter().position(|b| *b == b'\n');
        let count = newline.map_or(bytes.len(), |n| n + 1);
        if output.len().saturating_add(count) > MAX_LINE {
            return Err("Test262 package line is too large".into());
        }
        output
            .try_reserve_exact(count)
            .map_err(|_| "Cannot allocate bounded Test262 line")?;
        output.extend_from_slice(&bytes[..count]);
        reader.consume(count);
        if newline.is_some() {
            return Ok(Some(output));
        }
    }
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("Invalid Test262 package JSON: {e}"))
}
fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value[name]
        .as_str()
        .ok_or_else(|| format!("Test262 {name} must be a string"))
}
fn strings(value: &Value, name: &str) -> Result<Vec<String>, String> {
    let Some(value) = value.get(name) else {
        return Ok(vec![]);
    };
    let values = value
        .as_array()
        .filter(|a| a.len() <= 128)
        .ok_or_else(|| format!("Invalid Test262 {name} list"))?;
    values
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid Test262 {name} entry"))
        })
        .collect()
}
fn relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && !path.contains(['\\', '\0'])
        && path
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..")
}
/// Conservative host-side JSON ownership estimate, separate from guest heap.
pub(super) fn json_bytes(value: &Value) -> usize {
    match value {
        Value::String(s) => 32 + s.capacity(),
        Value::Array(a) => {
            32 + a.capacity() * std::mem::size_of::<Value>()
                + a.iter().map(json_bytes).sum::<usize>()
        }
        Value::Object(o) => {
            32 + o
                .iter()
                .map(|(k, v)| 256 + k.capacity() + json_bytes(v))
                .sum::<usize>()
        }
        _ => 32,
    }
}

pub(super) struct Header {
    harness: BTreeMap<String, Value>,
    bytes: usize,
}
impl Header {
    fn read(bytes: &[u8], pins: &Pins) -> Result<Self, String> {
        if digest(bytes) != pins.header_sha {
            return Err("Test262 package header checksum mismatch".into());
        }
        let header = parse(bytes)?;
        if header["format"] != FORMAT
            || header["commit"] != COMMIT
            || header["testTreeSHA256"] != TEST_SHA
            || header["harnessTreeSHA256"] != pins.harness_sha
            || header["specificationSHA256"] != SPEC_SHA
            || header["scope"] != "es2025"
            || header["scopePolicy"] != POLICY
            || header["scopePolicySHA256"] != POLICY_SHA
            || header["bodySHA256"] != pins.body_sha
            || header["testSources"] != pins.sources
            || header["variants"] != pins.variants
            || header["resources"] != pins.resources
            || header["strictPrefix"] != "\"use strict\";\n"
        {
            return Err("Test262 package provenance does not match pinned ES2025".into());
        }
        let entries = header["harness"]
            .as_array()
            .filter(|a| a.len() <= 64)
            .ok_or("Invalid Test262 harness inventory")?;
        let mut harness: BTreeMap<String, Value> = BTreeMap::new();
        let mut tree = Sha256::new();
        let mut previous = "";
        for entry in entries {
            let path = text(entry, "path")?;
            let source = text(entry, "source")?;
            let sha = text(entry, "sourceSHA256")?;
            if !relative(path)
                || path <= previous
                || source.len() > 1024 * 1024
                || digest(source.as_bytes()) != sha
            {
                return Err("Invalid Test262 harness source identity/order".into());
            }
            tree.update(format!("harness/{path}\0{sha}\n"));
            harness.insert(
                path.into(),
                json!({"url":format!("test262://{COMMIT}/harness/{path}"),"source":source}),
            );
            previous = path;
        }
        if format!("{:x}", tree.finalize()) != pins.harness_sha {
            return Err("Test262 harness tree checksum mismatch".into());
        }
        let retained = harness
            .iter()
            .map(|(k, v)| 256 + k.capacity() + json_bytes(v))
            .sum();
        Ok(Self {
            harness,
            bytes: retained,
        })
    }
}
pub(super) struct TestRecord {
    value: Value,
    pub(super) variants: Vec<Variant>,
    harness: Vec<String>,
    pub(super) bytes: usize,
}
impl TestRecord {
    pub(super) fn path(&self) -> &str {
        self.value["path"].as_str().expect("validated path")
    }
    pub(super) fn source_sha(&self) -> &str {
        self.value["sourceSHA256"].as_str().expect("validated hash")
    }
    pub(super) fn metadata(&self) -> &Value {
        &self.value["metadata"]
    }
    pub(super) fn request(&self, variant: Variant, header: &Header) -> Result<Value, String> {
        let harness = self
            .harness
            .iter()
            .map(|name| {
                header
                    .harness
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("Missing pinned harness {name}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(
            json!({"url":format!("test262://{COMMIT}/{}",self.path()),"source":self.value["source"],"variant":variant.name(),"metadata":self.metadata(),"harness":harness}),
        )
    }
}
fn test_record(value: Value, header: &Header) -> Result<TestRecord, String> {
    let path = text(&value, "path")?;
    let source = text(&value, "source")?;
    let sha = text(&value, "sourceSHA256")?;
    if value["kind"] != "test"
        || value["scope"] != "es2025"
        || !relative(path)
        || !path.starts_with("test/")
        || source.len() > 1024 * 1024
        || digest(source.as_bytes()) != sha
    {
        return Err("Invalid Test262 test source identity".into());
    }
    let metadata = value
        .get("metadata")
        .filter(|m| m.is_object())
        .ok_or("Missing Test262 metadata")?;
    if metadata.to_string().len() > 64 * 1024 {
        return Err("Test262 metadata exceeds byte limit".into());
    }
    let flags = strings(metadata, "flags")?;
    let includes = strings(metadata, "includes")?;
    strings(metadata, "features")?;
    let has = |name: &str| flags.iter().any(|f| f == name);
    let known = [
        "onlyStrict",
        "noStrict",
        "module",
        "raw",
        "async",
        "CanBlockIsFalse",
        "CanBlockIsTrue",
        "non-deterministic",
        "generated",
    ];
    if flags.iter().any(|f| !known.contains(&f.as_str()))
        || flags.iter().collect::<BTreeSet<_>>().len() != flags.len()
        || has("onlyStrict") && has("noStrict")
        || (has("onlyStrict") || has("noStrict")) && (has("module") || has("raw"))
        || has("CanBlockIsTrue") && has("CanBlockIsFalse")
        || has("raw") && !includes.is_empty()
        || includes.iter().any(|s| !relative(s) || !s.ends_with(".js"))
    {
        return Err("Invalid Test262 interpretation flags/includes".into());
    }
    if let Some(negative) = metadata.get("negative") {
        let object = negative
            .as_object()
            .ok_or("Invalid Test262 negative metadata")?;
        let phase = text(negative, "phase")?;
        let kind = text(negative, "type")?;
        if object.len() != 2
            || !["parse", "resolution", "runtime"].contains(&phase)
            || ![
                "Error",
                "EvalError",
                "RangeError",
                "ReferenceError",
                "SyntaxError",
                "TypeError",
                "URIError",
                "AggregateError",
                "SuppressedError",
                "Test262Error",
            ]
            .contains(&kind)
            || phase == "resolution" && !has("module")
        {
            return Err("Invalid Test262 negative phase/type".into());
        }
    }
    let variants = if has("module") {
        vec![Variant::Module]
    } else if has("raw") {
        vec![Variant::Raw]
    } else if has("onlyStrict") {
        vec![Variant::Strict]
    } else if has("noStrict") {
        vec![Variant::Sloppy]
    } else {
        vec![Variant::Sloppy, Variant::Strict]
    };
    if value["variants"] != json!(variants.iter().map(|v| v.name()).collect::<Vec<_>>()) {
        return Err("Test262 variant plan disagrees with metadata".into());
    }
    let mut harness = vec![];
    if !has("raw") {
        harness.extend(["assert.js".to_owned(), "sta.js".to_owned()]);
        if has("async") {
            harness.push("doneprintHandle.js".into());
        }
        harness.extend(includes);
    }
    let can_block = if has("CanBlockIsTrue") {
        json!(true)
    } else if has("CanBlockIsFalse") {
        json!(false)
    } else {
        Value::Null
    };
    if value["harness"] != json!(harness)
        || value["async"] != has("async")
        || value["canBlock"] != can_block
        || harness.len() > 64
        || harness.iter().any(|n| !header.harness.contains_key(n))
    {
        return Err("Test262 harness/async/agent plan disagrees with metadata".into());
    }
    let bytes = json_bytes(&value)
        + harness.iter().map(|s| 32 + s.capacity()).sum::<usize>()
        + variants.capacity() * std::mem::size_of::<Variant>();
    if bytes > MAX_SOURCE_BUFFERS / 2 {
        return Err("Test262 source record exceeds diagnostic buffer budget".into());
    }
    Ok(TestRecord {
        value,
        variants,
        harness,
        bytes,
    })
}
fn resource(value: &Value) -> Result<(), String> {
    let path = text(value, "path")?;
    let source = text(value, "source")?;
    let length = value["bytes"]
        .as_u64()
        .filter(|n| *n <= 1024 * 1024)
        .ok_or("Invalid Test262 resource length")?;
    if value["kind"] != "resource"
        || value["encoding"] != "base64"
        || !relative(path)
        || !path.starts_with("test/")
        || !source.len().is_multiple_of(4)
    {
        return Err("Invalid Test262 resource metadata".into());
    }
    let digit = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut hash = Sha256::new();
    let mut count = 0;
    for (i, group) in source.as_bytes().as_chunks::<4>().0.iter().enumerate() {
        let a = digit(group[0]).ok_or("Invalid resource base64")?;
        let b = digit(group[1]).ok_or("Invalid resource base64")?;
        let c = if group[2] == b'=' {
            0
        } else {
            digit(group[2]).ok_or("Invalid resource base64")?
        };
        let d = if group[3] == b'=' {
            0
        } else {
            digit(group[3]).ok_or("Invalid resource base64")?
        };
        let n = if group[2] == b'=' {
            if group[3] != b'=' || b & 15 != 0 {
                return Err("Noncanonical resource base64".into());
            }
            1
        } else if group[3] == b'=' {
            if c & 3 != 0 {
                return Err("Noncanonical resource base64".into());
            }
            2
        } else {
            3
        };
        if n < 3 && (i + 1) * 4 != source.len() {
            return Err("Resource base64 has interior padding".into());
        }
        hash.update(&[(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d][..n]);
        count += n as u64;
    }
    if count != length || format!("{:x}", hash.finalize()) != text(value, "sourceSHA256")? {
        return Err("Test262 resource byte/hash mismatch".into());
    }
    Ok(())
}

pub(super) struct Package {
    reader: Option<Decoder>,
    pub(super) header: Header,
    pins: Pins,
    records: Vec<[u8; 32]>,
    next: usize,
    body: Sha256,
    pub(super) peak_buffers: usize,
}
impl Package {
    pub(super) fn open(path: &Path, allowed: &mut impl FnMut() -> bool) -> Result<Self, String> {
        Self::open_with_pins(path, allowed, Pins::pinned())
    }
    fn open_with_pins(
        path: &Path,
        allowed: &mut impl FnMut() -> bool,
        pins: Pins,
    ) -> Result<Self, String> {
        if !allowed() {
            return Err("Run cancelled before Test262 validation".into());
        }
        let file = File::open(path).map_err(|e| format!("Test262 package unavailable: {e}"))?;
        let mut reader = decoder(file)?;
        let raw = line(&mut reader, allowed)?.ok_or("Empty Test262 package")?;
        let header = Header::read(&raw, &pins)?;
        if pins.sources > SOURCES
            || pins.variants > TOTAL
            || pins.resources > RESOURCES
            || pins.decoded_bytes > MAX_DECODED
        {
            return Err("Test262 pinned inventory exceeds package bounds".into());
        }
        let mut records = Vec::new();
        records
            .try_reserve_exact(pins.sources + pins.resources)
            .map_err(|_| "Cannot allocate Test262 package index")?;
        let base = header.bytes + records.capacity() * 32 + STREAM_BYTES;
        let mut peak = base + raw.capacity() * 3;
        drop(raw);
        // Authenticate the entire body without parsing untrusted JSON. A wide
        // object/array can amplify a short JSON line into much larger storage.
        // Only pinned record bytes may reach serde_json after this first pass.
        let mut body = Sha256::new();
        for _ in 0..pins.sources + pins.resources {
            let raw = line(&mut reader, allowed)?
                .ok_or("Test262 package ended before expected records")?;
            peak = peak.max(base + raw.capacity());
            body.update(&raw);
            records.push(Sha256::digest(&raw).into());
        }
        if line(&mut reader, allowed)?.is_some() {
            return Err("Test262 package has extra records".into());
        }
        if format!("{:x}", body.finalize()) != pins.body_sha {
            return Err("Test262 package body checksum mismatch".into());
        }
        let file = finish_decoder(reader, pins.decoded_bytes)?;
        let mut reader = decoder(file)?;
        let raw = line(&mut reader, allowed)?.ok_or("Test262 header disappeared")?;
        if digest(&raw) != pins.header_sha {
            return Err("Test262 header changed between passes".into());
        }
        drop(raw);
        let mut body = Sha256::new();
        let mut previous = String::new();
        let mut variants = 0;
        for (index, expected) in records.iter().enumerate() {
            let raw =
                line(&mut reader, allowed)?.ok_or("Test262 package changed or ended early")?;
            if expected != &<[u8; 32]>::from(Sha256::digest(&raw)) {
                return Err("Test262 record changed after full package authentication".into());
            }
            body.update(&raw);
            let value = parse(&raw)?;
            peak = peak.max(base + raw.capacity() + json_bytes(&value) * 2);
            let path = text(&value, "path")?.to_owned();
            if index == pins.sources {
                previous.clear();
            }
            if path <= previous {
                return Err("Test262 record paths are not unique and sorted".into());
            }
            previous = path;
            if index < pins.sources {
                let case = test_record(value, &header)?;
                variants += case.variants.len();
            } else {
                resource(&value)?;
            }
            if peak > MAX_SOURCE_BUFFERS {
                return Err("Test262 source buffers exceed 16 MiB diagnostic limit".into());
            }
        }
        if variants != pins.variants {
            return Err("Test262 variant count mismatch".into());
        }
        if line(&mut reader, allowed)?.is_some() {
            return Err("Test262 package has extra records after validation".into());
        }
        if format!("{:x}", body.finalize()) != pins.body_sha {
            return Err("Test262 validation-pass body checksum mismatch".into());
        }
        let file = finish_decoder(reader, pins.decoded_bytes)?;
        let mut reader = decoder(file)?;
        let raw = line(&mut reader, allowed)?.ok_or("Test262 header disappeared")?;
        if digest(&raw) != pins.header_sha {
            return Err("Test262 header changed between passes".into());
        }
        Ok(Self {
            reader: Some(reader),
            header,
            pins,
            records,
            next: 0,
            body: Sha256::new(),
            peak_buffers: peak,
        })
    }
    pub(super) fn retained_bytes(&self) -> usize {
        self.header.bytes + self.records.capacity() * 32 + STREAM_BYTES
    }
    pub(super) fn next_test(
        &mut self,
        allowed: &mut impl FnMut() -> bool,
    ) -> Result<Option<TestRecord>, String> {
        if self.next == self.pins.sources {
            return Ok(None);
        }
        let raw = self.next_record(allowed)?;
        let case = test_record(parse(&raw)?, &self.header)?;
        self.peak_buffers = self
            .peak_buffers
            .max(self.retained_bytes() + raw.capacity() + case.bytes * 2);
        Ok(Some(case))
    }
    fn next_record(&mut self, allowed: &mut impl FnMut() -> bool) -> Result<Vec<u8>, String> {
        let raw = line(
            self.reader
                .as_mut()
                .ok_or("Test262 reader already finished")?,
            allowed,
        )?
        .ok_or("Test262 package changed or ended early")?;
        if self.records.get(self.next) != Some(&<[u8; 32]>::from(Sha256::digest(&raw))) {
            return Err("Test262 record changed after full package validation".into());
        }
        self.next += 1;
        self.body.update(&raw);
        Ok(raw)
    }
    pub(super) fn finish(&mut self, allowed: &mut impl FnMut() -> bool) -> Result<(), String> {
        if self.next != self.pins.sources {
            return Err("Test262 test source count incomplete".into());
        }
        for _ in 0..self.pins.resources {
            let raw = self.next_record(allowed)?;
            resource(&parse(&raw)?)?;
        }
        let mut reader = self
            .reader
            .take()
            .ok_or("Test262 reader already finished")?;
        if line(&mut reader, allowed)?.is_some() {
            return Err("Test262 package has extra records on execution pass".into());
        }
        if format!("{:x}", self.body.clone().finalize()) != self.pins.body_sha {
            return Err("Test262 execution-pass body checksum mismatch".into());
        }
        finish_decoder(reader, self.pins.decoded_bytes)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Fixture {
        directory: PathBuf,
        records: Vec<Value>,
    }
    impl Fixture {
        fn new() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "mantle-modern-package-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let source =
                "if(typeof prior!=='undefined')throw new Error('realm leaked');var prior=1;\r\n";
            let raw = "#!/test262\r\nexport {\n";
            Self {
                directory,
                records: vec![
                    json!({"kind":"test","path":"test/a.js","source":source,"sourceSHA256":digest(source.as_bytes()),"metadata":{},"variants":["sloppy","strict"],"harness":["assert.js","sta.js"],"async":false,"canBlock":null,"scope":"es2025"}),
                    json!({"kind":"test","path":"test/b.js","source":raw,"sourceSHA256":digest(raw.as_bytes()),"metadata":{"flags":["module","raw"],"negative":{"phase":"parse","type":"SyntaxError"}},"variants":["module"],"harness":[],"async":false,"canBlock":null,"scope":"es2025"}),
                    json!({"kind":"resource","path":"test/a_FIXTURE.js","encoding":"base64","source":"AP9h","bytes":3,"sourceSHA256":digest(&[0,255,97])}),
                ],
            }
        }
        fn path(&self) -> PathBuf {
            self.directory.join("test262.jsonl.gz")
        }
        fn bytes(&self) -> (Vec<u8>, Pins) {
            let harness = vec![
                json!({"path":"assert.js","source":"function assert(v){if(!v)throw new Error('assert');}","sourceSHA256":digest(b"function assert(v){if(!v)throw new Error('assert');}")}),
                json!({"path":"sta.js","source":"function Test262Error(){}","sourceSHA256":digest(b"function Test262Error(){}")}),
            ];
            let mut tree = Sha256::new();
            for h in &harness {
                tree.update(format!(
                    "harness/{}\0{}\n",
                    h["path"].as_str().unwrap(),
                    h["sourceSHA256"].as_str().unwrap()
                ));
            }
            let harness_sha = format!("{:x}", tree.finalize());
            let body = self
                .records
                .iter()
                .map(|r| format!("{r}\n"))
                .collect::<String>();
            let body_sha = digest(body.as_bytes());
            let header = json!({"format":FORMAT,"commit":COMMIT,"testTreeSHA256":TEST_SHA,"harnessTreeSHA256":harness_sha,"specificationSHA256":SPEC_SHA,
                "scope":"es2025","scopePolicy":POLICY,"scopePolicySHA256":POLICY_SHA,"bodySHA256":body_sha,"testSources":2,"variants":3,"resources":1,"strictPrefix":"\"use strict\";\n","harness":harness});
            let header = format!("{header}\n");
            let plain = format!("{header}{body}").into_bytes();
            let pins = Pins {
                header_sha: digest(header.as_bytes()),
                body_sha,
                harness_sha,
                decoded_bytes: plain.len() as u64,
                sources: 2,
                variants: 3,
                resources: 1,
            };
            (plain, pins)
        }
        fn write(&self) -> Pins {
            let (bytes, pins) = self.bytes();
            std::fs::write(self.path(), gzip(&bytes)).unwrap();
            pins
        }
        fn open(&self, pins: Pins) -> Result<Package, String> {
            Package::open_with_pins(&self.path(), &mut || true, pins)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }
    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::none());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn authenticated_package_preserves_raw_sources_and_runs_each_variant_in_a_fresh_realm() {
        use rustscript_js::test262_modern::{ModernTest262Runner, classify_result};
        let fixture = Fixture::new();
        let mut package = fixture.open(fixture.write()).unwrap();
        let mut count = 0;
        while let Some(case) = package.next_test(&mut || true).unwrap() {
            for variant in &case.variants {
                let request = case.request(*variant, &package.header).unwrap();
                assert_eq!(
                    request["source"],
                    fixture.records[usize::from(count >= 2)]["source"]
                );
                assert!(
                    !request["source"]
                        .as_str()
                        .unwrap()
                        .starts_with("\"use strict\"")
                );
                if *variant == Variant::Module {
                    assert!(request["harness"].as_array().unwrap().is_empty());
                }
                let mut runner =
                    ModernTest262Runner::start(request.to_string().as_bytes()).unwrap();
                let mut evidence = None;
                for _ in 0..100 {
                    if let Some(result) = runner.step() {
                        evidence = Some(result);
                        break;
                    }
                }
                let evidence = evidence.expect("tiny variant terminates");
                assert_eq!(
                    classify_result(case.metadata(), &evidence)["category"],
                    "pass",
                    "{evidence}"
                );
                count += 1;
            }
        }
        package.finish(&mut || true).unwrap();
        assert_eq!(count, 3);
        assert_eq!(package.next, 3);
        assert!(package.peak_buffers < MAX_SOURCE_BUFFERS);
    }

    #[test]
    fn gzip_crc_truncation_trailing_and_multiple_members_are_rejected_before_execution() {
        for modification in 0..4 {
            let fixture = Fixture::new();
            let (plain, pins) = fixture.bytes();
            let mut bytes = gzip(&plain);
            match modification {
                0 => {
                    let n = bytes.len();
                    bytes[n - 8] ^= 1;
                }
                1 => {
                    bytes.truncate(bytes.len() - 4);
                }
                2 => bytes.push(0),
                _ => bytes.extend(gzip(b"extra")),
            }
            std::fs::write(fixture.path(), bytes).unwrap();
            assert!(fixture.open(pins).is_err(), "mutation {modification}");
        }
    }

    #[test]
    fn header_body_pin_and_source_metadata_plans_are_independently_checked() {
        let fixture = Fixture::new();
        let mut pins = fixture.write();
        pins.header_sha = "0".repeat(64);
        assert!(
            fixture
                .open(pins)
                .err()
                .unwrap()
                .contains("header checksum")
        );
        let mut pins = fixture.write();
        pins.body_sha = "0".repeat(64);
        assert!(fixture.open(pins).err().unwrap().contains("provenance"));
        for modification in 0..7 {
            let mut fixture = Fixture::new();
            match modification {
                0 => fixture.records[0]["source"] = json!("changed"),
                1 => fixture.records[0]["variants"] = json!(["strict", "sloppy"]),
                2 => fixture.records[0]["harness"] = json!(["sta.js", "assert.js"]),
                3 => fixture.records[0]["async"] = json!(true),
                4 => fixture.records[0]["canBlock"] = json!(true),
                5 => {
                    fixture.records[0]["metadata"]["negative"] =
                        json!({"phase":"runtime","type":"PretendError"})
                }
                _ => fixture.records[1]["path"] = json!("test/a.js"),
            }
            let pins = fixture.write();
            assert!(fixture.open(pins).is_err(), "mutation {modification}");
        }
    }

    #[test]
    fn resource_bytes_and_counts_are_verified_but_not_executed_as_variants() {
        for modification in 0..6 {
            let mut fixture = Fixture::new();
            match modification {
                0 => fixture.records[2]["source"] = json!("AP9!"),
                1 => fixture.records[2]["source"] = json!("AP=="),
                2 => fixture.records[2]["bytes"] = json!(4),
                3 => fixture.records[2]["sourceSHA256"] = json!("0".repeat(64)),
                4 => {
                    fixture.records.pop();
                }
                _ => {
                    fixture.records.push(fixture.records[2].clone());
                }
            }
            let pins = fixture.write();
            assert!(fixture.open(pins).is_err(), "mutation {modification}");
        }
    }

    #[test]
    fn bounded_decompression_rejects_inflation_and_overlong_lines() {
        let fixture = Fixture::new();
        std::fs::write(fixture.path(), gzip(&vec![b' '; MAX_LINE + 1])).unwrap();
        let mut reader = decoder(File::open(fixture.path()).unwrap()).unwrap();
        assert!(
            line(&mut reader, &mut || true)
                .err()
                .unwrap()
                .contains("too large")
        );
        let mut reader = decoder(File::open(fixture.path()).unwrap()).unwrap();
        reader.get_mut().limit = 128;
        assert!(
            line(&mut reader, &mut || true)
                .err()
                .unwrap()
                .contains("stream byte limit")
        );
        std::fs::write(fixture.path(), gzip(b"{}")).unwrap();
        let mut reader = decoder(File::open(fixture.path()).unwrap()).unwrap();
        assert!(
            line(&mut reader, &mut || true)
                .err()
                .unwrap()
                .contains("incomplete")
        );
    }

    #[test]
    fn execution_pass_keeps_the_validated_open_file_and_rechecks_each_record() {
        let fixture = Fixture::new();
        let mut package = fixture.open(fixture.write()).unwrap();
        std::fs::rename(fixture.path(), fixture.directory.join("old.gz")).unwrap();
        std::fs::write(fixture.path(), b"replacement path").unwrap();
        while package.next_test(&mut || true).unwrap().is_some() {}
        package.finish(&mut || true).unwrap();

        let mut fixture = Fixture::new();
        let prefix = format!("//{}\n", "x".repeat(80 * 1024));
        fixture.records[0]["source"] = json!(prefix);
        fixture.records[0]["sourceSHA256"] = json!(digest(prefix.as_bytes()));
        let mut package = fixture.open(fixture.write()).unwrap();
        let replacement = "export {changed";
        fixture.records[1]["source"] = json!(replacement);
        fixture.records[1]["sourceSHA256"] = json!(digest(replacement.as_bytes()));
        // Same inode, changed future record. The decoder already buffered only
        // a bounded prefix; the record index rejects newly read changed bytes.
        fixture.write();
        package.next_test(&mut || true).unwrap().unwrap();
        assert!(
            package
                .next_test(&mut || true)
                .err()
                .unwrap()
                .contains("changed after full package validation")
        );
    }

    #[test]
    fn body_authentication_precedes_parsing_untrusted_json() {
        let fixture = Fixture::new();
        let (plain, pins) = fixture.bytes();
        let mut lines = plain.split_inclusive(|b| *b == b'\n');
        let header = lines.next().unwrap();
        let _ = lines.next();
        let mut changed = header.to_vec();
        // Invalid/wide JSON must be rejected by authentication, never passed
        // to the allocation-producing JSON parser before the body is trusted.
        changed.extend_from_slice(b"[not json\n");
        for line in lines {
            changed.extend_from_slice(line);
        }
        std::fs::write(fixture.path(), gzip(&changed)).unwrap();
        assert!(fixture.open(pins).err().unwrap().contains("body checksum"));
    }

    #[test]
    fn completion_requires_all_resources_and_gzip_eof_after_last_variant() {
        let fixture = Fixture::new();
        let mut package = fixture.open(fixture.write()).unwrap();
        assert!(
            package
                .finish(&mut || true)
                .err()
                .unwrap()
                .contains("source count incomplete")
        );
        while package.next_test(&mut || true).unwrap().is_some() {}
        // Corrupt the pinned resource identity after all case records; finish
        // must still refuse complete even though the variant loop is exhausted.
        package.records[2][0] ^= 1;
        assert!(
            package
                .finish(&mut || true)
                .err()
                .unwrap()
                .contains("changed after full package validation")
        );

        let mut package = fixture.open(fixture.write()).unwrap();
        while package.next_test(&mut || true).unwrap().is_some() {}
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(fixture.path())
            .unwrap();
        file.write_all(b"late trailer").unwrap();
        assert!(
            package
                .finish(&mut || true)
                .err()
                .unwrap()
                .contains("trailing data")
        );
    }

    #[test]
    #[ignore = "requires the prepared pinned artifacts/test262-es2025/package corpus"]
    fn actual_pinned_es2025_package_validates_all_sources_resources_and_eof() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../artifacts/test262-es2025/package/test262.jsonl.gz");
        let mut package = Package::open(&path, &mut || true).unwrap();
        let mut sources = 0;
        let mut variants = 0;
        while let Some(case) = package.next_test(&mut || true).unwrap() {
            sources += 1;
            variants += case.variants.len();
        }
        package.finish(&mut || true).unwrap();
        assert_eq!((sources, variants), (SOURCES, TOTAL));
        assert_eq!(package.next, SOURCES + RESOURCES);
        assert!(package.peak_buffers <= MAX_SOURCE_BUFFERS);
    }

    #[test]
    fn cancellation_and_background_pause_apply_during_package_validation() {
        use super::super::Session;
        use std::time::Duration;
        let fixture = Fixture::new();
        let pins = fixture.write();
        let mut calls = 0;
        let error = Package::open_with_pins(
            &fixture.path(),
            &mut || {
                calls += 1;
                calls < 4
            },
            pins,
        )
        .err()
        .unwrap();
        assert!(error.contains("cancelled"));
        assert_eq!(calls, 4);

        let session = Session::new();
        let control = session.control.clone();
        let path = fixture.path();
        let pins = fixture.write();
        let (entered, waiting) = std::sync::mpsc::channel();
        let (done, result) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut calls = 0;
            let outcome = Package::open_with_pins(
                &path,
                &mut || {
                    calls += 1;
                    if calls == 3 {
                        control.active.store(false, Ordering::Release);
                        entered.send(()).unwrap();
                    }
                    control.allowed()
                },
                pins,
            );
            done.send(outcome.err()).unwrap();
        });
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(result.recv_timeout(Duration::from_millis(20)).is_err());
        session.stop();
        assert!(
            result
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap()
                .contains("cancelled")
        );
        worker.join().unwrap();
    }
}
