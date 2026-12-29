# Agemir Assistant — Stack Research Verification

**Date:** 2026-12-28 (verified 2026-12-29)
**Target Platforms:** Windows 10 22H2 x64 (MSVC) & Linux x86_64
**Architecture:** Rust backend + Tauri 2 desktop app (`emi-agent` sidecar + embedded `llama.cpp`)

This document consolidates four verified research tracks (R1 Speech, R2 LLM, R3 Desktop Control, R4 Tauri 2 Packaging & Testing). Every claim carries a verification status (`confirmed`, `contradicted`, or `unknown`) and sources from Context7 docs, crates.io, GitHub, Hugging Face, Microsoft Learn, and Chrome/Mozilla docs.

---

## Executive Flags (Critical Findings & Contradictions)

1. **GPL-3.0 Contamination Risks in Speech / TTS:**
   - `espeak-ng` and `espeak-ng-data` are **GPL-3.0-or-later**.
   - `piper-phonemize` carries an MIT license file **but links directly against `espeak-ng`** (effectively GPL-3.0 when distributed).
   - `OHF-Voice/piper1-gpl` is **GPL-3.0-or-later** (`rhasspy/piper` is archived/read-only).
   - **Kokoro-82M** weights and `misaki` are Apache-2.0, **but Spanish G2P (`lang_code='e'`) depends on `espeak-ng` (GPL-3.0+)**.
   - **`sherpa-onnx` v2.0.0+ BREAKING CHANGE:** Removed `espeak-ng` and `piper-phonemize` to remain pure **Apache-2.0**. `data_dir` is deprecated/ignored in v2.x; VITS/Kokoro require a static `lexicon.txt` or `GenerationConfig::phoneme_codepoints`.
   - **GPL-free EN+ES TTS inside `sherpa-onnx` v2.x:** **Supertonic 3** (G2P-free Unicode indexer, 31 langs incl. EN+ES, ~132 MB int8 tarball, MIT code / **OpenRAIL-M** weights — verify `ñ` NFKD handling). Fallback: `tts` crate (`0.26.3`, MIT, OS voices).
2. **Wake-Word Licensing Traps:**
   - **Picovoice Porcupine** requires an online `AccessKey` and periodic phone-home validation — disqualified for strict local-first offline default.
   - **`openWakeWord`** code is Apache-2.0, **but official pretrained models are CC BY-NC-SA 4.0 (non-commercial)**.
   - **`sherpa-onnx` `KeywordSpotter`** official prebuilt models only cover EN, ZH, and ZH-EN (**no Spanish**). Our user-decided VAD + tiny Whisper transcript-matching approach works for both EN and ES with zero training.
3. **Vulkan Runtime Pitfall (Windows & Linux):**
   - Statically linking Vulkan (`GGML_VULKAN=ON`) dynamically loads `vulkan-1.dll` / `libvulkan.so.1` at runtime. **Do NOT bundle `vulkan-1.dll`.** On machines missing a Vulkan loader, a Vulkan-linked binary aborts rather than falling back cleanly to CPU. Use either a separate GPU worker binary, `dynamic-backends`, or probe Vulkan before launch.
4. **Chrome 136+ Blocks CDP on Default Profile:**
   - Chrome 136+, Edge, and Brave ignore `--remote-debugging-port` and `--remote-debugging-pipe` on the default user data directory. Deep browser tab control via CDP is **unsuitable for zero-setup everyday users** and deferred to post-v1 (browser extension + Native Messaging).
5. **Wayland Limitations on Linux:**
   - `tauri-plugin-global-shortcut` (`2.4.1`) is **X11 only** (`xdg-desktop-portal` `GlobalShortcuts` PR #172 not yet released in v2.4.1).
   - `wmctrl` / `xdotool` do **not** work on native Wayland windows.
   - Stock GNOME (X11 & Wayland) has **no built-in system tray** without the *AppIndicator and KStatusNotifierItem Support* extension.
6. **Maintenance & License Nuances on Crates & Models:**
   - **`trash` (`5.4.2`, MIT)** is explicitly marked **UNMAINTAINED** on crates.io (final planned release).
   - **`freedesktop-desktop-entry` (`0.8.4`)** and **`linicon` (`2.3.0`)** are **MPL-2.0** (file-level copyleft).
   - **`Qwen/Qwen2.5-3B-Instruct`** is `qwen-research` (NOT Apache-2.0), **`Ministral-8B-Instruct-2410`** is MRL (non-commercial), **`Gemma 3`** uses Gemma Terms, and **`Llama 3.2/3.1`** use Meta Community Licenses. Meanwhile **Qwen3 / Qwen3.5 / Qwen2.5-1.5B & 7B / Phi-4-mini / Ministral-3 (2512) / Gemma 4** are **Apache-2.0 / MIT**.
   - **Thinking models vs GBNF grammar:** Models that emit `<think>` blocks by default conflict with strict JSON grammar decoding unless thinking is disabled (`enable_thinking: false` / `/no_think`) or non-thinking Instruct checkpoints are selected.

---

## R1. Offline Speech Stack (Wake / VAD / ASR / TTS / Audio Capture)

### Audio Capture & Resampling

| Library | Works Offline | Win + Linux | Rust / C API | License | CPU / RAM Cost | Notes & Status |
|---|---|---|---|---|---|---|
| `cpal` (`0.18.x`) | Yes | Yes (WASAPI; Linux `pipewire`, `pulseaudio`, `alsa`, `jack` features) | Rust | Apache-2.0 | Negligible | **Confirmed.** No built-in hotplug callback (Issue #373); handle disconnect errors in error callback & re-enumerate default mic. |
| `rubato` (`5.2.0`) | Yes | Yes | Rust | MIT OR Apache-2.0 | Negligible (zero-alloc real-time) | **Confirmed.** Async sinc & FFT sync resamplers to normalize mic input → 16 kHz mono. |

### VAD & ASR / Wake-Word Alternatives

| Option | Works Offline | Win + Linux | Rust / C API | License | Disk / RAM Cost | EN + ES Accuracy & Notes | Status |
|---|---|---|---|---|---|---|---|
| **`sherpa-onnx` v2 (`2.0.4`) Whisper ONNX** | Yes | Yes (static default or `shared`; prebuilt download, overrideable via `SHERPA_ONNX_LIB_DIR` / `SHERPA_ONNX_ARCHIVE_DIR`) | Official Rust crate (`OfflineWhisperModelConfig`) | **Apache-2.0** | Tiny int8: **~103 MB** (12.9+89.9 MB); Base int8: **~160 MB** (29.1+131 MB); Small int8: **~374 MB** (112+262 MB). RAM: `unknown`. | Strong EN+ES. All-in-one crate with VAD + KWS + TTS; no CMake/Clang needed with prebuilt libs. | `confirmed` |
| **`whisper-rs` (`0.16.0`, `whisper.cpp`)** | Yes | Yes (requires CMake + MSVC/Clang; optional Vulkan; watch MSVC `C1041` PDB lock) | Rust (repo on Codeberg) | Unlicense (`whisper-rs`) + MIT (`whisper.cpp`) | `q5_1`: tiny **31 MiB**, base **57 MiB**, small **181 MiB**; `q8_0`: 42/78/252 MiB; unquantized RAM: ~273 / 388 / 852 MB. | Same Whisper quality EN+ES, **much smaller disk** than ONNX int8 + optional Vulkan GPU. | `confirmed` |
| **`sherpa-onnx` Silero VAD** | Yes | Yes | Rust (`VoiceActivityDetector`) | **Apache-2.0** | `silero_vad.onnx`: **~629 KB** (sherpa) / ~2.3 MB (official). RAM: tiny (`unknown` exact). | Accurate speech boundary detection; pairs directly with wake & command ASR. | `confirmed` |
| **`sherpa-onnx` `KeywordSpotter`** | Yes | Yes | Rust (`KeywordSpotter`) | **Apache-2.0** | Zipformer EN: **~3.3 MB** | Open-vocab via `keywords.txt`, **but official models are EN/ZH/ZH-EN only (no ES)**. | `confirmed` |
| **`vosk` (`0.3.1` / `libvosk` `0.3.50`)** | Yes | Yes (C shared lib) | Rust FFI | **Apache-2.0** | Small EN ~40 MB, small ES ~40–50 MB (~300 MB RAM each) | Lower accuracy than Whisper; supports dynamic `set_grammar()`. Last `vosk-api` release: **2024-04-22**. | `confirmed` |
| **`openWakeWord`** | Yes | Yes (ONNX / `tract`) | No official Rust crate | Code: Apache-2.0; **Official pretrained models: CC BY-NC-SA 4.0 (NC!)** | Tiny ONNX | Custom phrase requires Python training pipeline per phrase. | `confirmed` |
| **Picovoice `Porcupine`** | **Partially** (needs online AccessKey) | Yes | Rust FFI | Proprietary (free tier MAU/eval caps) | Tiny | Disqualified: violates strict offline zero-network requirement. | `confirmed` |

### Offline TTS Options & GPL Audit (EN + ES)

| Engine | Works Offline | Win + Linux | Rust / C API | Engine / G2P / Weights License | GPL Risk? | Disk / CPU Cost & Notes | Status |
|---|---|---|---|---|---|---|---|
| **Supertonic 3** (in `sherpa-onnx` v2) | Yes | Yes | Rust (`OfflineTtsSupertonicModelConfig`) | MIT (code) / **G2P-free** (NFKD + Unicode indexer) / **OpenRAIL-M** (weights) | **No** | ~99M params, **~132 MB int8 tarball** (~400 MB fp32); 31 langs incl. EN+ES; CPU-fast. **Caveat:** verify `ñ` NFKD normalization fix in Rust. | `confirmed` |
| **Pocket TTS** (Kyutai, in `sherpa-onnx` v2) | Yes | Yes | Rust (`OfflineTtsPocketModelConfig`) | MIT / SentencePiece / CC-BY-4.0 (some preset voices CC-BY-NC!) | **No** (audit voices) | ~100M params, **~150 MB int8**; official `sherpa-onnx` bundle is EN; Spanish ONNX is community (`Hushfox/Pocket-TTS-Spanish-ONNX-int8`). | `confirmed` |
| **Kokoro-82M** (in `sherpa-onnx` v2) | Yes | Yes | Rust (`OfflineTtsKokoroModelConfig`) | Apache-2.0 / EN: `misaki` (Apache-2.0), **ES: `espeak-ng` (GPL-3.0+)** / Apache-2.0 | **Yes for ES** unless replaced with non-GPL lexicon | ~130–190 MB int8 (`model.int8.onnx` ~114 MB + `voices.bin` ~28.2 MB). Voices: `ef_dora`, `em_alex`, `em_santa`. Must supply non-GPL `lexicon-es.txt` in `sherpa-onnx` v2. | `confirmed` |
| **Piper (`OHF-Voice/piper1-gpl`)** | Yes | Yes | External CLI subprocess only | **GPL-3.0+** / `espeak-ng` (**GPL-3.0+**) / Voices MIT, CC0, Unlicense | **Yes (GPL-3.0)** | ~60–120 MB per voice. `rhasspy/piper` is archived. Avoid embedding in MIT binary. | `confirmed` |
| **MeloTTS (ONNX)** | Yes | Yes | Community ONNX (no turnkey Rust G2P) | MIT / `gruut` (MIT) / MIT | **No** | Lightweight CPU, EN+ES, requires porting `gruut-lang-es` G2P from Python to Rust. | `confirmed` |
| **OS Native TTS (`tts` `0.26.3`)** | Yes | Yes (WinRT/SAPI; Speech Dispatcher) | Rust | **MIT** / OS | **No** | 0 MB bundle; robotic quality; strong zero-download fallback. | `confirmed` |
| **Orpheus-TTS** | Yes | Yes (`llama.cpp`) | C++ | Apache-2.0 | No | 3B params — too heavy/slow for lightweight CPU assistant. | `confirmed` |
| **KittenTTS** | Yes | Yes | `unknown` | Apache-2.0 (code) / legacy ONNX uses `espeak-ng` (GPL) / weights separate | **Yes (legacy)** | KittenTTS 2 weights & ES G2P `unknown`. | `confirmed` (split) |
| **NeuTTS Mini 1** | Yes | Yes | `unknown` | NeuTTS Open License 1.1 (free < $1M/yr rev) | No (revenue cap) | ~37–81M params, EN+ES; G2P `unknown`. | `confirmed` |

**Sources (R1):** `crates.io/crates/sherpa-onnx`, `docs.rs/sherpa-onnx`, `github.com/k2-fsa/sherpa-onnx`, `huggingface.co/csukuangfj/sherpa-onnx-whisper-{tiny,base,small}`, `github.com/OHF-Voice/piper1-gpl`, `github.com/espeak-ng/espeak-ng`, `huggingface.co/Supertone/supertonic`, `huggingface.co/Hushfox/Pocket-TTS-Spanish-ONNX-int8`, `github.com/kyutai/pocket-tts`, `github.com/myshell-ai/MeloTTS`, `crates.io/crates/whisper-rs`, `crates.io/crates/vosk`, `github.com/dscripka/openWakeWord`, `picovoice.ai`, `crates.io/crates/tts`, `crates.io/crates/cpal`, `github.com/RustAudio/cpal/issues/373`, `crates.io/crates/rubato`.

---

## R2. Embedded Local LLM Runtime & Candidate GGUF Models

### Runtime Comparison

| Runtime | Works Offline | Win + Linux | Rust / C API | License | Installer Overhead | Structured Output / Unload | Status |
|---|---|---|---|---|---|---|---|
| **`llama-cpp-2` (`0.1.161`–`0.1.162`)** | Yes | Yes (MSVC + CMake + LLVM/libclang; Linux CMake + `libclang-dev` + optional `libvulkan-dev`/`shaderc`) | Rust (`utilityai/llama-cpp-rs`) | **MIT OR Apache-2.0** (`llama.cpp`: MIT) | Small (few MB CPU; no CUDA/ROCm bloat) | `json_schema_to_grammar` (feature `common`) + `LlamaSampler::grammar` / `grammar_lazy`; optional `llguidance` feature in `0.1.162`; drop model / exit process frees RAM | `confirmed` |
| **Bundled Ollama Sidecar** | Yes | Yes | HTTP | MIT | **~1–2+ GB** (CUDA/ROCm/Vulkan runners) | Port `11434` clashes, extra daemon lifecycle — **rejected** | `confirmed` |
| **External Ollama (`/api/chat`)** | Yes (user-installed) | Yes | HTTP (`reqwest`) | MIT | **0 MB** | Native `tools`, `format` (JSON Schema), `think: false`, `keep_alive: 0` — **optional provider** | `confirmed` |

**Verified `llama-cpp-2` JSON-Schema Grammar API (from Context7 `utilityai/llama-cpp-rs` `0.1.162` & docs.rs `0.1.161`):**
- `llama_cpp_2::json_schema_to_grammar(schema_json: &str) -> Result<String>` (feature `common`, enabled by default in `0.1.162`).
- `LlamaSampler::grammar(model: &LlamaModel, grammar: &str, root: &str) -> Result<Self, GrammarError>`.
- `LlamaSampler::grammar_lazy(model, grammar, root, trigger_words, trigger_tokens)`.
- `dynamic-backends` feature exists in `0.1.162` (implies `dynamic-link`) for runtime backend loading.
- **Known pitfalls:**
  - `utilityai/llama-cpp-rs` Issue #1007: `GGML_ASSERT(!stacks.empty())` when using `sample()` with `LlamaSampler::grammar` in some sampler chains; workaround is manually managing `LlamaTokenDataArray` and calling `.apply()`.
  - MSVC `WINDOWS_EXPORT_ALL_SYMBOLS` + PCH can hit `LNK2001` (`-DCMAKE_DISABLE_PRECOMPILE_HEADERS=ON`).
  - Cold load (mmap, NVMe SSD, Q4_K_M): 1.5B `<1 s`, 3B `~1–2 s`, 7–8B `~2–5 s` (warm page cache `<1 s`). First-run Vulkan shader compile time: `unknown`.
  - Vulkan overlay hooks (RTSS/MSI Afterburner) can crash Vulkan init.

### Candidate GGUF Models (Q4_K_M, Bilingual EN + ES, Tool Calling)

> **Important:** SHA256 hashes below were surfaced in search results; **re-verify directly against Hugging Face LFS headers before pinning in `models.toml`.** KV cache estimate assumes FP16 KV (halves with `Q8_0` KV).

| Tier | Model (HF Repo) | Exact GGUF File | Size | SHA256 (verify before pinning) | License | ES/EN & Tool Calling | Est. RAM (4k–8k ctx) |
|---|---|---|---|---|---|---|---|
| **Tier 1 (Small, 4–8 GB RAM)** | `Qwen/Qwen2.5-1.5B-Instruct-GGUF` | `qwen2.5-1.5b-instruct-q4_k_m.gguf` | ~1.12 GB | `6a1a2eb6...e9407e` | **Apache-2.0** | Non-thinking instruct, predictable JSON/latency | ~1.8–2.5 GB |
| Tier 1 | `unsloth/Qwen3-1.7B-GGUF` | `Qwen3-1.7B-Q4_K_M.gguf` | ~1.11 GB | `ba491cf4...24b6b7` | **Apache-2.0** | 119 langs, hybrid thinking | ~1.9–2.6 GB |
| Tier 1 | `unsloth/Qwen3.5-2B-GGUF` | `Qwen3.5-2B-Q4_K_M.gguf` | ~1.28 GB | `cbb39d51...7d4a7b` | **Apache-2.0** | 200+ langs, native tools; thinking ON by default (must disable!) | ~2.0–2.8 GB |
| **Tier 2 (Medium, 8–16 GB RAM)** | **`unsloth/Qwen3-4B-Instruct-2507-GGUF`** | `Qwen3-4B-Instruct-2507-Q4_K_M.gguf` | ~2.50 GB | `3605803b...7e597` | **Apache-2.0** | **Non-thinking pure instruct**, strong tool calling, 119 langs | ~3.4–4.2 GB |
| Tier 2 | `unsloth/Qwen3.5-4B-GGUF` | `Qwen3.5-4B-Q4_K_M.gguf` | ~2.74 GB | `00fe7986...f11a4` | **Apache-2.0** | 200+ langs, hybrid DeltaNet+Attn; thinking ON by default | ~3.6–4.5 GB |
| Tier 2 | `unsloth/Phi-4-mini-instruct-GGUF` | `Phi-4-mini-instruct-Q4_K_M.gguf` | ~2.49 GB | `88c00229...1730a` | **MIT** | 3.8B, 200K vocab, native function calling | ~3.4–4.2 GB |
| Tier 2 | `unsloth/Ministral-3-3B-Instruct-2512-GGUF` | `Ministral-3-3B-Instruct-2512-Q4_K_M.gguf` | ~2.15 GB | `fd46fc37...397f4` | **Apache-2.0** | Native ES & tools (temp ~0.1–0.15) | ~3.0–3.8 GB |
| Tier 2 | `unsloth/gemma-4-E2B-it-GGUF` | `gemma-4-E2B-it-Q4_K_M.gguf` | ~3.11 GB | `ac0069eb...6845` | **Apache-2.0** | ~5.1B/2.3B active (PLE), multimodal | ~4.0–4.8 GB |
| Tier 2 (avoid) | `Qwen/Qwen2.5-3B-Instruct` | — | ~1.93 GB | — | **⚠️ qwen-research** | NOT Apache-2.0! | ~2.8–3.6 GB |
| Tier 2 (avoid) | `bartowski/Llama-3.2-3B-Instruct-GGUF` | — | ~2.02 GB | `unknown` | **⚠️ Llama 3.2 Community** | Restricted license | ~2.9–3.7 GB |
| **Tier 3 (Large, 16+ GB / GPU)** | **`Qwen/Qwen3-8B-GGUF`** | `Qwen3-8B-Q4_K_M.gguf` | ~5.03 GB | `d98cdcbd...5785` | **Apache-2.0** | 119 langs, strong tool calling; hybrid thinking | ~5.9–6.8 GB |
| Tier 3 | `unsloth/Qwen3.5-9B-GGUF` | `Qwen3.5-9B-Q4_K_M.gguf` | ~5.68 GB | `03b74727...b7e8` | **Apache-2.0** | 200+ langs, thinking ON by default | ~6.6–7.5 GB |
| Tier 3 | `bartowski/Qwen2.5-7B-Instruct-GGUF` | `Qwen2.5-7B-Instruct-Q4_K_M.gguf` | ~4.68 GB | `65b8fcd9...1423` | **Apache-2.0** | Mature non-thinking instruct, solid ES/EN | ~5.6–6.5 GB |
| Tier 3 | `unsloth/Ministral-3-8B-Instruct-2512-GGUF` | `Ministral-3-8B-Instruct-2512-Q4_K_M.gguf` | ~5.20 GB | `2d6f4d9c...e4b5` | **Apache-2.0** | Native ES & tools (commit-dependent hash) | ~6.1–7.0 GB |
| Tier 3 | `unsloth/gemma-4-E4B-it-GGUF` | `gemma-4-E4B-it-Q4_K_M.gguf` | ~4.98 GB | `85a896a0...ab87` | **Apache-2.0** | ~8B class, multimodal | ~5.9–6.8 GB |
| Tier 3 (avoid) | `Meta-Llama-3.1-8B-Instruct` | — | ~4.92 GB | `unknown` | **⚠️ Llama 3.1 Community** | Restricted license | ~5.8–6.7 GB |
| Tier 3 (avoid) | `Ministral-8B-Instruct-2410` | — | ~4.8–5.2 GB | `unknown` | **⚠️ MRL (non-commercial)** | Superseded by Ministral-3 (2512) | ~5.8–6.8 GB |

**Recommended defaults (Apache-2.0, zero license friction, reliable structured JSON):**
- **Tier 1 (Small):** `Qwen/Qwen2.5-1.5B-Instruct-GGUF` (`qwen2.5-1.5b-instruct-q4_k_m.gguf`, ~1.12 GB, Apache-2.0) — chosen over Qwen3.5-2B as default because non-thinking instruct guarantees clean GBNF JSON without `<think>` token conflict (offer `Qwen3.5-2B` as optional upgraded Tier 1 once `enable_thinking: false` is verified).
- **Tier 2 (Medium):** `unsloth/Qwen3-4B-Instruct-2507-GGUF` (`Qwen3-4B-Instruct-2507-Q4_K_M.gguf`, ~2.50 GB, Apache-2.0) — pure non-thinking instruct, 119 langs, strong tool calling.
- **Tier 3 (Large):** `bartowski/Qwen2.5-7B-Instruct-GGUF` (~4.68 GB, Apache-2.0) OR `Qwen/Qwen3-8B-GGUF` (~5.03 GB, Apache-2.0, with thinking disabled via template/kwargs).

---

## R3. Cross-Platform Desktop Control (Linux + Windows 10)

| Capability | Linux Backend | Windows 10 Backend | Offline | License | Key Caveats / Status |
|---|---|---|---|---|---|
| **Media (Spotify + YT Music tabs)** | MPRIS2 over D-Bus via `zbus` (pure Rust, no `libdbus`; verify latest `5.x`/`6.x` on `cargo add`) | WinRT `GlobalSystemMediaTransportControlsSessionManager` (GSMTC, Win10 1809+) via `windows` crate (verify latest `0.62`/`0.101`) | Yes | `zbus`: MIT; `windows`: MIT OR Apache-2.0 | **Confirmed.** Linux Chrome/Chromium ghost MPRIS nodes & stale SPA metadata; Firefox may need extension for SPA metadata. Windows: run WinRT async on MTA worker thread to avoid STA deadlocks. |
| **App discovery** | `freedesktop-desktop-entry` (`0.8.4`) + `linicon` (`2.3.0`) | `.lnk` Start Menu (`lnks` `0.3` / `parselnk` / COM `IShellLinkW`) + AppX/MSIX AUMIDs via `Get-StartApps` | Yes | `freedesktop-desktop-entry`/`linicon`: **MPL-2.0**; `.lnk` crates: `unknown` (prefer direct `windows` COM `IShellLinkW` to avoid extra dep) | **Confirmed.** Flag MPL-2.0 in `deny.toml`. |
| **App launching** | `gtk-launch <desktop-id>` or `gio launch` (no manual `Exec=` parsing) | `explorer.exe shell:AppsFolder\<AUMID>` or COM `IApplicationActivationManager::Activate`; direct `Command` for Win32 `.exe` | Yes | OS built-in | **Confirmed.** Manual `Exec=` parsing breaks on field codes/quoting. |
| **Open URLs / folders** | `open` (`5.4.5`, calls `xdg-open`/`gio`) | Direct `ShellExecuteW` via `windows` crate (avoid `open`'s historical `cmd /c start` `&` bug) | Yes | `open`: MIT; `windows`: MIT OR Apache-2.0 | **Confirmed.** |
| **Close / kill app** | `SIGTERM` (graceful) → `SIGKILL` (force, Confirm) | `EnumWindows` + `PostMessageW(WM_CLOSE)` / `taskkill /im` (graceful) → timeout → `TerminateProcess` / `taskkill /f` (Confirm) | Yes | OS / `windows` | **Confirmed.** Graceful close can fail on hung/console apps. |
| **Volume control** | `wpctl` (PipeWire/WirePlumber, `@DEFAULT_AUDIO_SINK@`) with `pactl` fallback (`@DEFAULT_SINK@`) | Core Audio COM `IAudioEndpointVolume` via `windows` crate | Yes | OS / `windows` | **Confirmed.** `cpal`/`rodio` cannot control Windows master volume. |
| **Window automation** | `wmctrl`/`xdotool` **X11/XWayland only** | Win32 `EnumWindows` / `PostMessageW` | Yes | N/A | **Confirmed.** Isolated on native Wayland. |
| **Trash / Recycle Bin** | `trash` (`5.4.2`) — **UNMAINTAINED**! | `trash` (`5.4.2`) — **UNMAINTAINED**! | Yes | MIT | **Confirmed (R3 + R4).** Will trip `cargo-deny` unmaintained check unless ignored or replaced. |
| **Known folders** | `dirs` (`6.0.0`) / `directories` (`6.0.0`) | `dirs` (`6.0.0`) / `directories` (`6.0.0`) | Yes | MIT OR Apache-2.0 | **Confirmed.** (`directories::UserDirs::picture_dir` verified.) |
| **PATH probe & CLI spawn** | `which` (`7.0.3`) + `std::process::Command` (no `sh`) | `which` (`7.0.3`, handles `PATHEXT`) + `std::process::Command` (no `cmd.exe`) | Yes | MIT | **Confirmed.** CVE-2024-24576 ("BatBadBut") on `.cmd`/`.bat` (`code.cmd`) fixed in Rust ≥ 1.77.2. |
| **Spotify URI** | `spotify:search:<q>` via `xdg-open` | `spotify:search:<q>` via `ShellExecuteW` | Yes | N/A | **Confirmed.** Web API requires OAuth + Premium (excluded from v1). |
| **YouTube Music URL** | `https://music.youtube.com/search?q=<q>` | Same | Online | N/A | **Confirmed.** Playback via MPRIS / GSMTC. |
| **VS Code CLI** | `code -g file:line`, `-n`, folder | `code.cmd` / `code` | Yes | N/A | **Confirmed.** |
| **Browser CDP** | Chrome 136+ / Edge / Brave block `--remote-debugging-port` on default profile | Same | — | — | **Confirmed blocker.** Deferred to post-v1 (browser extension + Native Messaging). Firefox allows remote debugging only when opted in. |

---

## R4. Tauri 2 Bundling, Tray, Hotkeys, Testing & Tooling

| Component | Version (verified) | License | Win 10 x64 | Linux x86_64 | Caveats & Status |
|---|---|---|---|---|---|
| `tauri` | `2.13.x` (MSRV `1.92`; Win 7 dropped in `2.12`) | Apache-2.0 OR MIT | Yes (WebView2) | Yes (WebKitGTK 4.1) | **Confirmed.** Build AppImage on `ubuntu-22.04` (glibc `2.35`). |
| `tray-icon` (core feature) | Tauri v2 built-in | Apache-2.0 OR MIT | Yes | Needs `libayatana-appindicator3-dev` | **Confirmed.** Stock GNOME needs AppIndicator extension. Windows ignores `setTitle()`. |
| `tauri-plugin-autostart` | `2.7.0` | Apache-2.0 OR MIT | `HKCU\...\Run` (no admin) | `~/.config/autostart/*.desktop` | **Confirmed.** |
| `tauri-plugin-single-instance` | `2.4.x` (verify latest) | MIT OR Apache-2.0 | Named Win32 mutex | D-Bus `<bundle-id>.SingleInstance` | **Confirmed.** Register **first** in Builder. |
| `tauri-plugin-global-shortcut` | `2.4.1` | Apache-2.0 OR MIT | Yes | **X11 only** | **Confirmed.** No Wayland portal yet (PR #172 not in v2.4.1). Use compositor shortcut / CLI flags + tray menu fallback on Wayland. |
| `externalBin` (`emi-agent`) | Tauri v2 built-in | Apache-2.0 OR MIT | Yes (`.exe` + target triple) | Yes (target triple + `chmod +x`) | **Confirmed, with DLL caveat:** put shared DLLs/SOs in `bundle.resources` map syntax (`{"binaries/msvc_dlls/*.dll": "."}`), set `bundleVCRuntime: true`, clean `target/` before NSIS rebuild (`#15134`), handle read-only `$APPDIR` (`#5672`). |
| `tauri-plugin-shell` vs `std::process::Command` | `2.6.0` / Rust std | Apache-2.0 OR MIT | Both work | Both work | **Confirmed.** `std::process::Command` gives raw `Stdio::piped()` JSON-lines & clean kill; requires manual `current_exe().parent()` lookup and Drop guard. |
| AppImage | Tauri bundler | Apache-2.0 OR MIT | N/A | ~70–100+ MB | **Confirmed.** Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` on NVIDIA/Wayland if blank window occurs. |
| NSIS `setup.exe` | Tauri bundler | Apache-2.0 OR MIT | `downloadBootstrapper` (0 MB, online), `embedBootstrapper` (~1.8 MB, online), `offlineInstaller` (~127 MB, offline), `fixedVersion`/`fixedRuntime` (~180 MB, offline — verify key in Tauri 2.13) | N/A | **Confirmed.** Win10 22H2 receives WebView2 via Windows Update, not clean ISO. |
| `tauri-driver` + WebdriverIO | — | — | `msedgedriver.exe` (must match WebView2 version) | `webkit2gtk-driver` + `xvfb-run` | **Confirmed.** Linux+Windows only (macOS needs embedded plugin). |
| Svelte 5 + Vite + TS + Vitest | — | MIT | Yes | Yes | **Confirmed.** Mock `@tauri-apps/api/core` `invoke`. |
| `cargo-deny` | `0.22.x` (verify latest) | MIT OR Apache-2.0 | Yes | Yes | **Confirmed.** Licenses, RustSec advisories, bans, sources. |
| `jsonschema` | `0.67.0` | MIT | Yes | Yes | **Confirmed.** |
| `reqwest` | `0.13` (`rustls` default) | MIT OR Apache-2.0 | Yes | Yes | **Confirmed.** No OpenSSL dependency. |
| ASan on Linux nightly | `rustc` nightly | — | N/A | `-Zsanitizer=address -Zbuild-std` | **Confirmed.** Rust and C/C++ FFI must use matching Clang/LLVM ASan runtime. |
