# Agemir Assistant ("Emi") — Design Specification

**Date:** 2026-12-28
**Status:** Draft — pending builder check and user approval
**Scope:** Always-on local voice listener, wake-phrase enrollment without training, short-lived single-task `emi-agent` sidecar with embedded `llama.cpp`, cross-platform desktop control (Windows 10 + Linux), Markdown memory, Tauri 2 + Svelte 5 UI, CI/release packaging
**Research basis:** [docs/research/2026-12-28-stack-research.md](../../research/2026-12-28-stack-research.md)
**Prior art:** Agemir (`Wizt-Jaegger/agemir`, `docs/superpowers/specs/2026-12-27-layered-pipeline-and-providers-design.md`)

---

## 1. Intent & Why

**Agemir Assistant** (persona **"Emi"**) is a completely local, privacy-first voice-activated desktop assistant for Windows 10 (22H2 x64) and Linux x86_64.

Users want a Jarvis-style everyday assistant that stays out of the way in the background, wakes on a user-chosen phrase (default **"OK Emi"**), listens to a request, performs **one task** on the computer through safe, typed tools, speaks the reply, remembers relevant facts in readable Markdown files, and immediately releases its LLM memory when finished.

It builds on lessons proven in **Agemir** (structured schema-validated outputs, short-lived model sessions, plain-file human-editable state, `0600` credentials with secret redaction, offline simulation tests, strict warnings-as-errors, and native Linux/Windows CI releases), while adapting the architecture to an always-on desktop daemon for everyday (non-developer-first) users.

### Attribution Legend
- **[User decision]** — explicitly chosen by the user during brief/brainstorming.
- **[Author call]** — engineering choice proposed by the design author for review; user may override.

---

## 2. Goals, Non-Goals & Anti-Goals

### Goals
1. **Zero-setup local voice assistant:** Single download per OS (Windows NSIS `setup.exe`, Linux AppImage) with embedded `llama.cpp` — no separate Ollama install, Python, or Node.js runtime required **[User decision]**.
2. **Training-free wake enrollment:** User says their chosen wake phrase (default `"OK Emi"`) 5 times; transcripts are stored per device/mic and matched fuzzily against VAD-gated speech **[User decision]**.
3. **One-task ephemeral agent:** Every request spawns a fresh `emi-agent` process that loads the model, runs bounded schema-validated tool calls, reports/speaks the result, updates memory, writes the audit log, and exits so the OS frees 100% of LLM RAM **[User decision / Author call]**.
4. **Spoken Jarvis-style UX + 8 s follow-up window:** Spoken replies (TTS) are primary; after Emi finishes speaking, it listens 8 s without requiring the wake word. A follow-up spawns a **new** one-task agent receiving only the previous exchange (request + reply) **[User decision]**.
5. **Everyday-first app control (Win 10 + Linux):** Priority order: (1) Browser, (2) Spotify, (3) YouTube Music, (4) File Manager, (5) VS Code **[User decision]**, plus safe generic app launch/close, volume, and confirmation-gated `run_cli`.
6. **Hardware-aware first run:** First-run benchmark tests RAM, CPU cores, Vulkan GPU availability, and quick inference speed, picks a model tier, warns that local mode may be slow/imperfect, and recommends a cloud provider if nothing useful fits **[User decision]**.
7. **Bilingual EN / ES setting:** Active language setting (English or Spanish) drives STT language, system prompts, confirmation words (`yes`/`no` vs `sí`/`no`), and TTS voice **[User decision]**.
8. **Optional Ollama & cloud providers (opt-in only):** Local Ollama `/api/chat`, OpenAI-compatible, Google Gemini Interactions API, and Anthropic Messages API remain available behind explicit consent **[User decision / Author call]**.
9. **100% offline deterministic testability:** Full simulation pipeline (WAV input, `MockProvider`, mock `Platform`), UI unit tests (Vitest), and cross-platform E2E tests (`tauri-driver` + WebdriverIO) with zero live cloud calls or microphone required **[Author call]**.

### Non-Goals
- No always-open chat window or long-running multi-turn chat sessions **[User decision]**.
- No bundled Ollama server sidecar (too heavy at 1–2+ GB, port `11434` clashes, redundant daemon) **[Author call]**.
- No deep browser tab/DOM control via CDP in v1 (blocked on default profile by Chrome 136+, Edge, Brave — see §9) **[Author call]**.
- No Spotify Web API OAuth integration in v1 (requires Premium + developer OAuth setup) **[Author call]**.
- No telemetry, usage analytics, or cloud sync **[User decision]**.
- No macOS prebuilt `.dmg` in v1 (source tarball + `README-macOS.md` only, matching Agemir) **[Author call]**.

### Anti-Goals
- Never keep an LLM loaded in the always-on background listener process **[User decision]**.
- Never execute model-generated shell strings directly (`sh -c`, `cmd /c`, `powershell -c`) — every action uses typed, JSON-schema-validated tools **[User decision]**.
- Never write raw microphone audio to disk by default **[Author call]**.
- Never leak API keys, tokens, passwords, or card numbers into `argv`, logs, `audit.jsonl`, memory files, error buffers, or UI getters **[User decision / Agemir rule]**.
- Never introduce GPL-3.0 code (such as `espeak-ng` or `piper1-gpl`) into the MIT-licensed app binary without explicit user approval (see §9) **[Author call]**.
- Never silently push to GitHub or publish releases without user confirmation **[User decision]**.

---

## 3. Constraints

- **Target OSes:** Windows 10 22H2 x64 (MSVC toolchain) and Linux x86_64 (AppImage built on `ubuntu-22.04` for glibc `2.35` baseline + WebKitGTK `4.1`). Both are first-class in CI from day one **[User decision]**.
- **License target:** MIT (matching Agemir). Dependency licensing enforced by `cargo-deny` (`MIT`, `Apache-2.0`, `BSD-*`, `ISC`, `Unlicense`, `MPL-2.0` noted/reviewed). Model weights carry their own manifest license (Apache-2.0/MIT for LLMs; OpenRAIL-M / CC-BY-4.0 / OS-provided flagged in §9) **[Author call]**.
- **Compiler & code quality gates:**
  - `RUSTFLAGS=-D warnings`
  - `cargo clippy --all-targets -D warnings`
  - `cargo fmt --check`
  - `cargo deny check` (licenses, RustSec advisories, bans, sources)
  - Linux nightly ASan job for FFI crates (`llama-cpp-2`, `sherpa-onnx`) using matching Clang/LLVM runtime
  - Frontend: `tsc --noEmit`, ESLint, Vitest
- **Minimum Rust toolchain:** Rust `≥ 1.92` (required by Tauri `2.13`; also well above Rust `1.77.2` CVE-2024-24576 fix for Windows `.cmd`/`.bat` escaping).
- **Footprint targets (to verify by benchmark, not guaranteed):** Idle listener RAM `≤ 250 MB`, CPU `≤ 3%` on a 4-core machine during silence **[Author call]**.
- **No product code before approval:** No Cargo/Tauri/npm scaffolding until both this spec and the subsequent implementation plan are approved **[User decision]**.

---

## 4. Approaches Considered

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **A. Rust Backend + Tauri 2 (Svelte 5) + Embedded `llama.cpp`** | Rust workspace for audio, tools, memory, safety, platform backends, and `emi-agent` sidecar; Tauri 2 webview solely for setup wizard, settings, confirmation popup, and Jarvis orb overlay; `llama-cpp-2` embedded directly inside `emi-agent`. | Small installer vs bundled Ollama; memory safety for a 24/7 audio daemon; first-class Rust crates for D-Bus/MPRIS (`zbus`), WinRT/COM (`windows`), audio (`cpal`), JSON Schema (`jsonschema`); polished orb/wizard UI via web tech. Trade-off: WebView2 dependency on Win 10 (mostly pre-updated; `embedBootstrapper` / `offlineInstaller` option) and ~70–100+ MB AppImage due to WebKitGTK. | **Chosen [User decision]** |
| **B. Rust Backend + Native Rust UI (`Slint` / `egui`)** | Same Rust backend, no WebView. | Smaller binary and zero WebView2/WebKitGTK dependency, **but** building a polished Jarvis orb, animations, and responsive wizard/settings UI requires significantly more effort. | Rejected |
| **C. C11 Core + GTK4 (Agemir stack)** | Direct reuse of Agemir's C11 codebase and GTK4 UI. | Maximum code reuse with Agemir, **but** Windows WinRT GSMTC, COM `IShellLinkW`/`IAudioEndpointVolume`, and tray integration are painful in C; GTK4 on Windows is heavy to package; manual memory management is riskier for an always-on audio daemon. | Rejected |
| **Bundled Ollama Sidecar (sub-option)** | Ship `ollama serve` inside installer. | Easy `/api/chat` reuse, **but** adds 1–2+ GB (CUDA/ROCm/Vulkan runners), risks port `11434` clashes with existing installs, and leaves a second daemon to supervise. Kept as an **optional external provider** only. | Rejected |

### Explicit Differences from Agemir

| Dimension | Agemir | Agemir Assistant ("Emi") |
|---|---|---|
| Runtime model | Batch project-builder runs invoked by user | Always-on background listener + per-request spawned `emi-agent` |
| Core language | C11 (`-Wall -Wextra -Werror`, Meson) | Rust (`RUSTFLAGS=-D warnings`, `clippy -D warnings`, Cargo workspace) |
| Module layout | Large header-only files (`agent.h` 57 KB, `provider.h` 46 KB) | Proper modular crates and `.rs` files |
| Default LLM runtime | External local Ollama (`POST /api/chat`) | Embedded `llama.cpp` (`llama-cpp-2`, GGUF); Ollama stays optional |
| Model unloading | `keep_alive: 0` after task/stage | Process exit of `emi-agent` (OS reclaims 100% RAM); `keep_alive: 0` kept for Ollama provider |
| UI layer | GTK4 / gtkmm4 / libadwaita | Tauri 2 (Svelte 5 + Vite + TypeScript) + native OS tray |
| Session notes folder | `.agemir-codex/` (gitignored) | `.agemir-assistant/` (gitignored) |

**Reused directly from Agemir:** structured JSON-Schema-validated outputs, deterministic repair loop (bounded retries), `env_probe` PATH-scanning idea (without shell), unified HTTP provider contracts (Ollama `/api/chat`, Gemini Interactions `POST /v1beta/interactions` + `Api-Revision: 2026-05-20` with no `temperature`/`top_p`/`top_k`, OpenAI-compatible `/chat/completions` + `json_object` fallback, Anthropic `/v1/messages` with `output_config.format` and no `temperature`/`output_format`), `0600` credentials store + `[REDACTED]` scrubbing, offline simulation mode, no live cloud calls in CI, Linux AppImage + Windows build + macOS source tarball + `SHA256SUMS.txt` release pipeline.

---

## 5. Architecture & Component Contracts

### 5.1 Two-Process Runtime Topology **[Author call]**

```text
┌──────────────────────────────────────────────────────────────────────┐
│ Process 1: agemir-assistant (Tauri 2 Listener / Tray / UI)           │
│ Always running · NEVER loads an LLM                                  │
│                                                                      │
│  cpal (mic, 16kHz via rubato)                                        │
│    → Silero VAD (sherpa-onnx)                                        │
│    → Resident tiny multilingual wake ASR (sherpa-onnx Whisper tiny)  │
│    → Fuzzy Wake Matcher (normalized Levenshtein ≥ 0.8 + prefix)      │
│         │ (wake or 8s follow-up window)                              │
│         ▼                                                            │
│    Play short ack ("Yes?" / "¿Sí?")                                  │
│    Record until end-of-speech (0.8s silence, max 15s, RAM only)      │
│    Load benchmark-selected command ASR on demand → transcribe → drop │
│         │                                                            │
│         ▼ spawn sidecar (externalBin) + JSON-lines over stdio        │
│  ┌────────────────────────────────────────────────────────────────┐  │
│  │ Process 2: emi-agent (per-request ephemeral binary)            │  │
│  │  stdin:  {transcript, lang, prev_exchange, provider_cfg}       │  │
│  │  loads:  <config>/memory/*.md, date/time, OS, installed apps   │  │
│  │  runs:   bounded tool loop (≤6 steps, ≤2 repair retries/step)  │  │
│  │          via embedded llama.cpp (GBNF) or optional provider    │  │
│  │  stdout: status | confirm_request | tool_result | final (JSONL)│  │
│  │  stdin:  confirm_response (yes/no)                             │  │
│  │  writes: deterministic memory_ops + audit.jsonl                │  │
│  │  exits:  OS frees 100% of LLM RAM immediately                  │  │
│  └────────────────────────────────────────────────────────────────┘  │
│         │                                                            │
│         ▼                                                            │
│    TTS reply (sherpa-onnx / OS fallback) · Tray state · Orb overlay  │
│    Confirmation popup + voice yes/no · Mute/Kill hotkeys             │
│    8s follow-up window (new emi-agent w/ prev_exchange only)         │
└──────────────────────────────────────────────────────────────────────┘
```

### 5.2 Cargo Workspace & Frontend Layout **[Author call]**

| Crate / Dir | Responsibility | Key Dependencies |
|---|---|---|
| `crates/emi-core` | Config (`config.toml`), `models.toml` manifest, credentials resolver (`0600`), secret redactor, IPC JSONL message types, memory parser/writer/secret-filter, `audit.jsonl` writer, safety policy & allowlist/denylist, `Tool` trait + registry + JSON-Schema validation (`jsonschema`), agent loop, hardware tier selector | `serde`, `serde_json`, `toml`, `jsonschema` (`0.67`), `chrono`, `strsim` |
| `crates/emi-llm` | `LlmProvider` trait; `llama` feature = `llama-cpp-2` (`0.1.161`+, `common` + `sampler`) with `json_schema_to_grammar`; `ollama`, `openai`, `gemini`, `anthropic` over `reqwest` `0.13` (`rustls`); `MockProvider` (scripted JSON turns) | `llama-cpp-2` (optional feature), `reqwest`, `tokio`, `serde_json` |
| `crates/emi-speech` | Audio capture (`cpal` `0.18.x` + `rubato` `5.2.0`), hotplug/disconnect recovery; traits for `Vad`, `Asr`, `Tts`; `sherpa-onnx` `2.0.x` implementations; pure fuzzy wake matcher; WAV file source for offline simulation; OS TTS fallback (`tts` `0.26.3`) | `cpal`, `rubato`, `sherpa-onnx`, `hound`, `tts` (optional) |
| `crates/emi-platform` | `Platform` trait with `linux` (`zbus` MPRIS, `freedesktop-desktop-entry`, `gtk-launch`/`gio`, `open`, `wpctl`/`pactl`), `windows` (`windows` crate: GSMTC on MTA worker, `IShellLinkW` + `Get-StartApps`/`shell:AppsFolder`, `ShellExecuteW`, `EnumWindows`+`WM_CLOSE`, `IAudioEndpointVolume`), `mock` backend; `which` PATH probe; Trash helper | `zbus`, `freedesktop-desktop-entry`, `linicon`, `open`, `windows`, `which`, `dirs`/`directories`, Trash impl (see §9) |
| `crates/emi-agent` | Per-request binary (bundled as Tauri `externalBin`). Reads request on stdin, resolves API keys itself, runs `emi-core` agent loop, emits JSONL on stdout, handles `confirm_response`, exits cleanly | `emi-core`, `emi-llm`, `emi-platform` |
| `crates/emi-cli` | Headless test & power-user binary: `emi ask "<text>"`, `emi simulate --wav <file>`, `emi bench`, `emi enroll --wav <f1> ... <f5>` | `emi-core`, `emi-llm`, `emi-speech`, `emi-platform` |
| `app/src-tauri` | Tauri 2 listener/tray daemon, IPC bridge to UI, `emi-agent` process manager (via `std::process::Command` with `Stdio::piped()` + Drop kill-guard + hard timeout), single-instance, autostart, global shortcuts, orb overlay window | `tauri` (`2.13`), `tauri-plugin-autostart`, `tauri-plugin-single-instance`, `tauri-plugin-global-shortcut`, `emi-core`, `emi-speech`, `emi-platform` |
| `app/ui` | Svelte 5 + Vite + TypeScript frontend: First-Run Wizard, Settings, Confirmation Popup, Jarvis Orb Overlay | `svelte` 5, `vite`, `typescript`, `vitest`, `@testing-library/svelte` |

### 5.3 Speech Pipeline & Training-Free Wake Enrollment

- **Audio capture (`cpal` + `rubato`):** Default mic resampled to 16 kHz mono `f32`. Audio stays strictly in RAM ring buffers; never written to disk by default **[Author call]**. Stream error callback handles disconnect/hotplug by re-enumerating `host.input_devices()` and reopening default input (mitigates `cpal#373`).
- **Enrollment (5 takes) [User decision]:** Wizard prompts user to say their wake phrase (default `"OK Emi"`) 5 times. Each take runs through the **same** wake ASR model (`sherpa-onnx` Whisper tiny multilingual int8, ~103 MB). Normalized transcripts (lowercased, stripped punctuation, collapsed whitespace, diacritics normalized) are saved as `wake_variants: Vec<String>` in `config.toml` bound to the active device name.
- **Continuous listening [Author call / User decision]:**
  - Silero VAD (`silero_vad.onnx`, ~629 KB) gates speech segments.
  - Short utterance (`≤ 2.5 s`) runs through the resident tiny wake ASR.
  - **Wake matcher (pure Rust, unit-testable):** computes normalized Levenshtein similarity against every saved variant (default threshold `0.80`, configurable). Tests **both** the whole transcript (stand-alone `"OK Emi"`) **and** leading word prefixes (one-breath `"OK Emi pause Spotify"` → wakes and immediately passes remainder `"pause Spotify"` as command!).
- **Half-duplex mic gating & overlap policy [Author call]:** No acoustic echo cancellation (AEC) or barge-in in v1. Mic capture is paused while Emi speaks TTS (prevents self-triggering) and resumes immediately afterward for the 8 s follow-up window. While an `emi-agent` is actively running, new triggers play a brief busy tone and are ignored (use `Ctrl+Alt+K` / tray Kill to abort an in-flight task safely).
- **Command capture & ASR:** On wake without trailing command, play short acknowledgement (`"Yes?"` / `"¿Sí?"` pre-rendered or instant chime+TTS), then record until VAD detects `0.8 s` of silence (hard cap `15 s`). Load benchmark-selected command ASR (`tiny` ~103 MB / `base` ~160 MB / `small` ~374 MB int8 ONNX) on demand, transcribe with active `language` (`en` or `es`), and immediately drop the recognizer to free RAM.
- **Follow-up window (8 s) [User decision]:** After TTS finishes speaking Emi's reply, keep VAD open for `8 s` with no wake phrase required. If speech is detected, transcribe it and spawn a **new** `emi-agent` passing `prev_exchange: Some({ user, assistant })` (no full chat history).
- **Spoken replies (TTS) [User decision]:** See §9 for GPL-free TTS engine decision (`Supertonic 3` vs `Pocket TTS` vs `OS TTS` fallback). Voice confirmation listens briefly for localized yes/no (`yes`/`yeah`/`confirm`/`ok` vs `no`/`cancel`/`stop`; `sí`/`dale`/`confirma` vs `no`/`cancela`/`para`) while the confirmation popup is shown.

### 5.4 `emi-agent` IPC Protocol (JSON-Lines over stdio) **[Author call]**

- **Never pass transcript, memory, or secrets via `argv`.**
- Spawned via `std::process::Command` with `Stdio::piped()` resolved next to `current_exe()?.parent()` (handles Windows `.exe` and Linux AppImage `usr/bin` cleanly). A Rust `Drop` guard kills the child if the listener exits or hotkey fires.
- **Hard timeouts:** `120 s` local (`llama.cpp` / Ollama), `60 s` cloud.
- **Request (1st line on listener → agent `stdin`):**
  ```json
  {
    "type": "request",
    "id": "uuid-v4",
    "transcript": "pause Spotify",
    "language": "en",
    "prev_exchange": null,
    "provider": {
      "kind": "llama",
      "model_path": "/path/to/model.gguf",
      "base_url": null,
      "model": null,
      "n_ctx": 4096,
      "n_gpu_layers": 0
    }
  }
  ```
  *(No `api_key` field. `emi-agent` resolves keys directly from env vars or `0600` `credentials.toml`, mirroring Agemir.)*
- **Events (agent `stdout` → listener, one JSON object per line):**
  - `{"type":"status","phase":"loading_model|thinking|running_tool|saving_memory"}`
  - `{"type":"confirm_request","call_id":"...","tool":"move_to_trash","summary":"...","args":{...},"risk":"confirm"}`
  - `{"type":"tool_result","call_id":"...","tool":"...","ok":true,"summary":"..."}`
  - `{"type":"final","ok":true,"say":"Paused Spotify.","error":null}`
- **Confirmation reply (listener → agent `stdin`):**
  - `{"type":"confirm_response","call_id":"...","approved":true}` (timeout `20 s` = `approved: false`).

### 5.5 LLM Provider Layer (`emi-llm`) **[Author call]**

- **Default (`llama`):** Embedded `llama-cpp-2` (`0.1.161`+, features `common`, `sampler`). Uses `json_schema_to_grammar()` + `LlamaSampler::grammar()` (with `LlamaTokenDataArray` + `.apply()` workaround for `llama-cpp-rs#1007`). Explicitly disables thinking (`enable_thinking: false` / `/no_think`) for hybrid models so GBNF JSON stays clean.
- **Vulkan safety:** Do **not** statically require `vulkan-1.dll` / `libvulkan.so.1` in the default binary (missing loader aborts on machines without drivers; never bundle `vulkan-1.dll`). Use CPU-only default build for v1 OR runtime `dynamic-backends` / separate GPU worker probe (builder/user call tracked in §9).
- **Optional external providers (opt-in consent required for cloud):**
  - **Ollama:** `POST {base_url}/api/chat`, `format` JSON Schema, `think: false`, `keep_alive: 0` on finish.
  - **OpenAI-compatible:** `POST {base_url}/chat/completions`, `response_format: {type:"json_schema", strict:true}` with one-shot fallback to `json_object` on HTTP 400 (Agemir pattern).
  - **Google Gemini:** `POST {base_url}/v1beta/interactions`, `x-goog-api-key`, `Api-Revision: 2026-05-20`, `response_format` JSON Schema; **do NOT send `temperature`, `top_p`, or `top_k`**.
  - **Anthropic:** `POST {base_url}/v1/messages`, `x-api-key`, `anthropic-version: 2023-06-01`, `output_config.format`; **do NOT send `temperature` or `output_format`**.
- **Credentials & redaction:** Resolution order: provider env var (`OPENAI_API_KEY`, `GEMINI_API_KEY`, `ANTHROPIC_API_KEY`) → `AGEMIR_API_KEY` → sibling `0600` `credentials.toml` (atomic write + `chmod 0600` on POSIX; `%APPDATA%\AgemirAssistant\` on Windows). All diagnostics, errors, and audit records pass through `redact_secrets()`.

### 5.6 Candidate GGUF Model Manifest (`models.toml`) **[Author call — verified Apache-2.0]**

Pinned HTTPS URLs + SHA256 verification before loading; user may also import any local `.gguf` file.

| Tier | Hardware Heuristic | Recommended Default GGUF | Size | License | Notes |
|---|---|---|---|---|---|
| **Tier 1 (Small)** | 4–8 GB RAM, CPU-only | `Qwen/Qwen2.5-1.5B-Instruct-GGUF` (`qwen2.5-1.5b-instruct-q4_k_m.gguf`) | ~1.12 GB | **Apache-2.0** | Non-thinking instruct; predictable JSON/latency on slow hardware (warns user + suggests cloud option) |
| **Tier 2 (Medium)** | 8–16 GB RAM | `unsloth/Qwen3-4B-Instruct-2507-GGUF` (`Qwen3-4B-Instruct-2507-Q4_K_M.gguf`) | ~2.50 GB | **Apache-2.0** | Non-thinking pure instruct, 119 langs (EN+ES), strong tool calling |
| **Tier 3 (Large)** | 16+ GB RAM / Vulkan GPU | `Qwen/Qwen3-8B-GGUF` (`Qwen3-8B-Q4_K_M.gguf`) or `bartowski/Qwen2.5-7B-Instruct-GGUF` | ~5.03 / ~4.68 GB | **Apache-2.0** | Strong EN+ES + tool calling (`Qwen3-8B` with thinking disabled) |

*(Hashes in `docs/research/2026-12-28-stack-research.md` must be double-checked against Hugging Face LFS headers before pinning. Avoid `Qwen2.5-3B` [`qwen-research`], `Ministral-8B-2410` [MRL], `Gemma 3` [Gemma Terms], and `Llama 3.x` [Community License].)*

### 5.7 Agent Loop & Typed Tool Layer (`emi-core`, `emi-platform`)

- **Context injected into prompt:** Current local date/time, OS + version, active language (`en`/`es`), compact list of discovered apps, memory files (`≤ 8 KB` total), optional `prev_exchange` (follow-ups only).
- **Constrained model turn schema (flat, GBNF-safe):**
  ```json
  {
    "type": "object",
    "properties": {
      "kind": { "type": "string", "enum": ["call", "done"] },
      "tool": { "type": "string", "enum": ["", "<tool_names...>"] },
      "args": { "type": "object" },
      "say": { "type": "string" },
      "memory_ops": {
        "type": "array",
        "items": {
          "type": "object",
          "properties": {
            "op": { "type": "string", "enum": ["add", "replace", "remove"] },
            "file": { "type": "string", "enum": ["profile", "apps", "notes"] },
            "section": { "type": "string" },
            "text": { "type": "string" },
            "match": { "type": "string" }
          },
          "required": ["op", "file", "section", "text", "match"],
          "additionalProperties": false
        }
      }
    },
    "required": ["kind", "tool", "args", "say", "memory_ops"],
    "additionalProperties": false
  }
  ```
- **Validation & bounds:** After grammar-constrained decoding, Rust validates `args` against the chosen tool's own JSON Schema (`jsonschema` crate). Max **6 tool steps** and max **2 repair retries** per step (feeding exact validation error back). On exhaustion, Emi speaks an honest failure message.
- **Tool trait:** `name`, `description`, `args_schema`, `risk: Safe | Confirm | Blocked`, `run(args, &dyn Platform) -> ToolResult` (stdout/result capped at **4 KB**).

#### V1 Tool Catalog (Everyday Priority Order)

| Priority Area | Tool | Risk | Linux Backend | Windows 10 Backend |
|---|---|---|---|---|
| **Core / Apps** | `open_app(name)` | `Safe` | `.desktop` (`freedesktop-desktop-entry`) + `gtk-launch` / `gio launch` | Start Menu `.lnk` (`IShellLinkW`) + AppX (`Get-StartApps` / `shell:AppsFolder\<AUMID>`) |
| | `close_app(name, force)` | Graceful: `Safe` / Force: `Confirm` | `SIGTERM` → `SIGKILL` | `EnumWindows`+`WM_CLOSE` → `TerminateProcess` / `taskkill /f` |
| | `list_running_apps()` | `Safe` | `/proc` process/comm scan | Win32 `EnumWindows` + process names |
| | `set_volume(level_pct)` / `mute(bool)` | `Safe` | `wpctl` (PipeWire) / `pactl` fallback | COM `IAudioEndpointVolume` |
| **1. Browser** | `open_url(url)` | `Safe` (`http`/`https` only) | `open` (`xdg-open`) | `ShellExecuteW` (avoids `cmd /c start` `&` bug) |
| | `web_search(query)` | `Safe` | Opens default search URL | Opens default search URL |
| **2. Spotify** | `spotify_play_search(query)` | `Safe` | `xdg-open "spotify:search:<q>"` | `ShellExecuteW("spotify:search:<q>")` |
| **3. YT Music** | `ytmusic_search(query)` | `Safe` | `https://music.youtube.com/search?q=<q>` | Same |
| **2 & 3 Media** | `media_play_pause` / `next` / `previous` / `now_playing(player?)` | `Safe` | MPRIS2 over D-Bus (`zbus`), optional `player: "auto"|"spotify"|"browser"|"ytmusic"` (default `"auto"`: playing > Spotify > active browser media; skips empty/ghost nodes) | WinRT GSMTC (`windows` crate, **MTA worker thread**), same `player` selector |
| **4. Files** | `open_folder(known_name_or_rel)` | `Safe` (under home) | `open` | `ShellExecuteW` |
| | `find_files(query, folder)` | `Safe` (bounded, under home) | Bounded recursive walk | Bounded recursive walk |
| | `create_folder(path)` | `Safe` (under home) | `std::fs::create_dir_all` | Same |
| | `rename_path(from, to)` | `Confirm` (under home) | `std::fs::rename` (no overwrite) | Same |
| | `move_to_trash(path)` | `Confirm` (under home) | Freedesktop Trash 1.0 (see §9 re: `trash` crate) | Windows Recycle Bin (`IFileOperation`/`SHFileOperationW` or fork) |
| **5. VS Code** | `vscode_open(path, line?)` | `Safe` (under home) | `code -g path:line` (no shell) | `code` / `code.cmd` (Rust ≥ 1.77.2 safe escaping) |
| **CLI Escape Hatch** | `run_cli(program, args[])` | `Confirm` (unless exact `(program, args)` in allowlist); denylist = `Blocked` | `which` PATH probe + `std::process::Command` (no `sh`), `cwd` inside home, `30 s` timeout | `which` (`PATHEXT`) + `std::process::Command` (no `cmd.exe`), `cwd` inside home, `30 s` timeout |

- **Path safety invariant:** All file tools canonicalize paths and reject anything resolving outside the user's home directory (prevents `..` traversal and symlink escape). `run_cli` defaults `cwd` to home and rejects explicit `cwd` outside home.
- **Hard denylist (`Blocked`):** `dd`, `mkfs*`, `format`, `diskpart`, `fdisk`, `parted`, `rm` with recursive flag targeting `/` or home root, `del /s` on drive/home root. `shutdown`/`reboot`/`poweroff` = `Confirm`.
- **Allowlist safety [Author call]:** User allowlist matches **exact `(program, args)`** by default (no prefix auto-approval for shells/interpreters like `python`, `node`, `bash`, `sh`, `powershell`, `cmd`, or `git`), preventing flag-smuggling bypasses (e.g., remembering `python -c` won't silently approve arbitrary code later).
- **Unknown CLI tools [User decision]:** Allowed **only after explicit confirmation** (voice or click), with option in popup/Settings to save that exact command to the user allowlist.

### 5.8 Memory Format (`<config>/memory/`) **[Author call]**

- **Files & caps (total injected `≤ 8 KB`):**
  - `profile.md` (`≤ 2 KB`) — user name, preferences, language notes.
  - `apps.md` (`≤ 2 KB`) — custom app aliases (e.g., `"music" -> Spotify`).
  - `notes.md` (`≤ 3 KB`) — user-requested remembered facts.
  - `recent.md` (`≤ 1 KB`) — last **10** one-line interaction summaries, FIFO, **written deterministically by Rust** (not the model).
- **Format (human-editable, parsed tolerantly):**
  ```markdown
  ## Preferences
  - Prefers Spotify for music playback (2026-12-28)
  ```
  Each bullet `≤ 200` chars.
- **Update rules:** Model only proposes `memory_ops` (`add` / `replace` / `remove` on `profile` / `apps` / `notes`). Rust applies them deterministically, skips duplicates, runs a **secret filter** (regex rejection for API keys, bearer tokens, passwords, private keys, 13–19 digit Luhn card numbers), and prunes oldest bullets in `notes.md` on overflow (logging the prune event to `audit.jsonl`).

### 5.9 Safety, Privacy & Indicators

- **Audit log (`<config>/audit.jsonl`):** Append-only JSONL recording timestamp, request ID, tool name, **redacted** args, risk level, `confirmed: bool`, exit/result status, and duration.
- **Confirmation flow [User decision]:** Risky or unknown actions emit `confirm_request`. Listener plays chime, speaks summary (e.g., *"Move report.pdf to trash? Say yes or no, or click."*), opens compact confirmation popup, and accepts **either** voice response or button click. Timeout `20 s` = deny.
- **Mute & kill controls [Author call]:** Tray menu toggles Mute and Kill Active Agent. Global hotkeys `Ctrl+Alt+M` (mute) and `Ctrl+Alt+K` (kill) via `tauri-plugin-global-shortcut` (works on Windows & X11; **Wayland limitation:** compositor shortcut invoking `agemir-assistant --mute` / `--kill` via single-instance, plus tray menu always available).
- **Visible indicators [Author call]:** Tray icon reflects state (`idle`, `listening`, `thinking`, `acting`, `muted`). Compact frameless **Jarvis Orb Overlay** window appears only while active (listening / thinking / speaking / confirming) and hides when idle.
- **Privacy defaults [User decision / Author call]:** Offline by default. No telemetry. Cloud providers require a one-time **consent dialog** clearly stating that voice transcripts and memory context (up to 8 KB) are sent to the chosen provider. Model downloads come exclusively from pinned HTTPS URLs in `models.toml` with SHA256 verification before use.

### 5.10 First-Run Wizard, Settings & Autostart

1. Welcome + **local-mode disclaimer** (explains slow speed / imperfection on weak PCs) **[User decision]**.
2. Language (`English` / `Español`).
3. Microphone picker + live level meter.
4. **Hardware benchmark [Author call]:** Pre-download check inspects total/available RAM, logical CPU cores, SIMD (AVX2/SSE4.2), Vulkan loader presence, and a ~1 s CPU memory-bandwidth microbenchmark (no bundled probe GGUF). Non-overlapping tier mapping:
   - `< 6 GB` total RAM (or `< 3 GB` available) → **recommend cloud provider** (still lets user opt into Tier 1 with slow-mode warning).
   - `6.0–9.9 GB` total RAM → **Tier 1** (`Qwen2.5-1.5B-Instruct`) + command ASR `tiny`.
   - `10.0–15.9 GB` total RAM → **Tier 2** (`Qwen3-4B-Instruct-2507`) + command ASR `base`.
   - `≥ 16 GB` total RAM → **Tier 3** (`Qwen3-8B` / `Qwen2.5-7B-Instruct`) + command ASR `small`.
   *(After downloading the chosen GGUF, wizard optionally runs a short tokens/s sanity check; if `< 3 tok/s`, prompts user to downgrade tier or switch to cloud.)*
5. Tier recommendation (`Tier 1/2/3`) **or** cloud-provider recommendation if machine cannot run Tier 1 usefully **[User decision]**.
6. Model download (shows exact sizes + SHA256 check + progress) or **Import local `.gguf`**.
7. **Wake-phrase enrollment:** 5 spoken takes of user's phrase (default `"OK Emi"`), displaying each transcript so user can verify/redo **[User decision]**.
8. Voice (TTS) choice + `"Test voice"` button.
9. Autostart toggle (`tauri-plugin-autostart`: XDG `~/.config/autostart/*.desktop` on Linux, `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run` on Windows).

Settings page allows re-running any wizard step, editing wake variants / fuzzy threshold, toggling cloud/Ollama providers (with write-only password field), managing the `run_cli` allowlist, viewing `audit.jsonl`, and opening/editing `<config>/memory/`.

### 5.11 Testing, Quality Gates & Release Pipeline

- **Unit tests:** Pure Rust tests with `MockProvider`, mock `Platform`, fake `Vad`/`Asr`/`Tts`, temp-dir memory & secret-filter tests, wake-matcher fuzz/prefix tests, path-traversal & denylist tests.
- **Simulation mode:** `emi-cli simulate --wav sample.wav` and `agemir-assistant --simulate` run the full pipeline without a microphone or live LLM (using WAV input, `MockProvider`, mock `Platform`).
- **UI tests:** Vitest + `@testing-library/svelte` mocking `@tauri-apps/api/core` `invoke` for wizard steps, confirmation popup, orb states, and settings.
- **E2E tests:** WebdriverIO + `tauri-driver` on Linux (`xvfb-run` + `webkit2gtk-driver`) and Windows (`msedgedriver.exe` matching WebView2 version via `autoDownloadEdgeDriver` / `msedgedriver-tool`).
- **No live cloud calls in CI.** Real-model smoke test is an opt-in manual/scheduled job.
- **CI Matrix (GitHub Actions, day one):**
  - `ubuntu-22.04` (glibc 2.35 baseline, WebKitGTK 4.1, `libayatana-appindicator3-dev`, `libasound2-dev`/`libpipewire-0.3-dev`) → clippy, fmt, deny, unit/sim tests, Vitest, E2E, AppImage smoke (`xvfb-run`, `WEBKIT_DISABLE_DMABUF_RENDERER=1` fallback).
  - `windows-latest` (MSVC, CMake, LLVM/`libclang`) → clippy, fmt, unit/sim tests, Vitest, E2E, NSIS build + DLL presence smoke check.
  - Linux nightly job: ASan (`-Zsanitizer=address -Zbuild-std`) on FFI crates with matching Clang/LLVM runtime.
- **Packaging details (verified R4 pitfalls):**
  - `externalBin: ["binaries/emi-agent"]` with target-triple filenames (`emi-agent-x86_64-unknown-linux-gnu` with `chmod +x`, `emi-agent-x86_64-pc-windows-msvc.exe`).
  - Companion DLLs/SOs placed in `bundle.resources` via map syntax (`{"binaries/msvc_dlls/*.dll": "."}`), **never** in `externalBin`.
  - Enable `bundle.windows.bundleVCRuntime: true`.
  - Clean stale cached sidecar before NSIS rebuild (`tauri#15134`).
  - Sidecar writes only to OS config/data/cache dirs (AppImage `$APPDIR` is read-only).
- **Release artifacts (on tag, after user approval):**
  - `Agemir-Assistant-<ver>-x86_64.AppImage`
  - `Agemir-Assistant-<ver>-x86_64-setup.exe` (NSIS)
  - `Agemir-Assistant-<ver>-macos-source.tar.gz` (+ `README-macOS.md`, no `.dmg`)
  - `SHA256SUMS.txt`

---

## 6. Calls Made by Design Author (Reviewable Defaults)

1. **Two-process split (`agemir-assistant` + `emi-agent`):** Guarantees zero LLM RAM residency in the always-on daemon via OS process exit, isolates crashes/hangs, and matches the brief's kill-switch requirement.
2. **Svelte 5 + Vite + TypeScript (SPA) inside Tauri 2:** Minimal runtime overhead, crisp reactivity for the wizard/orb, first-class Vitest support.
3. **`std::process::Command` over `tauri-plugin-shell` for `emi-agent`:** Needed for clean raw JSON-lines stdin/stdout framing, `confirm_response` duplex IPC, and reliable kill/Drop-guard lifecycle.
4. **Resident tiny wake ASR (`sherpa-onnx` Whisper tiny int8, ~103 MB) + on-demand command ASR:** Satisfies user's zero-training 5-take transcript enrollment for both EN and ES without requiring separate KWS models (which lack Spanish in `sherpa-onnx`).
5. **Ack utterance (`"Yes?"` / `"¿Sí?"`) before command recording:** Masks cold-load/transcription latency Jarvis-style while keeping idle RAM low.
6. **Non-thinking instruct defaults (`Qwen2.5-1.5B-Instruct`, `Qwen3-4B-Instruct-2507`, `Qwen3-8B` w/ thinking disabled / `Qwen2.5-7B-Instruct`):** Avoids `<think>` tag interference with GBNF JSON-schema grammars; all Apache-2.0.
7. **Defer deep browser CDP & Spotify Web API to post-v1:** Chrome 136+ blocks default-profile CDP; Spotify Web API requires OAuth + Premium. MPRIS/GSMTC + URI/URL schemes cover everyday media & browser needs with zero setup.
8. **Direct `ShellExecuteW` on Windows instead of `open` crate:** Avoids historical `cmd /c start` URL `&` parsing bugs.
9. **WinRT GSMTC on dedicated MTA worker thread:** Prevents STA UI-thread async deadlocks on Windows 10.
10. **Strict `0600` credentials file + secret regex filter on memory:** Mirrors Agemir's cross-platform security model without adding OS keychain native deps in v1.
11. **`embedBootstrapper` (~1.8 MB) as default NSIS `webviewInstallMode`:** Most Win 10 22H2 devices already have Evergreen WebView2 via Windows Update; avoids bloating the installer by 127 MB unless an offline installer variant is requested (§9).
12. **Global hotkeys `Ctrl+Alt+M` (mute) and `Ctrl+Alt+K` (kill) with Wayland CLI fallback (`--mute`, `--kill`):** Covers Windows/X11 natively and gives Wayland users a clean compositor-binding path.

---

## 7. What Is Left to the Builder

- Exact internal module decomposition inside each Rust crate (`emi-core`, `emi-llm`, `emi-speech`, `emi-platform`).
- Exact Svelte component structure, CSS theme, and Jarvis orb visual animation design.
- Pinning exact latest patch versions (`zbus`, `windows`, `cargo-deny`, `tauri-plugin-single-instance`) and verifying `fixedVersion` vs `fixedRuntime` key if ever used in Tauri `2.13`.
- Exact Hugging Face LFS SHA256 verification and `models.toml` download retry/resume logic.
- Exact `llama-cpp-2` Cargo feature flags (`common` default in `0.1.162`, `sampler` in `0.1.161`) when resolving the crate version in `Cargo.lock`.
- Supertonic 3 `ñ` NFKD normalization test coverage if Supertonic 3 is selected.

---

## 8. Builder Check Findings

A fresh `research` subagent reviewed this spec using `builder-check-prompt.md` and raised 7 ranked questions (plus confirmed the Gemini Interactions API details in §4/§5.5). Triaged as follows:

- **Settled as `[Author call]` (updated in §5 above):**
  - *Pre-download benchmark & non-overlapping thresholds* (§5.10 step 4): RAM + CPU + SIMD + Vulkan + ~1 s memory-bandwidth microbenchmark, `< 6 GB` → cloud recommendation, `6–9.9` / `10–15.9` / `≥ 16 GB` tiers, post-download `< 3 tok/s` downgrade prompt.
  - *Overlapping requests & TTS-time mic input* (§5.3): half-duplex (mute mic during TTS, no AEC/barge-in in v1), busy tone / ignore overlapping triggers while `emi-agent` is running (abort only via `Ctrl+Alt+K` / tray Kill).
  - *`run_cli` allowlist & `cwd` scope* (§5.7): exact `(program, args)` allowlist matching (no prefix bypass for interpreters/shells), `cwd` restricted inside home.
  - *Media control target player* (§5.7): optional `player: "auto"|"spotify"|"browser"|"ytmusic"` enum parameter with deterministic priority & ghost-node filtering.
- **Escalated to user in §9 below ("theirs" pile):**
  - Speech model delivery (bundle in installer vs. first-run download via `models.toml`) — §9 #7.
  - Cloud fallback scope on weak hardware (LLM-only vs. also cloud STT/TTS) — §9 #8.
  - UI localization scope (EN/ES UI chrome vs. English-only UI in v1) — §9 #9.

---

## 9. Open Questions & Research Conflicts (For User Review)

1. **TTS engine & license conflict (Research flag — R1):**
   - `OHF-Voice/piper1-gpl` and `espeak-ng` are **GPL-3.0**, and **Kokoro-82M Spanish** relies on `espeak-ng` (GPL-3.0). `sherpa-onnx` v2.0 removed `espeak-ng` to stay Apache-2.0.
   - **Recommended GPL-free option:** **Supertonic 3** inside `sherpa-onnx` v2 — G2P-free, 31 langs incl. EN+ES, ~132 MB int8 tarball, MIT sample code / **OpenRAIL-M** model weights (commercial OK with responsible-AI restrictions). Fallback: OS native TTS (`tts` crate, MIT, robotic, 0 MB).
   - **Question:** Is **OpenRAIL-M** acceptable for the downloadable Supertonic 3 TTS weights (while our app code stays MIT), or do you strictly want Apache-2.0/MIT-only weights (which would mean building a custom non-GPL Spanish lexicon for Kokoro-82M or defaulting to OS voices)?
2. **Windows NSIS WebView2 bundling (`webviewInstallMode` — R4):**
   - `embedBootstrapper` adds ~1.8 MB (requires internet only if Win 10 lacks WebView2, rare on updated 22H2); `offlineInstaller` adds ~127 MB (100% offline install).
   - **Question:** Stick with `embedBootstrapper` (~1.8 MB) or ship the larger `offlineInstaller` (~127 MB)?
3. **Vulkan GPU support in v1 (Research flag — R2):**
   - A single statically linked Vulkan build aborts on PCs missing `vulkan-1.dll` / `libvulkan.so.1`. Options: (a) ship **CPU-only** `emi-agent` in v1 for maximum Windows 10 compatibility, (b) use `llama-cpp-2`'s `dynamic-backends` / ship a second optional Vulkan backend binary probed at startup.
   - **Question:** CPU-only for v1 (simpler, works everywhere), or include optional Vulkan backend loading in v1?
4. **Wake-phrase + ASR crate choice (`sherpa-onnx` Whisper ONNX vs `whisper-rs` — R1):**
   - `sherpa-onnx` Whisper ONNX gives a single unified crate (VAD + ASR + TTS, no CMake/Clang needed) at larger disk size (tiny int8 ~103 MB, base ~160 MB, small ~374 MB).
   - `whisper-rs` (`whisper.cpp`) uses smaller `q5_1` models (31 / 57 / 181 MiB) and supports Vulkan, at the cost of a second CMake+Clang/MSVC build dependency.
   - **Default call:** `sherpa-onnx` all-in-one to reduce build/packaging complexity. Confirm or switch to `whisper-rs`?
5. **`trash` crate maintenance status (Research flag — R3 + R4):**
   - `trash` `5.4.2` (MIT) is marked **UNMAINTAINED** on crates.io and will trigger `cargo-deny` advisory warnings.
   - **Default call:** Either implement a small native Trash helper (`IFileOperation`/`SHFileOperationW` on Windows + Freedesktop Trash 1.0 on Linux) OR explicitly allow `trash` in `deny.toml`. Which do you prefer?
6. **MPL-2.0 crates on Linux (`freedesktop-desktop-entry`, `linicon` — R3):**
   - File-level weak copyleft, compatible with an MIT app when unmodified. Confirm it's OK to allow `MPL-2.0` in `deny.toml`?
7. **Speech model delivery — bundled vs. first-run download (Builder check #1):**
   - Non-LLM speech models total ~235–510 MB (Silero VAD ~629 KB, wake Whisper tiny ~103 MB, command Whisper base/small ~160–374 MB, Supertonic 3 TTS ~132 MB).
   - **Options:** (a) Bundle only Silero VAD (~629 KB) and download Whisper + TTS on first run via `models.toml` (small installer, needs internet once on first run), (b) Bundle VAD + Whisper tiny + TTS (~235 MB extra installer size so wake enrollment works 100% offline immediately), downloading only larger command ASR/LLMs. Which do you prefer?
8. **Cloud fallback scope on weak hardware (Builder check #4):**
   - When a weak PC chooses a cloud provider, should **only the LLM** be remote (speech stays local — still needs ~100–250 MB RAM for VAD + Whisper tiny + OS TTS), or should v1 also allow optional **cloud STT/TTS** (changes `emi-speech` traits and privacy consent to cover audio)?
9. **UI localization scope (Builder check #7):**
   - Should the EN/ES language setting also translate the **desktop UI** (wizard, settings, confirmation popup, tray menu) in v1, or keep UI chrome English-only in v1 while speech/prompts/confirmations/TTS follow EN/ES?
