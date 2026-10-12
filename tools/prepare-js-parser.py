#!/usr/bin/env python3
"""Prepare audited Oxc forks from checksum-pinned registry archives.

No registry cache is edited. The generated checkouts stay under ignored vendor/.
The accompanying unified patch is reproducible with --write-patch, and normal
preparation applies that reviewed patch to pristine verified archives.
"""
from pathlib import Path
import argparse, difflib, hashlib, io, json, os, re, shutil, subprocess, tarfile, urllib.request
ROOT = Path(__file__).resolve().parent.parent
VERSION = '0.153.0'
CRATES = {
    'oxc_parser': ('oxc-parser', '71ce9e6d646d84b30f8eb4e1a1b50c69e66f4ef08066c721a3b82a451326bad4'),
    'oxc_allocator': ('oxc-allocator', 'a9222664e7018ba33c0781da9b8b97007afdf86e4702123dde331c0f32168550'),
}
PATCH = ROOT / 'tools/patches/oxc-0.153.0-bounds.patch'
GUARD = ROOT / 'tools/patches/oxc-mantle-guard.rs'
# Exactly eight reviewed, constant-work getters. Hash the complete pristine
# method through its four-space closing brace; refuse a changed body instead
# of silently extending this audit to a new upstream implementation.
EXEMPT_GETTERS = {
    'cursor.rs::cur_start#1': 'ccaa26974c73841eb0815f5dc51d69a911ba7654d82b2322b9406e4ffc43c15d',
    'cursor.rs::end_span#1': '5fbbeb94d5e90091dcce44e3eafea68058499fc2f862ad5b0802ee9a9b933836',
    'cursor.rs::cur_token#1': '7e1622ed247c525a2ae35be3332599c18bb07d9e98dfda76cfcc6e766dcebc07',
    'cursor.rs::cur_kind#1': '2f2c19755138c02ef36c3127cd2eb09085c2855ccd0205ab072470f4f4068d5f',
    'cursor.rs::token_source#1': '8c0e5dd557bc76d89a629fb3e9238741243be89b07f50bc97b3de34fceeb4079',
    'cursor.rs::at#1': 'c4f8d9a49f7654299edd6d85179e23717b0e1df106d243eb866c8bb056d0fae8',
    'lib.rs::allocator#1': '0252bac12478ba692029bbdb82b141b9bece74b2c05c9757068fdcf98e1fe4e9',
    'lib.rs::builder#1': '1a35cdcc0c1100937a288a85e7a985206d42475491f49677c46f5dbb2cab8d00',
}
METERING_POLICY = 'oxc-0.153.0-bigint-normalization-v2'
BIGINT_DEPENDENCY = {
    'name': 'num-bigint', 'version': '0.5.1',
    'checksum': '93e7820bc0a80a0238e650327316f929ba18d5be054b647490a3a6a339f3e7c0',
}
BIGINT_METERING = {
    'hook': 'lexer/number.rs::parse_big_int before separator removal',
    'site': 'js/expression.rs::parse_literal_bigint#1',
    'input': 'n = raw literal bytes excluding final n; separators count as digits',
    'work': '4*n+1; nondecimal adds q=64*(ceil((n-2)*radix_bits/32)+1)^2',
    'temporary_bytes': 'separators: n+size_of(String); nondecimal: 4*n+q+256',
    'radix_bits': {'decimal': 0, 'binary': 1, 'octal': 3, 'hex': 4},
    'accounting': 'checked pre-admission; cumulative existing calls/arena_bytes; no refunds; arena allocations also remain charged',
    'interpretation': 'conservative logical work and temporary-storage allowance, not elapsed time or allocator telemetry',
    'dependency': BIGINT_DEPENDENCY,
}


def archive(name, digest):
    cargo = Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo'))
    cached = list(cargo.glob(f'registry/cache/*/{name}-{VERSION}.crate'))
    data = cached[0].read_bytes() if cached else urllib.request.urlopen(f'https://static.crates.io/crates/{name}/{name}-{VERSION}.crate', timeout=30).read()
    if hashlib.sha256(data).hexdigest() != digest: raise RuntimeError(f'checksum mismatch for {name}')
    return data

def extract(name, destination, data):
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as tar:
        for entry in tar:
            parts = Path(entry.name).parts
            if not entry.isfile() or parts[0] != f'{name}-{VERSION}' or '..' in parts: continue
            path = destination.joinpath(*parts[1:]); path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(tar.extractfile(entry).read())

def replace(path, old, new):
    data = path.read_text()
    if data.count(old) != 1: raise RuntimeError(f'patch anchor mismatch: {path}: {old}')
    path.write_text(data.replace(old, new))

def instrument():
    parser = ROOT / 'vendor/oxc-parser'; allocator = ROOT / 'vendor/oxc-allocator'
    lock_blocks = (ROOT / 'Cargo.lock').read_text().split('[[package]]')
    bigint_blocks = [block for block in lock_blocks if '\nname = "num-bigint"\n' in block]
    if len(bigint_blocks) != 1 or any(
        f'{key} = "{BIGINT_DEPENDENCY[key]}"' not in bigint_blocks[0]
        for key in ('version', 'checksum')
    ): raise RuntimeError('BigInt normalization dependency changed; re-audit the preflight model')
    # Retain IDs for every non-const grammar/helper routine. Only the eight
    # checksum-audited constant getters above omit the guard. Cover grammar,
    # recursive PURE-annotation walks, advancing and reparsing stay guarded.
    # Lexer loops are separately source/token bounded.
    pattern = re.compile(r'(?m)(^[ \t]*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?fn\s+(?!drop\b)\w+\b[^\{;]*\{)')
    sites = []
    guarded_sites = []
    exempt_seen = set()
    for path in sorted((parser / 'src').rglob('*.rs')):
        relative = path.relative_to(parser / 'src')
        if relative.parts[0] not in ('js', 'jsx', 'ts') and str(relative) not in ('lib.rs', 'cursor.rs', 'modifiers.rs'):
            continue
        source = path.read_text()
        occurrences = {}
        def guarded(match):
            name = re.search(r'\bfn\s+(\w+)', match.group(1)).group(1)
            occurrences[name] = occurrences.get(name, 0) + 1
            site = f'{relative.as_posix()}::{name}#{occurrences[name]}'
            site_id = len(sites)
            sites.append(site)
            guarded_sites.append(site not in EXEMPT_GETTERS)
            if site in EXEMPT_GETTERS:
                end = source.index('\n    }', match.end()) + 6
                digest = hashlib.sha256(source[match.start():end].encode()).hexdigest()
                if digest != EXEMPT_GETTERS[site]: raise RuntimeError(f'exempt getter audit mismatch: {site}')
                exempt_seen.add(site)
                return match.group(1)
            return match.group(1) + f'\n        let _mantle_depth = oxc_allocator::mantle_guard::enter({site_id});'
        source, n = pattern.subn(guarded, source)
        if n: path.write_text(source)
    count = len(sites)
    if exempt_seen != set(EXEMPT_GETTERS): raise RuntimeError('missing audited constant getter')
    if not 400 <= count <= 1024: raise RuntimeError(f'parser site table outside reviewed bounds: {count}')
    table_hash = hashlib.sha256(('\n'.join(sites) + '\n').encode()).hexdigest()
    table = f'pub const SITE_TABLE_SHA256: &str = "{table_hash}";\n'
    table += f'pub const SITES: [&str; {count}] = [\n'
    table += ''.join(f'    {json.dumps(site)},\n' for site in sites) + '];\n'
    # Canonical policy bytes include the unchanged site IDs/names, each
    # metering decision, and the audited body fingerprints.
    policy = {'name': METERING_POLICY, 'bigint_normalization': BIGINT_METERING,
        'guard_sha256': hashlib.sha256(GUARD.read_bytes()).hexdigest(), 'sites': [
        {'id': i, 'site': site, 'guarded': guarded_sites[i],
         'exempt_body_sha256': EXEMPT_GETTERS.get(site)} for i, site in enumerate(sites)]}
    policy_hash = hashlib.sha256(json.dumps(policy, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
    table += f'pub const METERING_POLICY: &str = "{METERING_POLICY}";\n'
    table += f'pub const METERING_POLICY_SHA256: &str = "{policy_hash}";\n'
    table += f'pub const SITE_GUARDED: [bool; {count}] = [\n'
    table += ''.join(f'    {str(guarded).lower()},\n' for guarded in guarded_sites) + '];\n'
    (allocator / 'src/mantle_sites.rs').write_text(table)

    bigint_site = sites.index(BIGINT_METERING['site'])
    bigint_header = (
        "pub fn parse_big_int<'a>(\n"
        "    s: &'a str,\n"
        "    kind: Kind,\n"
        "    has_sep: bool,\n"
        "    allocator: &'a Allocator,\n"
        ") -> Str<'a> {\n"
    )
    replace(parser / 'src/lexer/number.rs',
        bigint_header,
        bigint_header +
        '    // Admit conversion work and temporary heap storage before either allocation.\n'
        '    oxc_allocator::mantle_guard::bigint_literal(\n'
        f'        {bigint_site},\n'
        '        s.len(),\n'
        '        match kind {\n'
        '            Kind::Decimal => 0,\n'
        '            Kind::Binary => 1,\n'
        '            Kind::Octal => 3,\n'
        '            Kind::Hex => 4,\n'
        '            _ => unreachable!(),\n'
        '        },\n'
        '        has_sep,\n'
        '    );\n')

    replace(parser / 'src/lexer/mod.rs', 'pub fn next_token(&mut self) -> Token {', 'pub fn next_token(&mut self) -> Token {\n        oxc_allocator::mantle_guard::token(self.offset());')
    replace(parser / 'src/lexer/mod.rs', 'pub fn peek_token(&mut self) -> Token {', 'pub fn peek_token(&mut self) -> Token {\n        oxc_allocator::mantle_guard::lexer_peek();')
    replace(parser / 'src/lexer/mod.rs', 'self.source.set_position(checkpoint.source_position);', 'self.source.set_position(checkpoint.source_position);\n        oxc_allocator::mantle_guard::lexer_rewind(self.offset());')
    replace(allocator / 'src/lib.rs', 'mod allocator;', 'mod allocator;\n#[doc(hidden)]\npub mod mantle_guard;')
    (allocator / 'src/mantle_guard.rs').write_bytes(GUARD.read_bytes())
    replace(allocator / 'src/arena/alloc_impl.rs', 'pub(super) fn try_alloc_layout_fast(&self, layout: Layout) -> Option<NonNull<u8>> {', 'pub(super) fn try_alloc_layout_fast(&self, layout: Layout) -> Option<NonNull<u8>> {\n        crate::mantle_guard::allocation(layout.size().saturating_add(layout.align()));')
    print(f'Retained {count} parser sites, guarded {sum(guarded_sites)}, exempted {len(exempt_seen)} audited getters; BigInt conversion pre-admitted at site {bigint_site}; lexer tokens and ordinary arena hooks unchanged.')

def main():
    args = argparse.ArgumentParser(); args.add_argument('--write-patch', action='store_true'); opts = args.parse_args()
    patch_hash = hashlib.sha256(PATCH.read_bytes()).hexdigest() if PATCH.exists() else ''
    stamp = ROOT / 'vendor/.mantle-oxc-bounds'
    if not opts.write_patch and stamp.exists() and stamp.read_text().strip() == patch_hash and all((ROOT/'vendor'/folder/'src/lib.rs').exists() for folder,_ in CRATES.values()): return
    originals = {}
    for name, (folder, digest) in CRATES.items():
        dest = ROOT/'vendor'/folder
        if dest.exists(): shutil.rmtree(dest)
        extract(name, dest, archive(name,digest))
        for p in dest.rglob('*'):
            if p.is_file(): originals[p.relative_to(ROOT).as_posix()] = p.read_bytes()
    if opts.write_patch:
        instrument(); diff = []
        for folder,_ in CRATES.values():
            for p in sorted((ROOT/'vendor'/folder).rglob('*')):
                if p.is_file():
                    key=p.relative_to(ROOT).as_posix(); old=originals.get(key,b''); new=p.read_bytes()
                    if old!=new:
                        diff.extend(difflib.unified_diff(old.decode().splitlines(keepends=True),new.decode().splitlines(keepends=True),fromfile='a/'+key,tofile='b/'+key))
        PATCH.write_text(''.join(diff)); patch_hash=hashlib.sha256(PATCH.read_bytes()).hexdigest()
    else:
        subprocess.run(['patch','--batch','--forward','-p1','-i',str(PATCH)],cwd=ROOT,check=True,stdout=subprocess.DEVNULL)
    stamp.write_text(patch_hash+'\n')

if __name__ == '__main__': main()
