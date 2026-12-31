//! Hardware detection, RAM tier selection, and post-download TPS gating.

use std::hint::black_box;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

use crate::config::{AsrSize, ModelTier};

/// Decimal/SI gigabyte (`1_000_000_000` bytes), matching the user-facing RAM tier ranges:
/// - `< 6.0 GB` total or `< 3.0 GB` available -> cloud recommended (`None`, `Tiny`, `true`)
/// - `6.0..10.0 GB` total -> Tier 1 (`Some(Tier1)`, `Tiny`, `false`)
/// - `10.0..16.0 GB` total -> Tier 2 (`Some(Tier2)`, `Base`, `false`)
/// - `>= 16.0 GB` total -> Tier 3 (`Some(Tier3)`, `Small`, `false`)
const SI_GB: u64 = 1_000_000_000;
const MIN_AVAIL_RAM_BYTES: u64 = 3 * SI_GB;
const TIER1_MIN_RAM_BYTES: u64 = 6 * SI_GB;
const TIER2_MIN_RAM_BYTES: u64 = 10 * SI_GB;
const TIER3_MIN_RAM_BYTES: u64 = 16 * SI_GB;

/// Minimum acceptable post-download generation throughput in tokens/sec.
pub const MIN_LOCAL_TPS: f32 = 3.0;

const MEM_PROBE_BYTES: usize = 16 * 1024 * 1024;

/// Snapshot of host hardware capability and recommended model configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareReport {
    pub total_ram_bytes: u64,
    pub avail_ram_bytes: u64,
    pub cpu_cores: usize,
    pub has_avx2: bool,
    pub has_sse42: bool,
    pub mem_bw_mbps: u64,
    pub recommended_tier: Option<ModelTier>,
    pub recommended_asr: AsrSize,
    pub recommend_cloud: bool,
}

/// Evaluates the recommended local LLM tier, Whisper ASR size, and cloud fallback flag
/// using decimal/SI GB boundaries (`1_000_000_000` bytes).
pub fn evaluate_tier(
    total_ram_bytes: u64,
    avail_ram_bytes: u64,
) -> (Option<ModelTier>, AsrSize, bool) {
    if total_ram_bytes < TIER1_MIN_RAM_BYTES || avail_ram_bytes < MIN_AVAIL_RAM_BYTES {
        (None, AsrSize::Tiny, true)
    } else if total_ram_bytes < TIER2_MIN_RAM_BYTES {
        (Some(ModelTier::Tier1), AsrSize::Tiny, false)
    } else if total_ram_bytes < TIER3_MIN_RAM_BYTES {
        (Some(ModelTier::Tier2), AsrSize::Base, false)
    } else {
        (Some(ModelTier::Tier3), AsrSize::Small, false)
    }
}

/// Returns `true` when measured throughput meets the `>= 3.0 tok/s` local usability threshold.
pub fn check_post_download_tps(tokens_per_sec: f32) -> bool {
    tokens_per_sec >= MIN_LOCAL_TPS
}

/// Probes host RAM, CPU core count, SIMD flags, and approximate memory copy bandwidth.
pub fn detect_hardware() -> HardwareReport {
    let fallback_cores = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);

    let (total_ram_bytes, avail_ram_bytes, cpu_cores) = match System::new_with_specifics(
        RefreshKind::nothing()
            .with_memory(MemoryRefreshKind::everything())
            .with_cpu(CpuRefreshKind::everything()),
    ) {
        Ok(sys) => (
            sys.total_memory(),
            sys.available_memory(),
            sys.cpus().len().max(fallback_cores),
        ),
        Err(_) => (0, 0, fallback_cores),
    };

    let (has_avx2, has_sse42) = detect_simd();
    let mem_bw_mbps = measure_mem_bw_mbps();
    let (recommended_tier, recommended_asr, recommend_cloud) =
        evaluate_tier(total_ram_bytes, avail_ram_bytes);

    HardwareReport {
        total_ram_bytes,
        avail_ram_bytes,
        cpu_cores,
        has_avx2,
        has_sse42,
        mem_bw_mbps,
        recommended_tier,
        recommended_asr,
        recommend_cloud,
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn detect_simd() -> (bool, bool) {
    (
        std::arch::is_x86_feature_detected!("avx2"),
        std::arch::is_x86_feature_detected!("sse4.2"),
    )
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
fn detect_simd() -> (bool, bool) {
    (false, false)
}

fn measure_mem_bw_mbps() -> u64 {
    let src = vec![0xA5u8; MEM_PROBE_BYTES];
    let mut dst = vec![0u8; MEM_PROBE_BYTES];
    let start = Instant::now();
    dst.copy_from_slice(black_box(&src));
    let elapsed_us = start.elapsed().as_micros().max(1);
    let _ = black_box(&dst[0]);

    // Convert bytes / microseconds directly to decimal MB/s (`bytes / s / 1e6 == bytes / us`).
    let mbps = (MEM_PROBE_BYTES as u128) / elapsed_us;
    u64::try_from(mbps).unwrap_or(u64::MAX)
}
