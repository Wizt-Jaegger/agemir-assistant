use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use emi_core::{AgentEvent, HardwareReport};
use serde_json::{json, Value};

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock after epoch")
            .as_nanos();
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_test_wav(path: &Path, sample_rate: u32, frames: usize) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).expect("create wav");
    for i in 0..frames {
        let sample = ((i as f32 * 0.05).sin() * 12000.0) as i16;
        writer.write_sample(sample).expect("write wav sample");
    }
    writer.finalize().expect("finalize wav");
}

#[test]
fn test_cli_bench_and_simulate_offline() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_emi-cli"));
    let root = TempDir::new("emi-cli-smoke");
    let cfg_dir = root.path().join("config");

    // 1. `bench` outputs valid HardwareReport JSON
    let bench_out = Command::new(&exe)
        .arg("bench")
        .env("AGEMIR_CONFIG_DIR", &cfg_dir)
        .output()
        .expect("run emi-cli bench");
    assert!(
        bench_out.status.success(),
        "bench failed: stderr={}",
        String::from_utf8_lossy(&bench_out.stderr)
    );
    let report: HardwareReport = serde_json::from_slice(&bench_out.stdout).unwrap_or_else(|err| {
        panic!(
            "invalid HardwareReport JSON '{}': {err}",
            String::from_utf8_lossy(&bench_out.stdout)
        )
    });
    assert!(report.cpu_cores >= 1);

    // 2. `simulate --wav` runs offline with mock script and emits Final event
    let wav_path = root.path().join("sample.wav");
    write_test_wav(&wav_path, 16_000, 1600);
    let script_path = root.path().join("sim_script.json");
    let script = vec![json!({
        "kind": "done",
        "tool": "",
        "args": {},
        "say": "Simulation succeeded.",
        "memory_ops": []
    })
    .to_string()];
    fs::write(
        &script_path,
        serde_json::to_string_pretty(&script).expect("serialize script"),
    )
    .expect("write script");

    let sim_out = Command::new(&exe)
        .args(["simulate", "--wav"])
        .arg(&wav_path)
        .arg("--mock-script")
        .arg(&script_path)
        .env("AGEMIR_CONFIG_DIR", &cfg_dir)
        .output()
        .expect("run emi-cli simulate");
    assert!(
        sim_out.status.success(),
        "simulate failed: stderr={}",
        String::from_utf8_lossy(&sim_out.stderr)
    );
    let stdout = String::from_utf8(sim_out.stdout).expect("utf8 stdout");
    let final_event: AgentEvent = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|err| panic!("invalid Final event JSON '{stdout}': {err}"));
    assert_eq!(
        final_event,
        AgentEvent::Final {
            ok: true,
            say: "Simulation succeeded.".to_string(),
            error: None,
        }
    );
    assert!(cfg_dir.join("memory").join("recent.md").is_file());

    // 3. `enroll --wav <f1> <f2> <f3> <f4> <f5>` prints normalized wake_variants JSON
    let mut wav_paths = Vec::new();
    for i in 0..5 {
        let p = root.path().join(format!("enroll-{i}.wav"));
        write_test_wav(&p, 16_000, 800);
        wav_paths.push(p);
    }
    let enroll_out = Command::new(&exe)
        .args(["enroll", "--wav"])
        .args(&wav_paths)
        .env("AGEMIR_CONFIG_DIR", &cfg_dir)
        .output()
        .expect("run emi-cli enroll");
    assert!(
        enroll_out.status.success(),
        "enroll failed: stderr={}",
        String::from_utf8_lossy(&enroll_out.stderr)
    );
    let enroll_json: Value = serde_json::from_slice(&enroll_out.stdout).expect("valid enroll JSON");
    let variants = enroll_json
        .get("wake_variants")
        .and_then(Value::as_array)
        .expect("wake_variants array");
    assert!(!variants.is_empty());
}

#[test]
fn test_cli_ask_offline_and_enroll_mock_transcripts() {
    let exe = PathBuf::from(env!("CARGO_BIN_EXE_emi-cli"));
    let root = TempDir::new("emi-cli-ask-enroll");
    let cfg_dir = root.path().join("config");

    let script_path = root.path().join("ask_script.json");
    let script = vec![json!({
        "kind": "done",
        "tool": "",
        "args": {},
        "say": "Hello from offline ask.",
        "memory_ops": []
    })
    .to_string()];
    fs::write(
        &script_path,
        serde_json::to_string_pretty(&script).expect("serialize script"),
    )
    .expect("write script");

    let ask_out = Command::new(&exe)
        .args(["ask", "say hello", "--mock-script"])
        .arg(&script_path)
        .arg("--mock-platform")
        .env("AGEMIR_CONFIG_DIR", &cfg_dir)
        .output()
        .expect("run emi-cli ask");
    assert!(
        ask_out.status.success(),
        "ask failed: stderr={}",
        String::from_utf8_lossy(&ask_out.stderr)
    );
    let stdout = String::from_utf8(ask_out.stdout).expect("utf8 stdout");
    assert_eq!(stdout.trim(), "Hello from offline ask.");

    let mut wav_paths = Vec::new();
    for i in 0..5 {
        let p = root.path().join(format!("wake-{i}.wav"));
        write_test_wav(&p, 16_000, 800);
        wav_paths.push(p);
    }
    let enroll_out = Command::new(&exe)
        .args(["enroll", "--wav"])
        .args(&wav_paths)
        .args([
            "--mock-transcripts",
            "Ok, Émi!|ok emi|okay emi|OK EMI|Okay Émi",
        ])
        .env("AGEMIR_CONFIG_DIR", &cfg_dir)
        .output()
        .expect("run emi-cli enroll with mock transcripts");
    assert!(
        enroll_out.status.success(),
        "enroll failed: stderr={}",
        String::from_utf8_lossy(&enroll_out.stderr)
    );
    let enroll_json: Value = serde_json::from_slice(&enroll_out.stdout).expect("valid enroll JSON");
    assert_eq!(enroll_json["wake_variants"], json!(["ok emi", "okay emi"]));
}
