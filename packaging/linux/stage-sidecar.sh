#!/usr/bin/env bash
set -euo pipefail

# Stage the ephemeral `emi-agent` sidecar binary for Tauri 2 `externalBin`.
# Cleans stale sidecar caches (tauri#15134) before copying the freshly built binary
# to `app/src-tauri/binaries/emi-agent-<target-triple>`.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

PROFILE="${PROFILE:-release}"
TARGET_TRIPLE=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --release)
      PROFILE="release"
      shift
      ;;
    --debug)
      PROFILE="debug"
      shift
      ;;
    --target)
      if [[ $# -lt 2 ]]; then
        echo "error: --target requires a Rust target triple" >&2
        exit 2
      fi
      TARGET_TRIPLE="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage: $0 [--release|--debug] [--target <rust-triple>]"
      exit 0
      ;;
    *)
      echo "error: unknown option: $1" >&2
      exit 2
      ;;
  esac
done

case "${PROFILE}" in
  release|debug) ;;
  *)
    echo "error: unsupported PROFILE '${PROFILE}' (expected 'release' or 'debug')" >&2
    exit 2
    ;;
esac

if [[ -z "${TARGET_TRIPLE}" ]]; then
  TARGET_TRIPLE="$(rustc --print host-tuple)"
fi

BIN_DIR="${REPO_ROOT}/app/src-tauri/binaries"
DEST="${BIN_DIR}/emi-agent-${TARGET_TRIPLE}"

CARGO_ARGS=(build -p emi-agent)
TARGET_ROOT="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
TARGET_DIR="${TARGET_ROOT}/${PROFILE}"
if [[ "${PROFILE}" == "release" ]]; then
  CARGO_ARGS+=(--release)
fi
if [[ "${TARGET_TRIPLE}" != "$(rustc --print host-tuple)" ]]; then
  CARGO_ARGS+=(--target "${TARGET_TRIPLE}")
  TARGET_DIR="${TARGET_ROOT}/${TARGET_TRIPLE}/${PROFILE}"
fi

SRC="${TARGET_DIR}/emi-agent"

echo "==> Cleaning stale emi-agent sidecar caches (tauri#15134)"
mkdir -p "${BIN_DIR}"
rm -f "${BIN_DIR}"/emi-agent-*
rm -f "${SRC}"
rm -f "${TARGET_ROOT}/release/emi-agent"

echo "==> Building emi-agent (profile=${PROFILE}, target=${TARGET_TRIPLE})"
(cd "${REPO_ROOT}" && cargo "${CARGO_ARGS[@]}")

if [[ ! -f "${SRC}" ]]; then
  echo "error: expected built sidecar at ${SRC}" >&2
  exit 1
fi

cp "${SRC}" "${DEST}"
chmod +x "${DEST}"

SIZE_BYTES="$(wc -c < "${DEST}" | tr -d '[:space:]')"
if [[ "${SIZE_BYTES}" -lt 1024 ]]; then
  echo "error: staged sidecar looks too small (${SIZE_BYTES} bytes): ${DEST}" >&2
  exit 1
fi

echo "==> Staged ${DEST} (${SIZE_BYTES} bytes)"
