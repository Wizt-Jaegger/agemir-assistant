# Building Agemir Assistant ("Emi") on macOS (Source Only)

> **Note:** **No prebuilt `.dmg` is shipped in v1.**
> This mirrors Agemir's release policy: macOS users receive the source tarball
> (`Agemir-Assistant-<version>-macos-source.tar.gz`) and build locally.
> Desktop automation (`emi-platform`) currently targets Linux and Windows 10 in v1;
> macOS builds compile the daemon, UI, and core/LLM crates without native macOS
> MPRIS/GSMTC/Trash bindings.

---

## 1. Prerequisites

Install Xcode Command Line Tools and Homebrew build dependencies:

```bash
xcode-select --install
brew install cmake llvm pkg-config node@22
```

Install Rust `>= 1.92`:

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
rustup update stable
```

Verify your environment:

```bash
rustc --version   # >= 1.92
node --version    # >= 22
cmake --version
```

If `clang` / `libclang` from Homebrew is needed for `llama-cpp-2`:

```bash
export LIBCLANG_PATH="$(brew --prefix llvm)/lib"
```

---

## 2. Extract Source Tarball

```bash
tar -xzf Agemir-Assistant-<version>-macos-source.tar.gz
cd Agemir-Assistant-<version>
```

*(Or clone the repository and check out the release tag `v<version>`.)*

---

## 3. Build Frontend & Stage `emi-agent` Sidecar

```bash
# Build the Svelte 5 + Vite frontend into app/ui/dist
(cd app/ui && npm ci && npm run build)

# Build and stage emi-agent-<apple-target-triple> (CPU-only v1)
bash packaging/linux/stage-sidecar.sh --release
```

On Apple Silicon, `rustc --print host-tuple` resolves to `aarch64-apple-darwin`
and stages `app/src-tauri/binaries/emi-agent-aarch64-apple-darwin`.
On Intel Macs, it stages `app/src-tauri/binaries/emi-agent-x86_64-apple-darwin`.

---

## 4. Build the Tauri 2 Bundle

```bash
cd app
npx --yes @tauri-apps/cli@2 build --bundles app
```

To generate a local `.dmg` instead:

```bash
cd app
npx --yes @tauri-apps/cli@2 build --bundles dmg
```

The resulting bundle is written under `target/release/bundle/`.

---

## 5. Run Without Bundling (Development / Simulation)

```bash
cargo build -p agemir-assistant
./target/debug/agemir-assistant --simulate --settings
```

If Gatekeeper quarantines a locally moved unsigned `.app` bundle:

```bash
xattr -cr "/Applications/Agemir Assistant.app"
```

---

## Español (Resumen)

**No se distribuye un `.dmg` precompilado en v1.** Extrae el tarball fuente
`Agemir-Assistant-<version>-macos-source.tar.gz`, instala Xcode Command Line Tools,
`cmake`, `llvm`, `pkg-config`, Node 22 y Rust `>= 1.92`, luego ejecuta:

```bash
(cd app/ui && npm ci && npm run build)
bash packaging/linux/stage-sidecar.sh --release
(cd app && npx --yes @tauri-apps/cli@2 build --bundles app)
```

Nota: la automatización nativa de escritorio en v1 (`emi-platform`) cubre Linux y
Windows 10; en macOS el build compila la interfaz, el daemon y los crates de núcleo/LLM.
