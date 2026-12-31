# Agemir Assistant ("Emi") v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build Agemir Assistant ("Emi"), a local-first, privacy-first, bilingual (EN/ES) voice-activated desktop assistant for Windows 10 (22H2 x64) and Linux x86_64 using a Rust workspace backend, an ephemeral single-task `emi-agent` sidecar with CPU-only embedded `llama.cpp`, `sherpa-onnx` v2 speech processing (Silero VAD + Whisper ONNX + Supertonic 3 TTS), and a Tauri 2 + Svelte 5 desktop UI.

**Architecture:** Two-process runtime from one bundle: (1) always-on Tauri 2 listener/tray/UI app (`agemir-assistant`) owning mic capture, Silero VAD, resident tiny Whisper wake ASR, training-free fuzzy wake matching, half-duplex TTS, confirmation popup + voice yes/no, mute/kill hotkeys, and orb overlay — never holding an LLM in memory; (2) per-request `emi-agent` sidecar (`externalBin`) reading JSON requests on `stdin`, loading Markdown memory, running a bounded schema-validated tool loop via embedded CPU-only `llama-cpp-2` (or optional Ollama / OpenAI-compatible / Gemini / Anthropic providers), streaming JSONL events on `stdout`, applying deterministic memory ops + `audit.jsonl`, and exiting so the OS reclaims 100% of LLM RAM.

**Tech Stack:** Rust `≥ 1.92` (`cargo`), `tauri 2.13`, Svelte 5 + Vite + TypeScript + Vitest, `sherpa-onnx 2.0.x` (Apache-2.0), `llama-cpp-2 0.1.161+` (MIT/Apache-2.0, CPU-only v1), `cpal 0.18.x`, `rubato 5.2.0`, `tts 0.26.3` (fallback), `reqwest 0.13` (`rustls`), `jsonschema 0.67`, `zbus`, `freedesktop-desktop-entry` (`MPL-2.0`), `linicon` (`MPL-2.0`), `windows` crate (GSMTC/COM/Win32), `which 7.0.3`, `cargo-deny`, `tauri-driver` + WebdriverIO.

**Spec:** [docs/superpowers/specs/2026-12-28-agemir-assistant-design.md](../specs/2026-12-28-agemir-assistant-design.md) *(Approved 2026-12-30 with defaults)*

## Global Constraints

- **Rust toolchain floor:** `rustc ≥ 1.92` (required by Tauri `2.13`; above Rust `1.77.2` CVE-2024-24576 fix).
- **Strict compiler & lint gates:** `RUSTFLAGS=-D warnings`, `cargo clippy --all-targets -D warnings`, `cargo fmt --check`, `cargo deny check`, frontend `tsc --noEmit`, ESLint, Vitest.
- **License policy:** Project license is **MIT**. `deny.toml` allows `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unlicense`, `Unicode-3.0`, `Zlib`, and `MPL-2.0` (unmodified `freedesktop-desktop-entry`, `linicon`). **Zero GPL-3.0** (`espeak-ng`, `piper1-gpl`). Downloadable **Supertonic 3** TTS weights use **OpenRAIL-M**; LLM defaults are **Apache-2.0** only.
- **No unmaintained `trash` crate:** Implement native Trash helper in `emi-platform` (Freedesktop Trash 1.0 on Linux + `IFileOperation`/`SHFileOperationW` on Windows).
- **CPU-only `emi-agent` in v1:** Do **not** statically link Vulkan (`GGML_VULKAN`) or bundle `vulkan-1.dll` (deferred to post-v1).
- **Slim installer delivery:** Bundle only `silero_vad.onnx` (~629 KB); download Whisper ONNX, Supertonic 3 TTS, and GGUF LLMs on first run via pinned HTTPS URLs + SHA256 verification in `models.toml` (plus local `.gguf` import).
- **Offline-first & privacy defaults:** Zero telemetry; cloud providers are LLM-only opt-in requiring one-time consent dialog; raw mic audio is kept in RAM only and never written to disk by default.
- **Secret hygiene:** Never pass API keys, transcripts, or memory via `argv`. Store API keys in `0600` `credentials.toml` (POSIX) / `%APPDATA%\AgemirAssistant\credentials.toml` (Windows); env vars take precedence (`OPENAI_API_KEY`, `GEMINI_API_KEY`, `ANTHROPIC_API_KEY`, `AGEMIR_API_KEY`). Redact secrets in all logs, errors, `audit.jsonl`, and IPC getters.
- **No shell execution:** Never invoke `sh -c`, `cmd /c`, or `powershell -c`. All file tools canonicalize and reject paths outside home; `run_cli` defaults `cwd` to home, rejects `cwd` outside home, uses exact `(program, args)` allowlist (no prefix auto-approval for interpreters/shells), and enforces hard denylist.
- **Verified online REST contracts (from Agemir):**
  - Ollama: `POST {base_url}/api/chat`, `format` JSON Schema, `think: false`, `keep_alive: 0` on finish.
  - OpenAI-compatible: `POST {base_url}/chat/completions`, `response_format: {type:"json_schema", strict:true}` with one-shot HTTP 400 fallback to `json_object`.
  - Gemini Interactions: `POST {base_url}/v1beta/interactions`, `x-goog-api-key`, `Api-Revision: 2026-05-20`, `response_format` JSON Schema; **do NOT send `temperature`, `top_p`, or `top_k`**.
  - Anthropic Messages: `POST {base_url}/v1/messages`, `x-api-key`, `anthropic-version: 2023-06-01`, `output_config.format`; **do NOT send `temperature` or `output_format`**.
- **Bilingual EN + ES:** Full localization of speech (STT lang, prompts, yes/no confirmation words, TTS voice), Svelte 5 UI (wizard, settings, confirmation popup, orb), and Rust tray menu.
- **Windows NSIS WebView2:** `embedBootstrapper` (~1.8 MB) + `bundleVCRuntime: true` + companion DLLs in `bundle.resources` map syntax (`{"binaries/msvc_dlls/*.dll": "."}`), never `externalBin`.
- **Dual-OS CI from day one:** `ubuntu-22.04` (glibc 2.35 baseline, WebKitGTK 4.1) and `windows-latest` (MSVC). **No live cloud calls in automated tests.**
- **Repo rules:** Never push to GitHub or publish releases without asking the user. Keep `.agemir-assistant/PROGRESS.md` updated at every milestone.

## Review Focus

1. **Secret leakage & credentials isolation** — HTTP 429/500 echoing an API key, a secret/Luhn card number/PEM block inside `memory_ops`, or IPC `get_config` after `set_api_key` must never expose raw secret text. *(Pinned in Task 1: `test_credentials_0600_and_redaction`; Task 2: `test_memory_secret_filter_rejects_sensitive_data`; Task 5: `test_http_errors_redact_api_key`; Task 8: `test_ipc_config_never_exposes_api_key`.)*
2. **Filesystem & CLI sandbox escapes** — `..` traversal or a symlink inside home pointing outside home must be rejected by file tools and `run_cli` `cwd`; allowlisting `python -c "print(1)"` must NOT auto-approve `python -c "evil()"`; shell metacharacters like `; echo pwned` must remain literal `argv` entries. *(Pinned in Task 3: `test_path_symlink_escape_rejected`, `test_allowlist_exact_match_blocks_interpreter_smuggling`; Task 4: `test_cli_exec_no_shell_injection_and_timeout`.)*
3. **Malformed model turns & grammar compatibility** — invalid tool args or malformed JSON on a turn must trigger bounded repair (max 2 retries per step, max 6 steps) and speak an honest failure reply on exhaustion; `llama_cpp_2::json_schema_to_grammar()` must accept `turn_response_schema()` cleanly. *(Pinned in Task 3: `test_agent_loop_repairs_invalid_args_and_bounds_steps`; Task 5: `test_llama_turn_schema_compiles_to_gbnf`.)*
4. **Speech state machine & bilingual edge cases** — one-breath prefix wake `"OK Emi pause Spotify"` must wake and return `"pause Spotify"`; Spanish `ñ` must survive Supertonic 3 NFKD text normalization; mic audio arriving during `Speaking` must be ignored (half-duplex); the 8 s follow-up window must expire cleanly to `Idle`. *(Pinned in Task 6: `test_wake_prefix_and_diacritics`, `test_supertonic_spanish_ntilde_preserved`, `test_pipeline_half_duplex_and_followup_expiry`.)*
5. **Ephemeral `emi-agent` lifecycle & confirmation timeout** — a hung or killed sidecar must be terminated cleanly by the `Drop` guard with zero orphan process; a 20 s confirmation timeout must default to `approved: false`; `recent.md` must cap at 10 FIFO lines; sidecar writes must target OS config dirs only (never read-only `$APPDIR`). *(Pinned in Task 2: `test_recent_fifo_caps_at_ten`; Task 7: `test_agent_sidecar_confirm_approve_deny_and_timeout`; Task 8: `test_agent_runner_drop_kills_hung_child`.)*

---

## File Structure

| Path | Action | Responsibility |
|---|---|---|
| `Cargo.toml`, `deny.toml`, `LICENSE`, `rustfmt.toml` | Create | Workspace manifest, dependency license/advisory policy, MIT license, formatting config |
| `.github/workflows/ci.yml`, `asan.yml`, `release.yml` | Create | Dual-OS CI (`ubuntu-22.04`, `windows-latest`), Linux nightly ASan FFI check, tag release packaging |
| `crates/emi-core/src/{lib,config,manifest,credentials,redact,benchmark,ipc}.rs` | Create | Config, `models.toml` manifest + SHA256 verifier, `0600` credentials, redactor, hardware tier benchmark, JSONL IPC protocol |
| `crates/emi-core/src/{memory,audit}.rs` | Create | Markdown memory store (`profile`/`apps`/`notes`/`recent`), secret filter, FIFO/overflow pruning, `audit.jsonl` writer |
| `crates/emi-core/src/{safety,tools,schema,agent_loop}.rs` | Create | Home path canonicalization, denylist, exact allowlist, 20-tool typed registry (`jsonschema`), flat GBNF turn schema, bounded `AgentLoop` |
| `crates/emi-platform/src/{lib,traits,mock,cli_exec,trash}.rs` | Create | `Platform` trait, `MockPlatform`, `which` + shell-free `Command` runner, native Trash trait dispatch |
| `crates/emi-platform/src/{linux,windows}.rs` | Create | Linux (MPRIS/`zbus`, `.desktop`, `gtk-launch`/`gio`, `wpctl`/`pactl`, Freedesktop Trash 1.0) & Windows (GSMTC-on-MTA, `IShellLinkW`, `Get-StartApps`, `ShellExecuteW`, `WM_CLOSE`, `IAudioEndpointVolume`, Recycle Bin) |
| `crates/emi-llm/src/{lib,traits,mock,http,llama}.rs` | Create | `LlmProvider` trait, `MockProvider`, `reqwest` `rustls` adapters (Ollama, OpenAI, Gemini, Anthropic), CPU-only `llama-cpp-2` grammar decoder |
| `crates/emi-speech/src/{lib,traits,audio,wake,wav,sherpa,os_tts,pipeline,fake}.rs` | Create | `cpal`+`rubato` capture w/ hotplug recovery, fuzzy/prefix `WakeMatcher`, WAV source, `sherpa-onnx` v2 VAD/Whisper/Supertonic 3 (`ñ`-safe normalizer), `tts` fallback, half-duplex `SpeechPipeline` |
| `crates/emi-agent/src/main.rs` | Create | Per-request sidecar binary (`externalBin`): stdin JSON request → `AgentLoop` → stdout JSONL → exit |
| `crates/emi-cli/src/main.rs` | Create | Headless CLI: `ask`, `simulate --wav`, `bench`, `enroll --wav` |
| `app/src-tauri/{Cargo.toml,tauri.conf.json,capabilities/default.json,src/*}` | Create | Tauri 2 listener daemon, single-instance (`--mute`/`--kill`/`--simulate`), EN/ES tray, autostart, global shortcuts, `AgentRunner` w/ Drop kill-guard, model downloader, IPC commands |
| `app/ui/{package.json,vite.config.ts,tsconfig.json,src/*}` | Create | Svelte 5 + TS localized (EN/ES) Wizard (9 steps), Settings, Confirmation Popup, Jarvis Orb Overlay + Vitest specs |
| `packaging/{linux,windows,macos}/` & `e2e/` & `README.md` | Create | Sidecar staging scripts, `README-macOS.md`, WebdriverIO + `tauri-driver` E2E specs, user documentation |

---

### Task 0: Workspace Scaffold, Host Toolchain Setup, License Policy & Dual-OS CI

**Files:**
- Create: `Cargo.toml`, `rustfmt.toml`, `deny.toml`, `LICENSE`
- Create: `crates/emi-core/{Cargo.toml,src/lib.rs}` (minimal stub so workspace & CI pass on day one)
- Create: `.github/workflows/ci.yml`
- Create: `models/models.toml` *(note: check `.gitignore` — unignore `models/models.toml` or place manifest at `assets/models.toml` so it is tracked; use `assets/models.toml`)*

**Interfaces:**
- Produces: Cargo workspace (`resolver = "2"`, `edition = "2024"` or `"2021"`, `rust-version = "1.92"`), workspace lints (`unsafe_code = "warn"`, `clippy::all = "deny"`), `deny.toml` allowing `MPL-2.0` + rejecting `GPL-3.0*` and unmaintained crates, day-one GitHub Actions matrix (`ubuntu-22.04` + `windows-latest`).

- [ ] **Step 1: Verify & install missing host tools**
  Check installed tools (already verified on host 2026-12-30: `rustc 1.99.1`, `cargo 1.99.1`, `node v22.23.4`, `npm 10.9.9`, `g++ 16.2.1`, `pkg-config 2.5.1`, `xvfb-run`, `WebKitWebDriver`).
  Install missing Cargo tools (no root needed):
  ```bash
  cargo install cargo-deny --locked
  cargo install tauri-driver --locked
  ```
  Install missing Fedora system packages (ask user to run `sudo dnf` if password prompt blocks non-interactive shell):
  ```bash
  sudo dnf install -y cmake clang clang-devel webkit2gtk4.1-devel \
    libayatana-appindicator-gtk3-devel alsa-lib-devel pipewire-devel \
    librsvg2-devel libxdo-devel openssl-devel
  ```
  Expected: `cargo-deny --version`, `tauri-driver --version`, `cmake --version`, `clang --version`, and `pkg-config --modversion webkit2gtk-4.1 ayatana-appindicator3-0.1 alsa libpipewire-0.3` all exit `0`.

- [ ] **Step 2: Create `Cargo.toml`, `LICENSE` (MIT), `rustfmt.toml`, `deny.toml`, and `.github/workflows/ci.yml`**
  - `Cargo.toml` defines workspace members `crates/emi-core`, `crates/emi-platform`, `crates/emi-llm`, `crates/emi-speech`, `crates/emi-agent`, `crates/emi-cli` (plus `app/src-tauri` added in Task 8).
  - `deny.toml` configures `[licenses]` allowlist (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Unlicense`, `Unicode-3.0`, `Zlib`, `MPL-2.0`, `OpenSSL` excluded unless needed), explicitly bans `GPL-3.0*` / `AGPL-*`, enables `[advisories]` with `unmaintained = "all"`, and restricts `[sources]` to `crates.io`.
  - `.github/workflows/ci.yml` runs on `push`/`pull_request` across `ubuntu-22.04` and `windows-latest`: `cargo fmt --check`, `RUSTFLAGS=-D warnings cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`, and (Linux) `cargo deny check`.

- [ ] **Step 3: Create minimal `crates/emi-core` stub and verify baseline gates**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy --all-targets -- -D warnings && cargo test --workspace && cargo deny check`
  Expected: Exit `0` across all checks.

- [ ] **Step 4: Commit**
  ```bash
  git add Cargo.toml Cargo.lock rustfmt.toml deny.toml LICENSE crates/emi-core .github/workflows/ci.yml
  git commit -m "chore: scaffold Rust workspace, deny.toml license policy, and dual-OS CI"
  ```

---

### Task 1: `emi-core` Foundation — Config, Manifest, `0600` Credentials, Redactor, Hardware Benchmark & IPC Types

**Files:**
- Create: `assets/models.toml`
- Create: `crates/emi-core/src/{config.rs,manifest.rs,credentials.rs,redact.rs,benchmark.rs,ipc.rs}`
- Modify: `crates/emi-core/Cargo.toml`, `crates/emi-core/src/lib.rs`
- Test: inline `#[cfg(test)]` or `crates/emi-core/tests/foundation.rs`

**Interfaces:**
- Consumes: `serde`, `serde_json`, `toml`, `sha2`, `hex`, `sysinfo`, `dirs`, `uuid`
- Produces:
  - `pub enum Language { En, Es }`
  - `pub enum ProviderKind { Llama, Ollama, OpenAi, Gemini, Anthropic }`
  - `pub struct AppConfig { pub language: Language, pub wake_phrase: String, pub wake_variants: Vec<String>, pub wake_device: Option<String>, pub wake_threshold: f32, pub selected_tier: ModelTier, pub selected_asr: AsrSize, pub provider: ProviderKind, pub provider_models: BTreeMap<String, String>, pub provider_base_urls: BTreeMap<String, String>, pub cloud_consent_given: bool, pub tts_voice: Option<String>, pub autostart: bool, pub allowlist: Vec<AllowlistEntry> }` (load/save atomically with `.tmp` + rename; `config_dir()` honors `AGEMIR_CONFIG_DIR` override for tests/isolation).
  - `pub enum ModelTier { Tier1, Tier2, Tier3 }` and `pub enum AsrSize { Tiny, Base, Small }`
  - `pub struct ModelEntry { pub id: String, pub kind: ModelKind, pub url: String, pub sha256: String, pub size_bytes: u64, pub license: String, pub tier: Option<ModelTier> }`
  - `pub fn load_manifest(toml_str: &str) -> Result<ModelManifest, ManifestError>` and `pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), ManifestError>`
  - `pub fn resolve_api_key(kind: ProviderKind, creds_path: &Path) -> Option<String>` (precedence: `OPENAI_API_KEY` / `GEMINI_API_KEY` / `ANTHROPIC_API_KEY` → `AGEMIR_API_KEY` → `credentials.toml`)
  - `pub fn store_api_key(kind: ProviderKind, key: &str, creds_path: &Path) -> io::Result<()>` (atomic write, POSIX `0600`, empty key removes entry)
  - `pub fn redact_secrets(text: &str, secrets: &[&str]) -> String` (replaces any secret with len ≥ 4 with `[REDACTED]`)
  - `pub struct HardwareReport { pub total_ram_bytes: u64, pub avail_ram_bytes: u64, pub cpu_cores: usize, pub has_avx2: bool, pub has_sse42: bool, pub mem_bw_mbps: u64, pub recommended_tier: Option<ModelTier>, pub recommended_asr: AsrSize, pub recommend_cloud: bool }`
  - `pub fn evaluate_tier(total_ram_bytes: u64, avail_ram_bytes: u64) -> (Option<ModelTier>, AsrSize, bool)` (`< 6.0 GB` total or `< 3.0 GB` avail → `(None, Tiny, true)`; `6.0..10.0 GB` → `(Some(Tier1), Tiny, false)`; `10.0..16.0 GB` → `(Some(Tier2), Base, false)`; `≥ 16.0 GB` → `(Some(Tier3), Small, false)`)
  - `pub fn check_post_download_tps(tokens_per_sec: f32) -> bool` (returns `true` if `≥ 3.0 tok/s`, `false` prompts downgrade/cloud)
  - IPC types: `AgentRequest` (no `api_key` field!), `PrevExchange`, `ProviderSpec`, `AgentEvent` (`Status { phase }`, `ConfirmRequest { call_id, tool, summary, args, risk }`, `ToolResult { call_id, tool, ok, summary }`, `Final { ok, say, error }`), `ConfirmResponse { call_id, approved }`.
  - Constants: `CONFIRM_TIMEOUT_SECS = 20`, `LOCAL_AGENT_TIMEOUT_SECS = 120`, `CLOUD_AGENT_TIMEOUT_SECS = 60`, `FOLLOWUP_WINDOW_SECS = 8`.

- [ ] **Step 1: Write failing tests in `crates/emi-core/tests/foundation.rs`**
  - `test_credentials_0600_and_redaction`: write key via `store_api_key` to temp dir, assert POSIX mode `(mode & 0o777) == 0o600`, env var overrides file, empty string deletes key, `redact_secrets` scrubs secret (len ≥ 4) and leaves short/empty inputs untouched.
  - `test_config_roundtrip_and_provider_scoping`: saving `openai` base URL/model does not leak when switching to `gemini` or `anthropic`.
  - `test_manifest_rejects_non_https_and_bad_sha256`: `http://` URL fails validation; `verify_file_sha256` fails on mismatch and passes on exact match.
  - `test_hardware_tier_thresholds_non_overlapping`: assert exact boundaries at 5.9 GB, 6.0 GB, 9.9 GB, 10.0 GB, 15.9 GB, 16.0 GB, and `< 3.0 GB` avail RAM; assert `check_post_download_tps(2.9) == false` and `(3.0) == true`.
  - `test_ipc_jsonl_roundtrip_no_api_key_field`: serialize `AgentRequest` and verify JSON contains no `"api_key"` key; roundtrip all `AgentEvent` and `ConfirmResponse` variants.

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p emi-core --test foundation`
  Expected: FAIL (modules missing).

- [ ] **Step 3: Implement `assets/models.toml` and `crates/emi-core/src/{config,manifest,credentials,redact,benchmark,ipc}.rs`**
  - `assets/models.toml` lists pinned HTTPS URLs, sizes, licenses, and exact SHA256 hashes (verified directly against Hugging Face LFS headers during this step before saving) for: `silero_vad.onnx` (Apache-2.0), Whisper `tiny`/`base`/`small` int8 ONNX (Apache-2.0), Supertonic 3 int8 TTS (OpenRAIL-M), Tier 1 `Qwen2.5-1.5B-Instruct-Q4_K_M.gguf` (Apache-2.0), Tier 2 `Qwen3-4B-Instruct-2507-Q4_K_M.gguf` (Apache-2.0), Tier 3 `Qwen3-8B-Q4_K_M.gguf` (Apache-2.0).

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p emi-core --all-targets -- -D warnings && cargo test -p emi-core`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add assets/models.toml crates/emi-core
  git commit -m "feat(core): add config, model manifest, 0600 credentials, redactor, benchmark, and IPC types"
  ```

---

### Task 2: `emi-core` Markdown Memory Store, Secret Filter & `audit.jsonl`

**Files:**
- Create: `crates/emi-core/src/{memory.rs,audit.rs}`
- Modify: `crates/emi-core/src/lib.rs`
- Test: `crates/emi-core/tests/memory_audit.rs`

**Interfaces:**
- Consumes: `chrono`, `regex`, `serde_json`, `redact_secrets` (Task 1)
- Produces:
  - Constants: `PROFILE_MAX_BYTES = 2048`, `APPS_MAX_BYTES = 2048`, `NOTES_MAX_BYTES = 3072`, `RECENT_MAX_BYTES = 1024`, `TOTAL_MEMORY_MAX_BYTES = 8192`, `BULLET_MAX_CHARS = 200`, `RECENT_MAX_ENTRIES = 10`.
  - `pub enum MemoryFile { Profile, Apps, Notes }`
  - `pub enum MemoryOpKind { Add, Replace, Remove }`
  - `pub struct MemoryOp { pub op: MemoryOpKind, pub file: MemoryFile, pub section: String, pub text: String, pub match_text: String }`
  - `pub struct MemoryStore { root: PathBuf }`
    - `pub fn load_prompt_context(&self) -> io::Result<String>` (concatenates `profile.md`, `apps.md`, `notes.md`, `recent.md`, capped at `TOTAL_MEMORY_MAX_BYTES`)
    - `pub fn apply_ops(&self, ops: &[MemoryOp], today: NaiveDate, audit: Option<&AuditLog>) -> io::Result<MemoryApplyReport>` (deterministic add/replace/remove, deduplicates, truncates bullets > 200 chars, runs secret filter, prunes oldest bullets from `notes.md` on overflow and records prune event in `audit.jsonl`)
    - `pub fn append_recent(&self, user: &str, assistant: &str, today: NaiveDate) -> io::Result<()>` (FIFO capped at 10 one-line entries, written deterministically by Rust)
  - `pub fn contains_secret(text: &str) -> bool` (detects API key prefixes `sk-`, `AIza`, `ghp_`, `xoxb-`, `Bearer `, `password=`/`token=`, PEM private key headers, and 13–19 digit Luhn-valid card numbers)
  - `pub struct AuditEntry { pub ts: String, pub request_id: String, pub tool: String, pub args: serde_json::Value, pub risk: String, pub confirmed: bool, pub ok: bool, pub status: String, pub duration_ms: u64 }`
  - `pub struct AuditLog { path: PathBuf }` with `pub fn append(&self, entry: &AuditEntry, secrets: &[&str]) -> io::Result<()>` (append-only JSONL, always redacted) and `pub fn read_recent(&self, limit: usize) -> io::Result<Vec<AuditEntry>>`.

- [ ] **Step 1: Write failing tests in `crates/emi-core/tests/memory_audit.rs`**
  - `test_memory_secret_filter_rejects_sensitive_data`: ops containing `sk-proj-1234567890abcdef`, `AIzaSy...`, `Bearer eyJ...`, `-----BEGIN PRIVATE KEY-----`, `password: hunter2`, and a Luhn-valid test Visa number `4532015112830366` are rejected while a normal preference bullet is accepted.
  - `test_memory_add_replace_remove_and_tolerant_parse`: hand-edited Markdown with extra blank lines/comments round-trips cleanly.
  - `test_memory_notes_overflow_prunes_oldest_and_audits`: filling `notes.md` beyond 3,072 bytes prunes oldest bullets first and writes a `memory_prune` audit record.
  - `test_recent_fifo_caps_at_ten`: appending 14 exchanges leaves exactly lines 5–14 in `recent.md` and stays `≤ 1024` bytes.
  - `test_audit_log_redacts_secrets`: logging an `AuditEntry` whose `args` contains a known secret writes `[REDACTED]` on disk.

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p emi-core --test memory_audit`
  Expected: FAIL.

- [ ] **Step 3: Implement `crates/emi-core/src/{memory.rs,audit.rs}`**

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p emi-core --all-targets -- -D warnings && cargo test -p emi-core`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add crates/emi-core
  git commit -m "feat(core): add Markdown memory store, secret filter, FIFO recent log, and audit.jsonl"
  ```

---

### Task 3: `emi-core` Safety Policy, V1 20-Tool Registry, Turn Schema & Bounded `AgentLoop`

**Files:**
- Create: `crates/emi-core/src/{safety.rs,tools.rs,schema.rs,agent_loop.rs}`
- Modify: `crates/emi-core/Cargo.toml` (add `jsonschema = "0.67"`, `async-trait` or boxed trait)
- Modify: `crates/emi-core/src/lib.rs`
- Test: `crates/emi-core/tests/safety_and_loop.rs`

**Interfaces:**
- Consumes: `emi-core` Tasks 1–2 (`AppConfig`, `AllowlistEntry`, `MemoryStore`, `AuditLog`, `Language`, `PrevExchange`)
- Produces:
  - `pub enum RiskLevel { Safe, Confirm, Blocked }`
  - `pub fn resolve_under_home(home: &Path, input: &str) -> Result<PathBuf, SafetyError>` (canonicalizes existing path or nearest existing ancestor for create/rename; rejects `..` escape and symlinks resolving outside `home`)
  - `pub fn classify_cli_command(program: &str, args: &[String], allowlist: &[AllowlistEntry], home: &Path, cwd: Option<&Path>) -> CliDecision` (hard denylist `dd`, `mkfs*`, `format`, `diskpart`, `fdisk`, `parted`, recursive `rm` on `/` or home root, `del /s` on drive/home root → `Blocked`; `shutdown`/`reboot`/`poweroff` → `Confirm`; exact `(program, args)` match in allowlist AND not a shell/interpreter prefix bypass → `Safe`; else `Confirm`; rejects `cwd` outside `home`)
  - `pub trait DesktopBackend: Send + Sync` *(defined in `emi-core` so `emi-platform` implements it without circular deps — covers `open_app`, `close_app`, `list_running_apps`, `list_installed_apps`, `set_volume`, `set_mute`, `open_url`, `media_control(action, MediaPlayerTarget)`, `open_folder`, `find_files`, `create_folder`, `rename_path`, `move_to_trash`, `vscode_open`, `run_cli`)*
  - `pub const TOOL_OUTPUT_MAX_BYTES: usize = 4096;`
  - `pub struct ToolRegistry` registering all 20 v1 tools (covering the 16 spec §5.7 rows) in everyday priority order: `open_app`, `close_app`, `list_running_apps`, `set_volume`, `mute`, `open_url` (`http`/`https` only), `web_search`, `spotify_play_search`, `ytmusic_search`, `media_play_pause`, `media_next`, `media_previous`, `media_now_playing` (all 4 accept optional `player: "auto"|"spotify"|"browser"|"ytmusic"`), `open_folder`, `find_files`, `create_folder`, `rename_path` (`Confirm`), `move_to_trash` (`Confirm`), `vscode_open`, `run_cli` (exported as `pub const TOOL_NAMES: &[&str]`).
  - `pub fn turn_response_schema(tool_names: &[&str]) -> serde_json::Value` (flat Draft-07 schema matching spec §5.7 with `additionalProperties: false` and all properties required)
  - `pub trait TurnModel: Send` (`fn complete(&mut self, system: &str, user: &str, schema: &serde_json::Value) -> Result<String, ModelError>`)
  - `pub struct AgentLoop` (`MAX_STEPS = 6`, `MAX_REPAIR_RETRIES = 2`), with `pub fn run(&mut self, req: &AgentRequest, model: &mut dyn TurnModel, backend: &dyn DesktopBackend, memory: &MemoryStore, audit: &AuditLog, confirm: &mut dyn FnMut(&ConfirmRequest) -> bool, emit: &mut dyn FnMut(&AgentEvent)) -> FinalResult`.

- [ ] **Step 1: Write failing tests in `crates/emi-core/tests/safety_and_loop.rs`**
  - `test_path_symlink_escape_rejected`: create temp `home` and symlink `home/link -> outside_dir`; assert `resolve_under_home(home, "link/secret.txt")` and `"../outside_dir/x"` return `Err`.
  - `test_allowlist_exact_match_blocks_interpreter_smuggling`: allowlisting `("python", ["-c", "print(1)"])` allows exact match, while `("python", ["-c", "import os"])` returns `Confirm`; `dd`, `mkfs.ext4`, `rm -rf /`, `rm -rf ~`, `format C:` return `Blocked`.
  - `test_turn_schema_is_strict_and_flat`: validates `turn_response_schema` has `additionalProperties: false` and every property in `required`.
  - `test_agent_loop_repairs_invalid_args_and_bounds_steps`: scripted fake model emits invalid args twice then valid call → succeeds; scripted model emitting bad args 3 times stops after 2 repair retries and emits honest failure `Final`; scripted model calling tools endlessly stops at step 6.
  - `test_confirm_callback_denied_blocks_tool_and_audits`: `move_to_trash` with confirm returning `false` does NOT call backend, writes `confirmed: false` in `audit.jsonl`.

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p emi-core --test safety_and_loop`
  Expected: FAIL.

- [ ] **Step 3: Implement `crates/emi-core/src/{safety.rs,tools.rs,schema.rs,agent_loop.rs}`**
  Build localized (EN/ES) system prompts including current local date/time, OS, language, compact discovered app list, memory (`≤ 8 KB`), and optional `prev_exchange`.

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p emi-core --all-targets -- -D warnings && cargo test -p emi-core`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add crates/emi-core
  git commit -m "feat(core): add safety policy, typed tool registry, GBNF turn schema, and bounded agent loop"
  ```

---

### Task 4: `emi-platform` Cross-Platform Desktop Backends (`mock`, `linux`, `windows`)

**Files:**
- Create: `crates/emi-platform/{Cargo.toml,src/lib.rs,src/mock.rs,src/cli_exec.rs,src/trash.rs,src/linux.rs,src/windows.rs}`
- Modify: `Cargo.toml` (already listed in workspace members)
- Test: `crates/emi-platform/tests/platform.rs`

**Interfaces:**
- Consumes: `emi_core::DesktopBackend`, `emi_core::MediaPlayerTarget`, `emi_core::MediaAction`, `which 7.0.3`, `dirs`/`directories 6.0`, `zbus` (Linux), `freedesktop-desktop-entry 0.8.4` + `linicon 2.3.0` (Linux), `open 5.4.5` (Linux), `windows` (Windows: `Win32_UI_Shell`, `Win32_Media_Audio_Endpoints`, `Media_Control`, `Win32_UI_WindowsAndMessaging`)
- Produces:
  - `pub struct MockPlatform` (records calls, returns scripted installed apps / running apps / media status / volume)
  - `pub fn native_platform() -> Box<dyn DesktopBackend>` (`cfg(target_os = "linux")` / `cfg(target_os = "windows")` / fallback error stub on macOS source builds)
  - `pub fn probe_path(program: &str) -> Option<PathBuf>` (uses `which`)
  - `pub fn run_cli_direct(program: &str, args: &[String], cwd: &Path, timeout: Duration) -> Result<CliOutput, PlatformError>` (no `sh`/`cmd.exe`, stdout/stderr capped to 4 KB, kills child on timeout)
  - `pub fn move_to_trash_native(path: &Path) -> Result<(), PlatformError>`
    - Linux: Freedesktop Trash 1.0 (`$XDG_DATA_HOME/Trash/{files,info}` atomic `.trashinfo` + move, cross-device copy+remove fallback).
    - Windows: `IFileOperation` / `SHFileOperationW` with `FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT`.
  - Linux backend specifics: MPRIS2 over `zbus` filtering ghost/empty players per `MediaPlayerTarget`; `.desktop` discovery via `freedesktop-desktop-entry`; launch via `gtk-launch` / `gio launch` (no manual `Exec=` parsing); `wpctl` (`@DEFAULT_AUDIO_SINK@`) with `pactl` (`@DEFAULT_SINK@`) fallback; `open_url` via `open` (`xdg-open`).
  - Windows backend specifics: WinRT `GlobalSystemMediaTransportControlsSessionManager` executed on a dedicated **MTA worker thread** (avoids STA deadlock); `.lnk` (`IShellLinkW`) + AppX (`Get-StartApps` / `explorer.exe shell:AppsFolder\<AUMID>`); `ShellExecuteW` for URLs/Spotify URIs/folders (never `cmd /c start`); `EnumWindows`+`PostMessageW(WM_CLOSE)` graceful close → timeout → `TerminateProcess`; COM `IAudioEndpointVolume` master volume.

- [ ] **Step 1: Write failing tests in `crates/emi-platform/tests/platform.rs`**
  - `test_cli_exec_no_shell_injection_and_timeout`: runs a safe test binary / `echo` (platform-aware) with literal arg `"; echo pwned"` and verifies exact literal output with no secondary command executed; verifies timeout kills a slow process (`sleep 5` with `200 ms` timeout).
  - `test_freedesktop_trash_moves_and_writes_trashinfo` (`#[cfg(target_os = "linux")]`): sets temp `XDG_DATA_HOME`, trashes a file, asserts file moved to `Trash/files/` and valid `.trashinfo` created in `Trash/info/`.
  - `test_mpris_player_selection_skips_ghost_nodes`: pure unit test of player ranking helper (`auto` prefers `Playing` > Spotify > active browser media; ignores empty metadata).
  - `test_mock_platform_records_all_actions`: exercises `MockPlatform` across browser, Spotify, YT Music, files, VS Code, and volume calls.

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p emi-platform`
  Expected: FAIL.

- [ ] **Step 3: Implement `crates/emi-platform`** (Linux compiles cleanly on Linux; Windows module compiles cleanly via `#[cfg(windows)]` and is validated on `windows-latest` CI).

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p emi-platform --all-targets -- -D warnings && cargo test -p emi-platform && cargo deny check`
  Expected: PASS (note `MPL-2.0` allowed for `freedesktop-desktop-entry`/`linicon`; zero `trash` crate).

- [ ] **Step 5: Commit**
  ```bash
  git add crates/emi-platform
  git commit -m "feat(platform): add Linux, Windows, and mock desktop control backends with native Trash"
  ```

---

### Task 5: `emi-llm` Unified Provider Layer (HTTP Providers + CPU-Only `llama-cpp-2`)

**Files:**
- Create: `crates/emi-llm/{Cargo.toml,src/lib.rs,src/traits.rs,src/mock.rs,src/http.rs,src/llama.rs}`
- Test: `crates/emi-llm/tests/providers.rs`

**Interfaces:**
- Consumes: `emi_core::{ProviderKind, ProviderSpec, TurnModel, ModelError, redact_secrets}`, `reqwest 0.13` (`default-features = false, features = ["rustls", "json"]`), `llama-cpp-2` (optional Cargo feature `llama`, default enabled in `emi-agent`; features `common` + `sampler` — **NO `vulkan` feature in v1**)
- Produces:
  - `pub struct MockProvider` (scripted replies + captures received prompts/schemas)
  - `pub trait HttpTransport: Send + Sync` (mockable request/response hook for offline tests, mirroring Agemir's `ProviderTransportFn`)
  - `pub struct HttpLlmProvider` supporting `Ollama`, `OpenAi`, `Gemini`, `Anthropic` + `pub fn unload_ollama(&self) -> Result<(), ModelError>` (`keep_alive: 0`)
  - `#[cfg(feature = "llama")] pub struct LlamaProvider` (`pub fn load(model_path: &Path, n_ctx: u32) -> Result<Self, ModelError>`, `pub fn compile_grammar(schema_json: &str) -> Result<String, ModelError>`, `pub fn measure_tps(&mut self, max_tokens: u32) -> Result<f32, ModelError>`)
    - Uses `llama_cpp_2::json_schema_to_grammar()` + `LlamaSampler::grammar()` with `LlamaTokenDataArray` + `.apply()` workaround for `llama-cpp-rs#1007`.
    - Forces non-thinking mode (`enable_thinking: false` / `/no_think` template guard) when model template supports thinking.

- [ ] **Step 1: Write failing tests in `crates/emi-llm/tests/providers.rs`**
  - `test_ollama_contract_and_unload`: asserts `/api/chat`, `format` JSON Schema, `think: false`, and `unload_ollama()` sends `keep_alive: 0`.
  - `test_openai_contract_and_json_object_fallback`: asserts `response_format.type == "json_schema"` with `strict: true`, and single retry with `json_object` on HTTP 400 mentioning `json_schema`.
  - `test_gemini_interactions_contract_omits_sampling_params`: asserts `/v1beta/interactions`, `x-goog-api-key`, `Api-Revision: 2026-05-20`, `response_format` schema, and asserts `temperature`, `top_p`, `top_k` are **absent**.
  - `test_anthropic_messages_contract_omits_deprecated`: asserts `/v1/messages`, `x-api-key`, `anthropic-version: 2023-06-01`, `output_config.format`, and asserts `temperature` and `output_format` are **absent**.
  - `test_http_errors_redact_api_key`: HTTP 429/500 echoing API key in body → `Err` message contains `[REDACTED]` and never the raw key.
  - `test_llama_turn_schema_compiles_to_gbnf` (`#[cfg(feature = "llama")]`): compiles `emi_core::turn_response_schema(&TOOL_NAMES)` via `LlamaProvider::compile_grammar()` and asserts output contains `"root ::="`.

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p emi-llm --features llama`
  Expected: FAIL.

- [ ] **Step 3: Implement `crates/emi-llm`** (verify exact `llama-cpp-2` `0.1.161`/`0.1.162` feature flags `common`/`sampler` when resolving `Cargo.lock`).

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p emi-llm --all-targets --features llama -- -D warnings && cargo test -p emi-llm --features llama`
  Expected: PASS (also verify `cargo test -p emi-llm --no-default-features` compiles cleanly for fast non-llama unit builds).

- [ ] **Step 5: Commit**
  ```bash
  git add crates/emi-llm
  git commit -m "feat(llm): add unified HTTP providers (Ollama/OpenAI/Gemini/Anthropic) and CPU-only llama-cpp-2"
  ```

---

### Task 6: `emi-speech` Capture, Fuzzy Wake Matcher, `sherpa-onnx` v2 & Half-Duplex Pipeline

**Files:**
- Create: `crates/emi-speech/{Cargo.toml,src/lib.rs,src/traits.rs,src/audio.rs,src/wake.rs,src/wav.rs,src/sherpa.rs,src/os_tts.rs,src/pipeline.rs,src/fake.rs}`
- Test: `crates/emi-speech/tests/speech.rs`

**Interfaces:**
- Consumes: `emi_core::Language`, `cpal 0.18.x`, `rubato 5.2.0`, `hound`, `strsim`, `unicode-normalization`, `sherpa-onnx 2.0.x` (behind feature `sherpa`), `tts 0.26.3` (behind feature `os-tts`)
- Produces:
  - `pub trait VadEngine: Send`, `pub trait AsrEngine: Send`, `pub trait TtsEngine: Send`
  - `pub struct WakeMatcher { variants: Vec<String>, threshold: f32 }` with `pub fn normalize_wake(text: &str) -> String` and `pub fn match_transcript(&self, transcript: &str) -> Option<WakeMatch { matched_variant: String, score: f32, remainder: Option<String> }>` (normalized Levenshtein ≥ `0.80` default; tests full transcript AND leading word prefixes)
  - `pub fn enroll_wake_variants(takes: &[Vec<f32>], asr: &mut dyn AsrEngine) -> Result<Vec<String>, SpeechError>` (5 takes → deduplicated normalized transcripts)
  - `pub fn parse_voice_confirmation(transcript: &str, lang: Language) -> Option<bool>` (EN: `yes/yeah/confirm/ok` vs `no/cancel/stop`; ES: `sí/si/dale/confirma` vs `no/cancela/para`)
  - `pub fn normalize_supertonic_text(text: &str) -> String` (NFKD normalization that **re-composes / preserves Spanish `ñ`/`Ñ`** so Supertonic 3 pronounces Spanish accurately)
  - `pub fn load_wav_mono_16k(path: &Path) -> Result<Vec<f32>, SpeechError>`
  - `pub struct AudioCapture` (`cpal` + `rubato` → 16 kHz mono `f32` ring buffer in RAM only; disconnect error callback triggers device re-enumeration & reopen, mitigating `cpal#373`)
  - `pub struct SpeechPipeline` state machine: `Idle` → `CommandCapture` (0.8 s silence / 15 s cap, on-demand command ASR loaded & dropped) → `AgentBusy` (ignores overlapping triggers, emits busy cue) → `Speaking` (half-duplex: **drops/mutes mic chunks**) → `FollowUp` (8 s timeout → `Idle`) → `ConfirmWait` (20 s timeout → `false`).
  - `FakeVad`, `FakeAsr`, `FakeTts` for offline deterministic tests.

- [ ] **Step 1: Write failing tests in `crates/emi-speech/tests/speech.rs`**
  - `test_wake_prefix_and_diacritics`: variant `"ok emi"` matches `"OK, Emi!"` (`remainder: None`), `"okay emmy"` (fuzzy ≥ 0.80), `"OK Emi pause Spotify"` (`remainder: Some("pause Spotify")`), and rejects `"what time is it"`.
  - `test_supertonic_spanish_ntilde_preserved`: `normalize_supertonic_text("mañana Español niño")` preserves `ñ` and does not split it into bare `n` + detached combining tilde.
  - `test_voice_confirmation_bilingual`: asserts EN & ES yes/no phrases map to `Some(true)`/`Some(false)` and unrelated speech maps to `None`.
  - `test_pipeline_half_duplex_and_followup_expiry`: feeds frames via `FakeVad`/`FakeAsr`/`FakeTts`; asserts frames arriving during `Speaking` never trigger wake/command; follow-up speech inside 8 s produces a command with `is_followup: true`; silence past 8 s transitions cleanly to `Idle`.
  - `test_pipeline_busy_ignores_overlapping_trigger`: trigger arriving while `AgentBusy` emits `BusyTone` and does not interrupt active task.
  - `test_wav_loader_resamples_to_16k_mono`: loads a generated 44.1 kHz stereo WAV and asserts 16 kHz mono output length within 1 sample.

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p emi-speech`
  Expected: FAIL.

- [ ] **Step 3: Implement `crates/emi-speech`** (`sherpa-onnx` feature `sherpa` uses `OfflineWhisperModelConfig`, `VoiceActivityDetector`, `OfflineTtsSupertonicModelConfig`; `os-tts` uses `tts::Tts` fallback).

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p emi-speech --all-targets -- -D warnings && cargo test -p emi-speech`
  Expected: PASS (also verify `--features sherpa,os-tts` compiles cleanly once host packages/prebuilt archives are fetched).

- [ ] **Step 5: Commit**
  ```bash
  git add crates/emi-speech
  git commit -m "feat(speech): add cpal capture, fuzzy wake matcher, sherpa-onnx v2 adapters, and half-duplex pipeline"
  ```

---

### Task 7: `emi-agent` Per-Request Sidecar Binary & `emi-cli` Headless CLI

**Files:**
- Create: `crates/emi-agent/{Cargo.toml,src/main.rs}`
- Create: `crates/emi-cli/{Cargo.toml,src/main.rs}`
- Test: `crates/emi-agent/tests/sidecar_ipc.rs`, `crates/emi-cli/tests/cli_smoke.rs`

**Interfaces:**
- Consumes: `emi-core`, `emi-llm` (`llama` feature default on `emi-agent`), `emi-platform`, `emi-speech` (`emi-cli` only)
- Produces:
  - `emi-agent` binary: reads single JSON `AgentRequest` line from `stdin` (never `argv`), resolves API key itself from env / `0600` `credentials.toml`, writes strictly to OS config dir (`AGEMIR_CONFIG_DIR` override honored — never beside executable/`$APPDIR`), emits JSONL `AgentEvent` lines on `stdout`, blocks on `stdin` for `ConfirmResponse` (20 s timeout = deny), applies `memory_ops` + `recent.md` + `audit.jsonl`, unloads Ollama if applicable, exits `0` (or non-zero on fatal error after emitting `Final { ok: false }`). Supports `--mock-script <path>` + `--mock-platform` strictly for offline integration/E2E testing.
  - `emi-cli` binary subcommands:
    - `emi ask "<text>" [--mock-script <file>] [--mock-platform]`
    - `emi simulate --wav <file> [--mock-script <file>]`
    - `emi bench` (prints `HardwareReport` JSON)
    - `emi enroll --wav <f1> <f2> <f3> <f4> <f5>` (prints normalized `wake_variants`)

- [ ] **Step 1: Write failing integration tests**
  - `test_agent_sidecar_confirm_approve_deny_and_timeout`: spawns compiled `emi-agent` with `--mock-script` + `--mock-platform` and temp `AGEMIR_CONFIG_DIR`; tests approve (`ok: true`, tool invoked), deny (`confirmed: false`, tool skipped), and no reply timeout (uses test override env var `AGEMIR_CONFIRM_TIMEOUT_MS=300` → auto-deny).
  - `test_agent_sidecar_never_writes_beside_exe`: verifies all writes (`audit.jsonl`, `memory/`) land inside `AGEMIR_CONFIG_DIR`, not the binary directory.
  - `test_cli_bench_and_simulate_offline`: runs `emi-cli bench` (JSON parses into `HardwareReport`) and `emi-cli simulate --wav` with mock script (exits `0` with `Final` output).

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p emi-agent -p emi-cli`
  Expected: FAIL.

- [ ] **Step 3: Implement `crates/emi-agent` and `crates/emi-cli`**

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p emi-agent -p emi-cli --all-targets -- -D warnings && cargo test -p emi-agent -p emi-cli`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add crates/emi-agent crates/emi-cli
  git commit -m "feat(bins): add ephemeral emi-agent sidecar and headless emi-cli"
  ```

---

### Task 8: Tauri 2 Listener Daemon (`app/src-tauri`)

**Files:**
- Create: `app/src-tauri/{Cargo.toml,build.rs,tauri.conf.json,capabilities/default.json}`
- Create: `app/src-tauri/src/{main.rs,lib.rs,agent_runner.rs,downloader.rs,tray.rs,i18n.rs,commands.rs}`
- Modify: `Cargo.toml` (add `app/src-tauri` to workspace members)
- Test: `app/src-tauri/tests/daemon.rs`

**Interfaces:**
- Consumes: `emi-core`, `emi-speech`, `emi-platform`, `tauri 2.13` (`tray-icon`), `tauri-plugin-autostart 2.7`, `tauri-plugin-single-instance 2.4`, `tauri-plugin-global-shortcut 2.4.1`
- Produces:
  - `tauri.conf.json`: `externalBin: ["binaries/emi-agent"]`, `bundle.windows.webviewInstallMode: { "type": "embedBootstrapper" }`, `bundle.windows.bundleVCRuntime: true`, `bundle.resources` map syntax for companion DLLs (`{"binaries/msvc_dlls/*.dll": "."}` on Windows).
  - Linux startup guard: sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` before Tauri init when unset on Wayland/NVIDIA if needed.
  - Single-instance plugin registered **first**: second launches with `--mute` / `--kill` / `--settings` forward commands cleanly to the running instance (Wayland hotkey fallback!). `--simulate` switches daemon to offline WAV + mock script mode.
  - `AgentRunner`: spawns `emi-agent` via `std::process::Command` with `Stdio::piped()` resolved next to `current_exe()?.parent()`. Hard timeout (`120 s` local / `60 s` cloud). **`Drop` impl kills and reaps child** so no orphan process survives exit or `Ctrl+Alt+K`.
  - `downloader.rs`: downloads pinned `models.toml` entries over HTTPS with progress events and atomic SHA256 verification before moving into `<data>/models/`; also supports local `.gguf` import.
  - `tray.rs` + `i18n.rs`: EN/ES tray menus + icon states (`idle`, `listening`, `thinking`, `acting`, `muted`). Global shortcuts `Ctrl+Alt+M` (mute) and `Ctrl+Alt+K` (kill), gracefully degrading with log notice on Wayland if registration fails.
  - Tauri IPC commands: `get_config` (redacted; returns `api_key_set: bool`, **never** raw key), `save_config`, `set_api_key` (write-only), `run_benchmark`, `download_model`, `import_local_gguf`, `list_audio_devices`, `start_wake_enrollment`, `test_tts`, `submit_confirmation`, `read_audit_log`, `read_memory_file`, `save_memory_file`, `set_mute`, `kill_active_agent`, `test_provider_connection`.

- [ ] **Step 1: Write failing tests in `app/src-tauri/tests/daemon.rs`**
  - `test_agent_runner_drop_kills_hung_child`: spawns a long-running helper child through `AgentRunner`, drops `AgentRunner`, asserts child PID exits within 1 s.
  - `test_ipc_config_never_exposes_api_key`: calls `set_api_key(Gemini, "AIzaSecret12345")`, then calls `get_config_dto()`, asserts JSON contains `"api_key_set": true` and never `"AIzaSecret12345"`.
  - `test_downloader_rejects_bad_sha256`: local mock HTTPS/file test verifies corrupt download is deleted and never moved into `models/`.
  - `test_tray_strings_localized_en_es`: asserts non-empty, distinct EN and ES labels for every tray state and menu action.

- [ ] **Step 2: Run tests to verify failure**
  Run: `cargo test -p agemir-assistant`
  Expected: FAIL.

- [ ] **Step 3: Implement `app/src-tauri`**

- [ ] **Step 4: Run verification gate**
  Run: `cargo fmt --check && RUSTFLAGS="-D warnings" cargo clippy -p agemir-assistant --all-targets -- -D warnings && cargo test -p agemir-assistant`
  Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add Cargo.toml app/src-tauri
  git commit -m "feat(app): add Tauri 2 listener daemon, AgentRunner drop guard, EN/ES tray, and IPC commands"
  ```

---

### Task 9: Svelte 5 + TypeScript Localized UI (EN/ES) & Vitest Suite

**Files:**
- Create: `app/ui/{package.json,vite.config.ts,tsconfig.json,eslint.config.js,index.html}`
- Create: `app/ui/src/{main.ts,app.css,App.svelte,lib/ipc.ts,lib/i18n.ts,lib/locales/{en,es}.ts}`
- Create: `app/ui/src/components/{Wizard.svelte,Settings.svelte,ConfirmPopup.svelte,OrbOverlay.svelte,CloudConsentModal.svelte}`
- Test: `app/ui/src/__tests__/{wizard.test.ts,settings.test.ts,confirm_popup.test.ts,orb.test.ts,i18n.test.ts}`

**Interfaces:**
- Consumes: Tauri IPC commands from Task 8 (mocked via `@tauri-apps/api/core` `vi.mock` in Vitest) and Tauri events (`emi:state`, `emi:confirm_request`, `emi:download_progress`, `emi:mic_level`).
- Produces:
  - **EN + ES localization (`lib/i18n.ts`):** reactive locale store with key-parity test ensuring every English key exists in Spanish.
  - **9-step First-Run Wizard (`Wizard.svelte`):** (1) Welcome + local-mode slow/imperfect disclaimer, (2) Language (`English`/`Español`), (3) Microphone picker + live level meter, (4) Hardware benchmark + non-overlapping tier result, (5) Tier or cloud recommendation, (6) Model download (Silero VAD bundled, Whisper + Supertonic 3 + GGUF download sizes + SHA256 progress) or local `.gguf` import, (7) 5-take wake enrollment showing each transcript + redo button, (8) Voice choice + `"Test voice"`, (9) Autostart toggle.
  - **Settings (`Settings.svelte`):** re-run any wizard step, edit wake variants & threshold, provider selector with write-only password field (`api_key_set` badge, never prefilled) + `CloudConsentModal` before enabling any cloud LLM, `run_cli` exact allowlist viewer/remover, `audit.jsonl` viewer, Memory editor (`profile.md`, `apps.md`, `notes.md`, `recent.md`).
  - **Confirmation Popup (`ConfirmPopup.svelte`):** shows tool name, summary, args, risk badge, 20 s countdown bar, Approve / Deny / `"Remember exact command"` (for `run_cli`), listens for voice yes/no indicator.
  - **Jarvis Orb Overlay (`OrbOverlay.svelte`):** compact frameless overlay visible only during `listening`/`thinking`/`speaking`/`confirming`, hidden when `idle`.

- [ ] **Step 1: Scaffold `app/ui` config and write failing Vitest component tests**
  - `i18n.test.ts`: asserts 100% key parity between `en.ts` and `es.ts`.
  - `wizard.test.ts`: steps through all 9 steps, confirms cloud recommendation renders when mocked benchmark returns `recommend_cloud: true`, confirms 5 wake-enrollment transcripts display and allow redo.
  - `settings.test.ts`: confirms enabling Gemini/OpenAI/Anthropic opens `CloudConsentModal` before saving, and password field stays empty when `api_key_set: true`.
  - `confirm_popup.test.ts`: confirms Approve/Deny invoke `submit_confirmation` with exact `call_id` and countdown defaults to deny.
  - `orb.test.ts`: confirms Orb renders state classes for `listening`/`thinking`/`speaking` and hides on `idle`.

- [ ] **Step 2: Run Vitest to verify failure**
  Run: `cd app/ui && npm install && npm test -- --run`
  Expected: FAIL.

- [ ] **Step 3: Implement Svelte 5 components, styles, and EN/ES locales**

- [ ] **Step 4: Run frontend verification gate**
  Run: `cd app/ui && npm run check && npm run lint && npm test -- --run && npm run build`
  Expected: `tsc --noEmit` / `svelte-check`, ESLint, Vitest, and Vite production build all exit `0`.

- [ ] **Step 5: Commit**
  ```bash
  git add app/ui
  git commit -m "feat(ui): add localized EN/ES Svelte 5 wizard, settings, confirmation popup, and Jarvis orb"
  ```

---

### Task 10: E2E Tests, Packaging/Release Pipeline, ASan Job & Final Verification Matrix

**Files:**
- Create: `packaging/linux/stage-sidecar.sh`, `packaging/windows/stage-sidecar.ps1`, `packaging/macos/README-macOS.md`
- Create: `e2e/{package.json,wdio.conf.ts,specs/smoke.e2e.ts}`
- Create: `.github/workflows/asan.yml`, `.github/workflows/release.yml`
- Modify: `.github/workflows/ci.yml` (add frontend + E2E + bundle smoke jobs)
- Create: `README.md` (EN/ES user guide mirroring Agemir's README layout)

**Interfaces:**
- Consumes: built `emi-agent`, `agemir-assistant` (Tauri 2), `app/ui/dist`, `tauri-driver`, `WebKitWebDriver` / `msedgedriver.exe`
- Produces:
  - Staging scripts copying `emi-agent` with exact target-triple filename (`emi-agent-x86_64-unknown-linux-gnu` + `chmod +x`; `emi-agent-x86_64-pc-windows-msvc.exe`), cleaning stale `target/release/` sidecar caches (`tauri#15134`), and placing any required Windows DLLs in `app/src-tauri/binaries/msvc_dlls/` for `bundle.resources`.
  - `e2e/specs/smoke.e2e.ts`: launches app in `--simulate` mode, verifies Welcome disclaimer, switches language EN → ES and confirms localized heading updates, opens Settings, confirms no raw API key shown.
  - `.github/workflows/asan.yml`: Linux nightly `RUSTFLAGS="-Zsanitizer=address" cargo +nightly test -Zbuild-std` on FFI crates with matching Clang/LLVM runtime (`ASAN_OPTIONS="detect_leaks=1:halt_on_error=1:symbolize=1"`).
  - `.github/workflows/release.yml`: tag-triggered (`v*`) producing `Agemir-Assistant-<ver>-x86_64.AppImage` (`ubuntu-22.04` + `xvfb-run` smoke), `Agemir-Assistant-<ver>-x86_64-setup.exe` (NSIS on `windows-latest` + sidecar/DLL smoke), `Agemir-Assistant-<ver>-macos-source.tar.gz` + `README-macOS.md` (no `.dmg`), and `SHA256SUMS.txt`.

- [ ] **Step 1: Write staging scripts, E2E test, workflows, `README-macOS.md`, and `README.md`**
- [ ] **Step 2: Run full local verification gate**
  ```bash
  bash packaging/linux/stage-sidecar.sh
  cargo fmt --check
  RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny check
  (cd app/ui && npm run check && npm run lint && npm test -- --run && npm run build)
  xvfb-run -a bash -c 'cd e2e && npm install && npm test'
  git diff --check && git status --short
  ```
  Expected: All checks PASS with zero warnings, zero leaks/errors, and clean diff.
- [ ] **Step 3: Build local Linux AppImage smoke (optional if time/disk permits; never push)**
  Run: `npx @tauri-apps/cli build --bundles appimage` (inside `app/`) and `xvfb-run -a timeout 5 ./target/release/bundle/appimage/*.AppImage` (exit `124` with zero GTK/WebKit crash).
- [ ] **Step 4: Commit locally (ask user before pushing or tagging a release)**
  ```bash
  git add packaging e2e .github/workflows README.md
  git commit -m "chore(ci,release): add E2E tests, sidecar staging, ASan, and multi-OS release pipeline"
  ```

---

## Self-Review Checklist (Passed)

- **Spec coverage:** Goal 1 (Tasks 0, 8, 10), Goal 2 (Task 6, 9), Goal 3 (Tasks 3, 5, 7, 8), Goal 4 (Task 6, 9), Goal 5 (Tasks 3, 4), Goal 6 (Tasks 1, 9), Goal 7 EN/ES speech + UI + tray (Tasks 3, 6, 8, 9), Goal 8 opt-in Ollama/cloud + consent (Tasks 5, 9), Goal 9 offline simulation + Vitest + E2E (Tasks 4–10), Memory + audit (Task 2), `models.toml` slim installer + SHA256 (Tasks 1, 8), Native Trash / no `trash` crate (Task 4), CPU-only `emi-agent` v1 (Task 5), `MPL-2.0` / zero GPL-3.0 `deny.toml` (Task 0).
- **Step scan:** Every task has concrete file paths, exact signatures/constants, named failing tests with assertions, verification commands, and commit steps — zero `TBD` placeholders, zero bloated code transcripts.
- **Type consistency:** `AppConfig`, `ModelTier`, `AsrSize`, `ProviderKind`, `ProviderSpec`, `AgentRequest`, `AgentEvent`, `ConfirmResponse`, `MemoryStore`, `AuditLog`, `DesktopBackend`, `MediaPlayerTarget`, `TurnModel`, `AgentLoop`, `WakeMatcher`, `SpeechPipeline`, and `AgentRunner` match across every task boundary.
- **Review Focus:** All 5 high-risk failure modes are explicitly pinned to named tests in Tasks 1, 2, 3, 4, 5, 6, 7, and 8.
- **Proportion:** 11 crisp, independently reviewable tasks covering the entire v1 architecture concisely.
