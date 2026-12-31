use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use agemir_assistant::agent_runner::AgentRunner;
use agemir_assistant::commands::{get_config_dto, set_api_key_at, AppPaths};
use agemir_assistant::downloader::{download_file_verified, stream_to_verified_file};
use agemir_assistant::i18n::tray_labels;
use agemir_assistant::tray::{tray_state_label, TrayState};
use emi_core::{Language, ProviderKind};
use reqwest::blocking::Client;
use uuid::Uuid;

fn temp_test_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("agemir-daemon-{label}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn pid_is_alive(pid: u32) -> bool {
    let proc_stat = PathBuf::from(format!("/proc/{pid}/stat"));
    if let Ok(contents) = fs::read_to_string(&proc_stat) {
        // Ignore zombie ('Z') processes in case the OS has not finished reclaiming /proc.
        if let Some(after_comm) = contents.rfind(')') {
            let state = contents[after_comm + 1..].trim_start().chars().next();
            return !matches!(state, Some('Z'));
        }
        return true;
    }
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn pid_is_alive(pid: u32) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(&pid.to_string()))
}

#[test]
fn test_agent_runner_drop_kills_hung_child() {
    #[cfg(unix)]
    let cmd = {
        let mut c = Command::new("sleep");
        c.arg("60");
        c
    };
    #[cfg(windows)]
    let cmd = {
        let mut c = Command::new("ping");
        c.args(["-n", "60", "127.0.0.1"]);
        c
    };

    let runner = AgentRunner::spawn_raw(cmd, Duration::from_secs(120)).expect("spawn hung child");
    let pid = runner.id().expect("child pid present");
    assert!(pid_is_alive(pid), "child process should start alive");

    drop(runner);

    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if !pid_is_alive(pid) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("hung child pid {pid} was still alive 1s after AgentRunner drop");
}

#[test]
fn test_ipc_config_never_exposes_api_key() {
    let dir = TempDirGuard(temp_test_dir("ipc-config"));
    let paths = AppPaths::from_root(&dir.0);
    let secret = "AIzaSecret12345";

    set_api_key_at(&paths, ProviderKind::Gemini, secret).expect("store gemini key");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&paths.credentials_path)
            .expect("creds metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "credentials.toml must have mode 0600");
    }

    let dto = get_config_dto(&paths).expect("get_config_dto");
    assert!(!dto.onboarding_complete);
    assert!(dto.wake_variants.is_empty());
    let encoded = serde_json::to_string(&dto).expect("serialize ConfigDto");

    assert!(
        encoded.contains("\"api_key_set\":true"),
        "expected api_key_set true in {encoded}"
    );
    assert!(
        !encoded.contains(secret),
        "ConfigDto must never expose raw API key: {encoded}"
    );
}

#[test]
fn test_downloader_rejects_bad_sha256() {
    let dir = TempDirGuard(temp_test_dir("downloader"));
    let models_dir = dir.0.join("models");
    let dest = models_dir.join("test-model.gguf");
    let expected_sha = "0000000000000000000000000000000000000000000000000000000000000000";

    // Public downloader must strictly reject non-HTTPS URLs.
    let client = Client::new();
    let err = download_file_verified(
        &client,
        "test-model",
        "http://example.com/test-model.gguf",
        &dest,
        expected_sha,
        12,
        |_| {},
    )
    .expect_err("non-https URL must be rejected");
    assert!(
        err.to_string().contains("https://"),
        "unexpected error for non-https URL: {err}"
    );

    // Corrupt payload must be rejected, temp file deleted, and destination never created.
    let corrupt_bytes = b"corrupt model bytes";
    let mut reader = Cursor::new(corrupt_bytes.as_slice());
    let mut saw_error = false;
    let res = stream_to_verified_file(
        &mut reader,
        "test-model",
        &dest,
        expected_sha,
        corrupt_bytes.len() as u64,
        |p| {
            if p.status == "error" {
                saw_error = true;
            }
        },
    );
    assert!(res.is_err(), "corrupt download must fail SHA256 check");
    assert!(saw_error, "progress callback should emit error status");
    assert!(
        !dest.exists(),
        "corrupt download must never move into models/"
    );

    if Path::new(&models_dir).exists() {
        let leftovers: Vec<_> = fs::read_dir(&models_dir)
            .expect("read models dir")
            .filter_map(Result::ok)
            .collect();
        assert!(
            leftovers.is_empty(),
            "corrupt .tmp files must be deleted, found: {leftovers:?}"
        );
    }
}

#[test]
fn test_tray_strings_localized_en_es() {
    let en = tray_labels(Language::En);
    let es = tray_labels(Language::Es);

    let state_cases = [
        TrayState::Idle,
        TrayState::Listening,
        TrayState::Thinking,
        TrayState::Acting,
        TrayState::Muted,
    ];
    for state in state_cases {
        let en_label = tray_state_label(Language::En, state);
        let es_label = tray_state_label(Language::Es, state);
        assert!(!en_label.trim().is_empty(), "empty EN label for {state:?}");
        assert!(!es_label.trim().is_empty(), "empty ES label for {state:?}");
        assert_ne!(en_label, es_label, "EN and ES match for {state:?}");
    }

    let menu_pairs = [
        ("open_settings", en.open_settings, es.open_settings),
        ("mute", en.mute, es.mute),
        ("unmute", en.unmute, es.unmute),
        ("kill_agent", en.kill_agent, es.kill_agent),
        ("quit", en.quit, es.quit),
    ];
    for (name, en_text, es_text) in menu_pairs {
        assert!(!en_text.trim().is_empty(), "empty EN menu label for {name}");
        assert!(!es_text.trim().is_empty(), "empty ES menu label for {name}");
        assert_ne!(en_text, es_text, "EN and ES match for menu action {name}");
    }
}
