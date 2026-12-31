//! HTTPS-only model downloader with atomic SHA256 verification and local `.gguf` import.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use emi_core::{load_manifest, verify_file_sha256, ManifestError, ModelEntry, ModelManifest};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const BUNDLED_MANIFEST_TOML: &str = include_str!("../../../assets/models.toml");
const DOWNLOAD_BUFFER_BYTES: usize = 64 * 1024;
const PROGRESS_EMIT_STEP_BYTES: u64 = 256 * 1024;
const MAX_REDIRECTS: usize = 10;

/// Progress event payload emitted during model download and verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub status: String,
}

/// Errors produced by model download, verification, or local GGUF import.
#[derive(Debug)]
pub enum DownloadError {
    InsecureUrl(String),
    HttpStatus { url: String, status: u16 },
    Network(String),
    Manifest(ManifestError),
    ModelNotFound(String),
    InvalidImport(String),
    Io(io::Error),
}

impl fmt::Display for DownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InsecureUrl(url) => {
                write!(f, "refusing non-https:// download URL: '{url}'")
            }
            Self::HttpStatus { url, status } => {
                write!(f, "download failed for '{url}': HTTP {status}")
            }
            Self::Network(msg) => write!(f, "download network error: {msg}"),
            Self::Manifest(err) => write!(f, "{err}"),
            Self::ModelNotFound(id) => write!(f, "model '{id}' not found in manifest"),
            Self::InvalidImport(msg) => write!(f, "invalid local GGUF import: {msg}"),
            Self::Io(err) => write!(f, "download I/O error: {err}"),
        }
    }
}

impl std::error::Error for DownloadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Manifest(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for DownloadError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<ManifestError> for DownloadError {
    fn from(err: ManifestError) -> Self {
        Self::Manifest(err)
    }
}

/// Parses and validates the bundled `assets/models.toml` manifest.
pub fn load_bundled_manifest() -> Result<ModelManifest, DownloadError> {
    Ok(load_manifest(BUNDLED_MANIFEST_TOML)?)
}

/// Returns `true` when `url` begins with `https://` and contains a non-empty authority.
pub fn is_https_url(url: &str) -> bool {
    url.strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
}

/// Builds a redirect policy rejecting any non-`https://` hop and capping chains at 10 redirects.
pub fn https_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() != "https" {
            let msg = format!("refusing non-https:// redirect target: '{}'", attempt.url());
            attempt.error(msg)
        } else {
            attempt.follow()
        }
    })
}

/// Builds a blocking [`Client`] configured to reject non-`https://` redirects.
pub fn https_only_client() -> Result<Client, DownloadError> {
    Client::builder()
        .redirect(https_redirect_policy())
        .build()
        .map_err(|err| DownloadError::Network(err.to_string()))
}

fn is_loopback_http_url(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:") || url.starts_with("http://[::1]:")
}

/// Extracts a safe single-segment filename from a manifest entry URL.
pub fn filename_from_entry(entry: &ModelEntry) -> Result<String, DownloadError> {
    let trimmed = entry.url.split('?').next().unwrap_or(&entry.url);
    let candidate = trimmed
        .rsplit('/')
        .next()
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .ok_or_else(|| {
            DownloadError::InvalidImport(format!(
                "cannot derive safe filename for model '{}'",
                entry.id
            ))
        })?;
    if candidate.contains('/') || candidate.contains('\\') {
        return Err(DownloadError::InvalidImport(format!(
            "unsafe filename derived for model '{}'",
            entry.id
        )));
    }
    Ok(candidate.to_string())
}

/// Downloads a pinned model identified by `model_id` from the bundled manifest into `dest_dir`.
pub fn download_model_by_id(
    model_id: &str,
    dest_dir: &Path,
    client: &Client,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf, DownloadError> {
    let manifest = load_bundled_manifest()?;
    let entry = manifest
        .find(model_id)
        .ok_or_else(|| DownloadError::ModelNotFound(model_id.to_string()))?;
    download_model_entry(entry, dest_dir, client, on_progress)
}

/// Downloads a pinned [`ModelEntry`] over HTTPS into `dest_dir` with atomic SHA256 verification.
pub fn download_model_entry(
    entry: &ModelEntry,
    dest_dir: &Path,
    client: &Client,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf, DownloadError> {
    let filename = filename_from_entry(entry)?;
    let dest_path = dest_dir.join(filename);
    download_file_verified(
        client,
        &entry.id,
        &entry.url,
        &dest_path,
        &entry.sha256,
        entry.size_bytes,
        on_progress,
    )
}

/// Downloads `url` (strictly `https://`) via `client` and atomically verifies SHA256 before
/// renaming into `dest_path`.
pub fn download_file_verified(
    client: &Client,
    model_id: &str,
    url: &str,
    dest_path: &Path,
    expected_sha256: &str,
    total_bytes: u64,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf, DownloadError> {
    fetch_and_verify(
        client,
        model_id,
        url,
        dest_path,
        expected_sha256,
        total_bytes,
        false,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn fetch_and_verify(
    client: &Client,
    model_id: &str,
    url: &str,
    dest_path: &Path,
    expected_sha256: &str,
    total_bytes: u64,
    allow_loopback_http: bool,
    on_progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf, DownloadError> {
    let allowed = is_https_url(url) || (allow_loopback_http && is_loopback_http_url(url));
    if !allowed {
        return Err(DownloadError::InsecureUrl(url.to_string()));
    }

    let mut response = client
        .get(url)
        .send()
        .map_err(|err| DownloadError::Network(err.to_string()))?;

    if !allow_loopback_http && response.url().scheme() != "https" {
        return Err(DownloadError::InsecureUrl(response.url().to_string()));
    }

    let status = response.status();
    if !status.is_success() {
        return Err(DownloadError::HttpStatus {
            url: url.to_string(),
            status: status.as_u16(),
        });
    }

    let expected_total = if total_bytes > 0 {
        total_bytes
    } else {
        response.content_length().unwrap_or(0)
    };
    stream_to_verified_file(
        &mut response,
        model_id,
        dest_path,
        expected_sha256,
        expected_total,
        on_progress,
    )
}

/// Streams `reader` into a unique sibling `.tmp` file, verifies SHA256 using
/// [`emi_core::verify_file_sha256`], and atomically renames into `dest_path`.
/// Deletes the `.tmp` file on any mismatch or I/O error.
pub fn stream_to_verified_file<R: Read>(
    reader: &mut R,
    model_id: &str,
    dest_path: &Path,
    expected_sha256: &str,
    total_bytes: u64,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf, DownloadError> {
    let parent = dest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| DownloadError::InvalidImport("destination path has no parent".into()))?;
    fs::create_dir_all(parent)?;

    let file_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| DownloadError::InvalidImport("destination path has no filename".into()))?;
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let outcome = (|| -> Result<PathBuf, DownloadError> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;

        let mut buf = vec![0u8; DOWNLOAD_BUFFER_BYTES];
        let mut downloaded: u64 = 0;
        let mut last_reported: u64 = 0;

        on_progress(DownloadProgress {
            id: model_id.to_string(),
            downloaded_bytes: 0,
            total_bytes,
            status: "downloading".to_string(),
        });

        loop {
            let read = reader.read(&mut buf)?;
            if read == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(read as u64);
            if total_bytes > 0 && downloaded > total_bytes {
                return Err(DownloadError::InvalidImport(format!(
                    "download for '{model_id}' exceeded expected size of {total_bytes} bytes"
                )));
            }
            tmp_file.write_all(&buf[..read])?;
            if downloaded.saturating_sub(last_reported) >= PROGRESS_EMIT_STEP_BYTES {
                last_reported = downloaded;
                on_progress(DownloadProgress {
                    id: model_id.to_string(),
                    downloaded_bytes: downloaded,
                    total_bytes,
                    status: "downloading".to_string(),
                });
            }
        }

        tmp_file.flush()?;
        tmp_file.sync_all()?;
        drop(tmp_file);

        on_progress(DownloadProgress {
            id: model_id.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            status: "verifying".to_string(),
        });

        verify_file_sha256(&tmp_path, expected_sha256)?;
        fs::rename(&tmp_path, dest_path)?;

        on_progress(DownloadProgress {
            id: model_id.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            status: "done".to_string(),
        });

        Ok(dest_path.to_path_buf())
    })();

    if outcome.is_err() {
        let _ = fs::remove_file(&tmp_path);
        on_progress(DownloadProgress {
            id: model_id.to_string(),
            downloaded_bytes: 0,
            total_bytes,
            status: "error".to_string(),
        });
    }

    outcome
}

/// Copies a local `.gguf` file atomically into `dest_dir` via a sibling `.tmp` file.
pub fn import_local_gguf(src: &Path, dest_dir: &Path) -> Result<PathBuf, DownloadError> {
    if !src.is_file() {
        return Err(DownloadError::InvalidImport(format!(
            "source file does not exist: {}",
            src.display()
        )));
    }
    let has_gguf_ext = src
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"));
    if !has_gguf_ext {
        return Err(DownloadError::InvalidImport(
            "only .gguf model files can be imported".to_string(),
        ));
    }
    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|name| !name.is_empty() && !name.contains('/') && !name.contains('\\'))
        .ok_or_else(|| DownloadError::InvalidImport("invalid source filename".to_string()))?;

    fs::create_dir_all(dest_dir)?;
    let dest_path = dest_dir.join(file_name);
    let tmp_path = dest_dir.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let outcome = (|| -> Result<PathBuf, DownloadError> {
        let mut src_file = File::open(src)?;
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        io::copy(&mut src_file, &mut tmp_file)?;
        tmp_file.flush()?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        drop(src_file);
        fs::rename(&tmp_path, &dest_path)?;
        Ok(dest_path)
    })();

    if outcome.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{addr}/model.gguf")
    }

    #[test]
    fn loopback_http_rejects_bad_sha256_and_cleans_tmp() {
        let dir = std::env::temp_dir().join(format!("agemir-dl-unit-{}", Uuid::new_v4()));
        let dest = dir.join("model.gguf");
        let url = serve_once(b"tampered-bytes".to_vec());
        let client = Client::new();
        let bad_sha = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

        let err = fetch_and_verify(&client, "m", &url, &dest, bad_sha, 14, true, |_| {})
            .expect_err("bad sha must fail");
        assert!(err.to_string().contains("SHA256 mismatch"), "got {err}");
        assert!(!dest.exists());
        if dir.exists() {
            assert_eq!(fs::read_dir(&dir).expect("read dir").count(), 0);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn bundled_manifest_parses_cleanly() {
        let manifest = load_bundled_manifest().expect("bundled models.toml must parse");
        assert!(!manifest.models.is_empty());
    }

    #[test]
    fn https_redirect_policy_rejects_http_target() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let downgraded_hit = Arc::new(AtomicBool::new(false));
        let hit_clone = Arc::clone(&downgraded_hit);

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        thread::spawn(move || {
            for stream in listener.incoming().flatten().take(2) {
                let mut stream = stream;
                let mut req_buf = [0u8; 1024];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                if req.starts_with("GET /downgraded ") {
                    hit_clone.store(true, Ordering::Release);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                    break;
                }
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{addr}/downgraded\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let client = https_only_client().expect("build https_only_client");
        let err = client
            .get(format!("http://{addr}/start"))
            .send()
            .expect_err("http redirect target must be rejected");
        assert!(
            err.to_string().contains("non-https://") || format!("{err:?}").contains("non-https://"),
            "unexpected redirect error: {err:?}"
        );
        assert!(
            !downgraded_hit.load(Ordering::Acquire),
            "client must never follow redirect to http:// target"
        );
    }

    #[test]
    fn stream_to_verified_file_aborts_when_exceeding_total_bytes() {
        let dir = std::env::temp_dir().join(format!("agemir-dl-oversize-{}", Uuid::new_v4()));
        let dest = dir.join("model.gguf");
        let payload = b"0123456789abcdef";
        let mut cursor = io::Cursor::new(payload.as_slice());
        let expected_sha = "0000000000000000000000000000000000000000000000000000000000000000";

        let err = stream_to_verified_file(&mut cursor, "m", &dest, expected_sha, 8, |_| {})
            .expect_err("oversized stream must abort");
        assert!(err.to_string().contains("exceeded expected size"));
        assert!(!dest.exists());
        if dir.exists() {
            assert_eq!(fs::read_dir(&dir).expect("read dir").count(), 0);
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
