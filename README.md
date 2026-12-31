<p align="center">
  <img src="assets/brand/emi-logo.svg" alt="Emi — Agemir Assistant" width="220" />
</p>

# Agemir Assistant ("Emi")

**[English](#english)** | **[Español](#español)**

Local-first, privacy-first bilingual (**EN / ES**) voice-activated desktop assistant for **Linux x86_64** and **Windows 10 (22H2 x64)**, built with a Rust workspace backend, an ephemeral CPU-only `llama.cpp` sidecar (`emi-agent`), and a Tauri 2 + Svelte 5 UI.

---

<a id="english"></a>
## English

> [!NOTE]
> **Current Status (Foundation Milestone):** The core Rust architecture, IPC protocol, security primitives, Svelte 5 UI, offline simulation pipeline (`--simulate` / `emi-cli`), and packaging/CI workflows are implemented and tested. Wiring the live `cpal`/`SpeechPipeline` background microphone loop and real `sherpa-onnx` wake enrollment inside `app/src-tauri` is the next milestone before tagging a public `v1.0` release.

### Features

- **Zero-setup local voice assistant:** Single installer per OS (Linux AppImage, Windows NSIS `setup.exe`) with embedded `llama.cpp` — no separate Ollama, Python, or Node.js runtime required.
- **Training-free wake enrollment:** Say your chosen wake phrase (default `"OK Emi"`) 5 times; transcripts are stored per mic and matched fuzzily against Silero VAD-gated speech.
- **One-task ephemeral agent (`emi-agent`):** Every voice command spawns a fresh `emi-agent` process that loads the model, runs bounded schema-validated tool calls, updates Markdown memory and `audit.jsonl`, and exits so the OS frees 100% of LLM RAM immediately.
- **Everyday app control (Linux + Windows 10):** Browser URLs/search, Spotify search & MPRIS/GSMTC playback, YouTube Music search, file operations restricted to your home directory (with native Freedesktop Trash / Windows Recycle Bin), VS Code open, volume/mute, graceful/forced app close, and confirmation-gated `run_cli`.
- **Hardware-aware first-run wizard:** Benchmarks RAM, CPU cores, SIMD flags, and memory bandwidth, warns when local CPU inference may be slow, recommends Tier 1–3 GGUF models (or cloud when RAM is tight), and verifies SHA256 digests on every download.
- **Bilingual EN / ES:** One language setting drives UI chrome, tray menu, system prompts, STT language, localized confirmation words (`yes`/`no` vs `sí`/`no`), and TTS voice.
- **Opt-in Ollama & cloud providers:** Local Ollama (`/api/chat`), OpenAI-compatible, Google Gemini Interactions API, and Anthropic Messages API are available behind explicit data-sharing consent.
- **100% offline deterministic testing:** Full simulation pipeline (`emi-cli` + `--simulate`), Vitest UI tests, and `tauri-driver` + WebdriverIO E2E smoke tests with zero live cloud calls or microphone required.

### Architecture Overview

```text
Process 1: agemir-assistant (Tauri 2 listener / tray / UI — never loads an LLM)
  ├─ cpal + rubato (16 kHz mono, RAM only) → Silero VAD → wake ASR → fuzzy matcher
  ├─ Tray icon (idle/listening/thinking/acting/muted) + frameless Jarvis Orb overlay
  ├─ Hotkeys: Ctrl+Alt+M (mute), Ctrl+Alt+K (kill active agent)
  └─ spawns Process 2 per request via std::process::Command (JSONL over stdio)
       └─ emi-agent (ephemeral sidecar)
            ├─ reads request + resolves API keys from env / 0600 credentials.toml
            ├─ injects memory/*.md (<= 8 KB), OS, date/time, installed apps
            ├─ bounded tool loop (<= 6 steps, <= 2 repair retries/step)
            ├─ CPU-only llama-cpp-2 (GBNF) or optional Ollama / cloud HTTP provider
            └─ writes deterministic memory_ops + audit.jsonl, then exits (RAM freed)
```

| Path | Responsibility |
|---|---|
| `crates/emi-core` | Config (`config.toml`), `assets/models.toml` manifest, `0600` credentials, secret redaction, IPC JSONL types, Markdown memory & secret filter, `audit.jsonl`, safety policy, tool registry & `jsonschema` validation, agent loop, hardware benchmark |
| `crates/emi-llm` | `TurnModel` trait, optional CPU-only `llama-cpp-2` (`llama` feature), HTTP providers (`ollama`, `openai`, `gemini`, `anthropic`), `MockProvider` |
| `crates/emi-speech` | `cpal` + `rubato` capture, fuzzy wake matcher, optional `sherpa-onnx` v2 adapters (`sherpa`), optional OS TTS fallback (`os-tts`), WAV loader & offline fakes |
| `crates/emi-platform` | `DesktopBackend` trait with Linux (`zbus` MPRIS, `.desktop`, PipeWire/PulseAudio, native Trash), Windows (`windows` WinRT GSMTC, COM, Recycle Bin), and `MockPlatform` |
| `crates/emi-agent` | Ephemeral per-request JSONL sidecar binary (`externalBin`, default `llama` feature) |
| `crates/emi-cli` | Headless CLI (`ask`, `simulate`, `bench`, `enroll`) |
| `app/src-tauri` | Tauri 2 daemon, tray, single-instance flag forwarding, global shortcuts, HTTPS-only SHA256 model downloader, `AgentRunner` Drop kill-guard, 16 redacted IPC commands |
| `app/ui` | Svelte 5 + Vite + TypeScript SPA (9-step Wizard, Settings, `CloudConsentModal`, `ConfirmPopup`, `OrbOverlay`) |
| `packaging/` | Sidecar staging scripts (`linux/stage-sidecar.sh`, `windows/stage-sidecar.ps1`) and `macos/README-macOS.md` |
| `e2e/` | WebdriverIO + `tauri-driver` smoke tests |

### Privacy & Security Guarantees

- **Offline by default, zero telemetry:** No cloud requests occur unless you opt in to a cloud provider and accept the consent dialog explaining that voice transcripts and up to 8 KB of memory context leave the device.
- **No raw audio on disk:** Microphone buffers stay in RAM only.
- **Write-only credentials & zero `argv` secrets:** API keys are resolved by `emi-agent` from environment variables or POSIX `0600` `credentials.toml`, never passed via `argv`, never returned by `get_config`, and scrubbed from logs, errors, and `audit.jsonl`.
- **Memory secret filter:** Writes to `profile.md`, `apps.md`, and `notes.md` reject detected API keys, tokens, passwords, private keys, and card numbers; `recent.md` is managed deterministically by Rust (FIFO, max 10 entries / 1 KB).
- **Safe tool execution:** No `sh -c` / `cmd /c` shell evaluation; file tools canonicalize paths and stay inside your home directory; hard denylist blocks destructive disk/root commands; `run_cli` requires confirmation unless an exact `(program, args)` entry is allowlisted; confirmation popups auto-deny after 20 s.
- **Verified downloads:** `assets/models.toml` pins HTTPS URLs, exact byte sizes, and SHA256 digests verified before atomic rename (HTTP redirects are rejected).

### Downloads & Building from Source

Release artifacts (tagged `v*`) are produced via `.github/workflows/release.yml`:

- **Linux:** `Agemir-Assistant-<ver>-x86_64.AppImage` — runs on **any modern x86_64 Linux distro** (Fedora, Ubuntu 22.04+, Debian 12+, Arch, openSUSE, Linux Mint, etc.). It is intentionally built against a conservative `glibc 2.35+` baseline (with WebKitGTK `4.1` bundled) so a single binary works on both brand-new distros (such as Fedora 45) and older ones without `GLIBC_* not found` errors (requires `libfuse2` or `APPIMAGE_EXTRACT_AND_RUN=1`).
- **Windows:** `Agemir-Assistant-<ver>-x86_64-setup.exe` (NSIS installer, MSVC, `embedBootstrapper` WebView2, `bundleVCRuntime: true`)
- **macOS:** `Agemir-Assistant-<ver>-macos-source.tar.gz` + `README-macOS.md` *(no prebuilt `.dmg` in v1 — see [packaging/macos/README-macOS.md](packaging/macos/README-macOS.md))*
- **Integrity:** Verify downloads against `SHA256SUMS.txt`.

#### Build Prerequisites

- Rust `>= 1.92` (`rustfmt`, `clippy`), Node.js `22+`, CMake, Clang / `libclang`
- **Linux:**
  - **Fedora:** `cmake`, `clang`, `clang-devel`, `webkit2gtk4.1-devel`, `libayatana-appindicator-gtk3-devel`, `alsa-lib-devel`, `pipewire-devel`, `librsvg2-devel`, `libxdo-devel`, `openssl-devel`, `speech-dispatcher-devel` (for `--features os-tts`)
  - **Debian / Ubuntu:** `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `libasound2-dev`, `libpipewire-0.3-dev`, `librsvg2-dev`, `libxdo-dev`, `libssl-dev`, `libspeechd-dev` (for `--features os-tts`), `cmake`, `clang`, `libclang-dev`
- **Windows 10 x64:** MSVC Build Tools, CMake, LLVM (`LIBCLANG_PATH=C:\Program Files\LLVM\bin`)

#### Build & Stage Steps

```bash
# 1. Build Svelte 5 UI into app/ui/dist
(cd app/ui && npm ci && npm run build)

# 2. Stage ephemeral emi-agent sidecar (cleans stale sidecar caches)
# Linux / macOS:
bash packaging/linux/stage-sidecar.sh --release
# Windows (PowerShell):
pwsh packaging/windows/stage-sidecar.ps1 -Profile release

# 3. Bundle installer (from app/)
cd app
npx --yes @tauri-apps/cli@2 build --bundles appimage   # Linux
npx --yes @tauri-apps/cli@2 build --bundles nsis       # Windows
```

### Wayland Notes (Linux)

- **DMA-BUF renderer guard:** `app/src-tauri/src/main.rs` automatically sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` when `WAYLAND_DISPLAY` is set and the variable is unset, avoiding blank WebKitGTK windows on Wayland/NVIDIA setups.
- **Global shortcuts:** `tauri-plugin-global-shortcut` works on Windows and X11, but native Wayland does not yet expose global shortcuts through it. Bind compositor shortcuts to single-instance flags instead:
  - `agemir-assistant --mute` (toggle microphone mute)
  - `agemir-assistant --kill` (abort active `emi-agent`)
  - `agemir-assistant --settings` (show main window)
- **System tray on stock GNOME:** Install the *AppIndicator and KStatusNotifierItem Support* extension so the tray icon appears.

### EN / ES Localization

Switch between **English** and **Español** in Wizard Step 2 or **Settings → Language**. Localization updates the UI immediately (key parity verified at TypeScript compile time and via Vitest), tray menu labels, agent prompts, speech recognition language, confirmation words, and TTS voice selection.

### Testing & Simulation Mode

Run the full local verification suite:

```bash
bash packaging/linux/stage-sidecar.sh --debug
cargo fmt --check
RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
(cd app/ui && npm run check && npm run lint && npm test -- --run && npm run build)
```

Headless CLI and offline simulation:

```bash
cargo run -p emi-cli -- bench
cargo run -p emi-cli -- ask "pause Spotify" --mock-script script.json --mock-platform
cargo run -p emi-cli -- simulate --wav sample.wav --mock-script script.json
cargo run -p emi-cli -- enroll --wav t1.wav t2.wav t3.wav t4.wav t5.wav --mock-transcripts "ok emi|ok emi|ok emi|ok emi|ok emi"
```

Desktop UI simulation & E2E smoke tests (`tauri-driver` + `WebKitWebDriver` / `msedgedriver.exe`):

```bash
cargo build -p agemir-assistant
./target/debug/agemir-assistant --simulate --settings

# Linux headless E2E (uses an isolated temporary AGEMIR_CONFIG_DIR)
xvfb-run -a bash -c 'cd e2e && npm install && npm test'
```

AddressSanitizer checks run via `.github/workflows/asan.yml` on Linux nightly (`-Zsanitizer=address -Zbuild-std` with matching Clang/LLVM runtime).

### Licenses

- **Application & workspace crates:** **MIT** (see [LICENSE](LICENSE)).
- **Dependency policy:** Enforced strictly via `cargo deny check` (`deny.toml`) — allows permissive licenses plus unmodified `MPL-2.0` Linux desktop crates; **GPL-3.0 / AGPL are denied** (no `espeak-ng` or `piper1-gpl`).
- **Downloadable model weights** (see [assets/models.toml](assets/models.toml)):
  - Silero VAD, Whisper int8 ONNX (`tiny`/`base`/`small`), Qwen GGUF tiers 1–3: **Apache-2.0**
  - Supertonic 3 TTS int8 weights: **OpenRAIL-M**

---

<a id="español"></a>
## Español

> [!NOTE]
> **Estado actual (Hito de base):** La arquitectura central en Rust, el protocolo IPC, las primitivas de seguridad, la interfaz en Svelte 5, la simulación offline (`--simulate` / `emi-cli`) y los pipelines de empaquetado/CI están implementados y probados. Integrar el bucle en vivo del micrófono (`cpal`/`SpeechPipeline`) y el registro real de activación con `sherpa-onnx` dentro de `app/src-tauri` es el siguiente hito antes de publicar la etiqueta `v1.0`.

### Características

- **Asistente de voz local sin configuración compleja:** Un único instalador por sistema operativo (AppImage en Linux, `setup.exe` NSIS en Windows) con `llama.cpp` integrado — sin necesidad de Ollama, Python ni Node.js.
- **Activación sin entrenamiento:** Pronuncia tu frase de activación (por defecto `"OK Emi"`) 5 veces; las transcripciones se guardan por micrófono y se comparan de forma difusa tras Silero VAD.
- **Agente efímero de una sola tarea (`emi-agent`):** Cada orden lanza un proceso nuevo que carga el modelo, ejecuta herramientas validadas por JSON Schema, actualiza la memoria en Markdown y `audit.jsonl`, y se cierra para liberar el 100% de la RAM del LLM.
- **Control cotidiano (Linux + Windows 10):** Navegador, búsqueda/control de Spotify (MPRIS/GSMTC), búsqueda en YouTube Music, gestión segura de archivos dentro de tu carpeta personal (con Papelera nativa), VS Code, volumen/silencio, cierre de apps y `run_cli` con confirmación.
- **Asistente inicial consciente del hardware:** Evalúa RAM, núcleos de CPU, SIMD y ancho de banda, avisa con honestidad si la inferencia local en CPU será lenta, recomienda niveles 1–3 (o nube si falta RAM) y verifica SHA256 en cada descarga.
- **Bilingüe EN / ES:** Un solo ajuste controla la interfaz, el menú de bandeja, los prompts, el idioma STT, las palabras de confirmación (`yes`/`no` vs `sí`/`no`) y la voz TTS.
- **Ollama y nube opcionales:** Ollama local (`/api/chat`), OpenAI compatible, Google Gemini Interactions API y Anthropic Messages API están disponibles solo bajo consentimiento explícito.
- **Pruebas 100% offline:** Simulación determinista (`emi-cli` y `--simulate`), Vitest para la UI y pruebas E2E con `tauri-driver` + WebdriverIO sin llamadas en vivo ni micrófono.

### Privacidad y seguridad

- **Offline por defecto y sin telemetría:** Nada sale del equipo salvo que actives un proveedor en la nube y aceptes el diálogo de consentimiento (que informa que se envían transcripciones y hasta 8 KB de memoria).
- **Audio solo en RAM:** El audio del micrófono no se escribe en disco por defecto.
- **Claves de solo escritura:** `emi-agent` resuelve claves API desde variables de entorno o `credentials.toml` (`0600` en Unix); nunca viajan por `argv`, nunca regresan a la UI y se redactan en registros y errores.
- **Filtro de secretos en memoria:** `profile.md`, `apps.md` y `notes.md` rechazan claves, contraseñas, tokens y números de tarjeta; `recent.md` lo gestiona Rust (FIFO, máx. 10 entradas / 1 KB).
- **Herramientas seguras:** Sin `sh -c` ni `cmd /c`; rutas confinadas al directorio personal; lista de bloqueo para comandos destructivos; lista exacta `(programa, argumentos)` para `run_cli`; la ventana de confirmación rechaza automáticamente a los 20 s.
- **Descargas verificadas:** `assets/models.toml` fija URLs HTTPS, tamaño exacto y SHA256 (rechazando redirecciones a HTTP).

### Descargas, compilación y Wayland

- **Linux:** `Agemir-Assistant-<ver>-x86_64.AppImage` — funciona en **cualquier distro Linux x86_64 moderna** (Fedora, Ubuntu 22.04+, Debian 12+, Arch, openSUSE, Linux Mint, etc.). Se compila adrede sobre una base conservadora de `glibc 2.35+` (con WebKitGTK `4.1` empaquetado) para que un mismo binario corra tanto en distros muy recientes (como Fedora 45) como en versiones anteriores sin errores de `GLIBC_*` (requiere `libfuse2` o `APPIMAGE_EXTRACT_AND_RUN=1`). En Wayland, el binario activa automáticamente `WEBKIT_DISABLE_DMABUF_RENDERER=1` si no está definido. Como los atajos globales de `tauri-plugin-global-shortcut` aún no funcionan en Wayland nativo, asigna atajos del compositor a `agemir-assistant --mute`, `--kill` o `--settings`. En GNOME estándar, instala la extensión *AppIndicator and KStatusNotifierItem Support*.
- **Windows:** `Agemir-Assistant-<ver>-x86_64-setup.exe` (NSIS, MSVC, WebView2 `embedBootstrapper`, `bundleVCRuntime: true`).
- **macOS:** Solo tarball fuente `Agemir-Assistant-<ver>-macos-source.tar.gz` sin `.dmg` precompilado en v1; ver [packaging/macos/README-macOS.md](packaging/macos/README-macOS.md).
- **Integridad:** Verifica los binarios con `SHA256SUMS.txt`.

Pasos rápidos de compilación:

```bash
(cd app/ui && npm ci && npm run build)
bash packaging/linux/stage-sidecar.sh --release   # Linux / macOS
pwsh packaging/windows/stage-sidecar.ps1 -Profile release  # Windows
(cd app && npx --yes @tauri-apps/cli@2 build --bundles appimage)  # o nsis
```

### Pruebas y modo simulación

```bash
cargo fmt --check
RUSTFLAGS="-D warnings" cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
(cd app/ui && npm run check && npm run lint && npm test -- --run && npm run build)
cargo build -p agemir-assistant
xvfb-run -a bash -c 'cd e2e && npm install && npm test'
```

### Licencias

- **Código de la aplicación:** **MIT** ([LICENSE](LICENSE)).
- **Dependencias:** Verificadas por `cargo deny check` (`deny.toml`), sin dependencias GPL-3.0 ni AGPL.
- **Modelos descargables** ([assets/models.toml](assets/models.toml)): **Apache-2.0** (Silero VAD, Whisper int8 ONNX, Qwen GGUF) y **OpenRAIL-M** (pesos de Supertonic 3 TTS int8).
