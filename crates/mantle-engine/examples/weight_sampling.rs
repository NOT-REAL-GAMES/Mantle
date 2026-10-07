//! Reproducible CPU-only benchmark of the real spatial-weight fixture.
//!
//! Build once, then run the binary so Cargo/build time is excluded:
//!   CARGO_BUILD_JOBS=1 cargo build --release -p mantle-engine --example weight_sampling
//!   target/release/examples/weight_sampling --frames 2400 --warmup 240
//!
//! Run baseline and candidate with the same frame/warmup counts and machine.
//! Compare fixture/coordinate checksums and result_checksum before timings.
//! Layout uses a fixed portable text measurer, not CoreText; this measures the
//! actual Document::sample_font_weights path, excluding shaping/GPU/JSON bridge.

use mantle_engine::Document;
use std::{hint::black_box, time::Instant};

const SOURCE: &str = include_str!("../../../fixtures/browser/weight-stress/index.html");
const VIEWPORT: [f32; 4] = [0.0, 0.0, 800.0, 600.0];
const POINTS: usize = 25;
const HZ: f64 = 240.0;
const HASH_START: u64 = 0xcbf29ce484222325;

fn hash_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn tick_time(tick: usize) -> f64 {
    let time = tick as f64 / HZ;
    // Match the native logical clock at floating-point tick boundaries.
    if time * HZ < tick as f64 {
        time.next_up()
    } else {
        time
    }
}

fn arguments() -> Result<(usize, usize), String> {
    let mut frames = 2400;
    let mut warmup = 240;
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let maximum = match name.as_str() {
            "--frames" => 24_000,
            "--warmup" => 2400,
            _ => {
                return Err("usage: weight_sampling [--frames 1..24000] [--warmup 0..2400]".into());
            }
        };
        let value = args
            .next()
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value <= maximum && (name != "--frames" || *value > 0))
            .ok_or_else(|| format!("invalid value for {name}"))?;
        if name == "--frames" {
            frames = value;
        } else {
            warmup = value;
        }
    }
    Ok((frames, warmup))
}

fn run() -> Result<(), String> {
    let (frames, warmup) = arguments()?;
    let setup_started = Instant::now();
    let mut document = Document::parse("mantle://fixture/weight-stress/index.html", SOURCE)?;
    let scene = document.layout(VIEWPORT[2], VIEWPORT[3], &mut |text, size, _, available| {
        let natural = text.chars().count() as f32 * size * 0.5;
        (
            natural.min(available),
            (natural / available.max(1.0)).ceil().max(1.0) * size * 1.25,
        )
    })?;
    let node = document
        .find("stress")
        .ok_or("fixture is missing #stress")?;
    let item = scene
        .items
        .iter()
        .find(|item| item.id == node && item.kind != "text")
        .ok_or("fixture is missing the stress layout box")?;
    if !item.spatial_weight || !item.animated_weight {
        return Err("fixture no longer has an animated spatial-weight expression".into());
    }
    // Fixed relative sample centers span the unchanged fixture's finalized
    // reference box. These are reproducible cluster-like points, not claimed
    // to be the device font's shaped glyph positions.
    let points: Vec<_> = (0..POINTS)
        .map(|index| {
            [
                item.x + item.width * (index as f32 + 0.5) / POINTS as f32,
                item.y + item.height * 0.5,
            ]
        })
        .collect();
    let mut coordinates_hash = HASH_START;
    for point in &points {
        for axis in point {
            coordinates_hash = hash_bytes(coordinates_hash, &axis.to_bits().to_le_bytes());
        }
    }
    let fixture_hash = hash_bytes(HASH_START, SOURCE.as_bytes());
    let setup_ms = setup_started.elapsed().as_secs_f64() * 1000.0;

    let warmup_started = Instant::now();
    for tick in 0..warmup {
        document.begin_spatial_frame_at(tick_time(tick))?;
        black_box(document.sample_font_weights(node, black_box(&points), VIEWPORT)?);
    }
    let warmup_ms = warmup_started.elapsed().as_secs_f64() * 1000.0;

    let mut samples_ms = Vec::with_capacity(frames);
    let mut checksum = HASH_START;
    let mut reported_effect_ms = 0.0;
    let mut sample_count = 0;
    let mut retained_program_bytes = 0;
    let timed_started = Instant::now();
    for tick in 0..frames {
        if timed_started.elapsed().as_secs() >= 90 {
            return Err("benchmark exceeded its 90-second wall-time bound".into());
        }
        let started = Instant::now();
        document.begin_spatial_frame_at(tick_time(tick))?;
        let values = document.sample_font_weights(node, black_box(&points), VIEWPORT)?;
        samples_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        let statistics = document.spatial_statistics();
        if values.len() != POINTS || statistics.errors != 0 {
            return Err("unexpected sample count or spatial evaluation error".into());
        }
        reported_effect_ms += statistics.elapsed_ms;
        sample_count += statistics.samples;
        retained_program_bytes = statistics.retained_program_bytes;
        for value in values {
            if !(1.0..=1000.0).contains(&value) {
                return Err("benchmark produced an invalid font weight".into());
            }
            checksum = hash_bytes(checksum, &black_box(value).to_bits().to_le_bytes());
        }
    }
    let elapsed_ms = timed_started.elapsed().as_secs_f64() * 1000.0;
    let sample_total_ms: f64 = samples_ms.iter().sum();
    samples_ms.sort_by(f64::total_cmp);
    let percentile =
        |percent: usize| samples_ms[((frames * percent).div_ceil(100) - 1).min(frames - 1)];
    println!(
        concat!(
            "{{\"benchmark\":\"spatial-weight-sampling-v1\",",
            "\"profile\":\"{}\",\"measurement\":\"CPU-only wall time; portable fixed layout\",",
            "\"frames\":{},\"warmup_frames\":{},\"points_per_frame\":{},\"logical_hz\":240,",
            "\"fixture_fnv1a64\":\"{:016x}\",\"coordinates_fnv1a64\":\"{:016x}\",\"result_checksum\":\"{:016x}\",",
            "\"setup_ms\":{:.6},\"warmup_ms\":{:.6},\"elapsed_ms\":{:.6},",
            "\"sample_total_ms\":{:.6},\"sample_mean_ms\":{:.6},\"sample_p50_ms\":{:.6},\"sample_p95_ms\":{:.6},\"sample_max_ms\":{:.6},",
            "\"reported_effect_ms\":{:.6},\"samples\":{},\"retained_program_bytes\":{}}}"
        ),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        frames,
        warmup,
        POINTS,
        fixture_hash,
        coordinates_hash,
        checksum,
        setup_ms,
        warmup_ms,
        elapsed_ms,
        sample_total_ms,
        sample_total_ms / frames as f64,
        percentile(50),
        percentile(95),
        samples_ms[frames - 1],
        reported_effect_ms,
        sample_count,
        retained_program_bytes,
    );
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("weight sampling benchmark failed: {error}");
        std::process::exit(1);
    }
}
