//! Native OS trash/recycle bin implementation (no unmaintained `trash` crate).

use std::path::{Path, PathBuf};

use crate::PlatformError;

/// Moves `path` to the OS native Trash / Recycle Bin.
#[cfg(target_os = "linux")]
pub fn move_to_trash_native(path: &Path) -> Result<PathBuf, PlatformError> {
    let trash_root = linux_trash_root()?;
    move_to_trash_in(path, &trash_root)
}

#[cfg(target_os = "linux")]
fn linux_trash_root() -> Result<PathBuf, PlatformError> {
    if let Some(xdg_data_home) = std::env::var_os("XDG_DATA_HOME") {
        let dir = PathBuf::from(xdg_data_home);
        if !dir.as_os_str().is_empty() && dir.is_absolute() {
            return Ok(dir.join("Trash"));
        }
    }
    dirs::data_local_dir()
        .map(|d| d.join("Trash"))
        .ok_or_else(|| PlatformError::new("unable to determine XDG Trash directory"))
}

/// Moves `path` into a Freedesktop Trash 1.0 hierarchy rooted at `trash_root`.
/// Exposed for deterministic tests that isolate Trash inside a temporary directory.
#[cfg(target_os = "linux")]
pub fn move_to_trash_in(path: &Path, trash_root: &Path) -> Result<PathBuf, PlatformError> {
    use std::fs::{self, OpenOptions};
    use std::io::{ErrorKind, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    use percent_encoding::{percent_encode, AsciiSet, NON_ALPHANUMERIC};

    const TRASH_PATH_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b'/');

    let src_meta = fs::symlink_metadata(path).map_err(|err| {
        PlatformError::new(format!(
            "cannot access '{}' to trash: {err}",
            path.display()
        ))
    })?;

    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|err| PlatformError::new(format!("failed to read current dir: {err}")))?
            .join(path)
    };

    let base_name = abs_path
        .file_name()
        .ok_or_else(|| PlatformError::new(format!("path has no file name: {}", path.display())))?
        .to_string_lossy()
        .into_owned();

    let files_dir = trash_root.join("files");
    let info_dir = trash_root.join("info");
    fs::create_dir_all(&files_dir).map_err(|err| {
        PlatformError::new(format!(
            "failed to create trash files dir '{}': {err}",
            files_dir.display()
        ))
    })?;
    fs::create_dir_all(&info_dir).map_err(|err| {
        PlatformError::new(format!(
            "failed to create trash info dir '{}': {err}",
            info_dir.display()
        ))
    })?;
    let _ = fs::set_permissions(trash_root, fs::Permissions::from_mode(0o700));

    let encoded_path =
        percent_encode(abs_path.as_os_str().as_bytes(), TRASH_PATH_ENCODE_SET).to_string();
    let deletion_date = jiff::Zoned::now().strftime("%Y-%m-%dT%H:%M:%S").to_string();
    let trashinfo_contents =
        format!("[Trash Info]\nPath={encoded_path}\nDeletionDate={deletion_date}\n");

    let (dest_path, info_path, mut info_file) =
        reserve_trash_slot(&files_dir, &info_dir, &base_name, |p| {
            OpenOptions::new().write(true).create_new(true).open(p)
        })
        .map_err(|err| {
            if err.kind() == ErrorKind::AlreadyExists {
                PlatformError::new("failed to allocate unique trash slot")
            } else {
                PlatformError::new(format!("failed to write trashinfo: {err}"))
            }
        })?;

    if let Err(err) = info_file
        .write_all(trashinfo_contents.as_bytes())
        .and_then(|()| info_file.flush())
    {
        let _ = fs::remove_file(&info_path);
        return Err(PlatformError::new(format!(
            "failed writing trashinfo '{}': {err}",
            info_path.display()
        )));
    }
    drop(info_file);

    if let Err(rename_err) = fs::rename(path, &dest_path) {
        if rename_err.raw_os_error() == Some(libc::EXDEV) {
            if let Err(copy_err) = copy_path_recursive(path, &dest_path, &src_meta) {
                remove_path_best_effort(&dest_path);
                let _ = fs::remove_file(&info_path);
                return Err(PlatformError::new(format!(
                    "cross-device trash copy failed for '{}': {copy_err}",
                    path.display()
                )));
            }
            if let Err(rm_err) = remove_path_exact(path, src_meta.file_type().is_dir()) {
                remove_path_best_effort(&dest_path);
                let _ = fs::remove_file(&info_path);
                return Err(PlatformError::new(format!(
                    "cross-device trash remove failed for '{}': {rm_err}",
                    path.display()
                )));
            }
        } else {
            let _ = fs::remove_file(&info_path);
            return Err(PlatformError::new(format!(
                "failed to move '{}' to trash: {rename_err}",
                path.display()
            )));
        }
    }

    Ok(dest_path)
}

#[cfg(target_os = "linux")]
fn reserve_trash_slot<F>(
    files_dir: &Path,
    info_dir: &Path,
    base_name: &str,
    mut create_info: F,
) -> std::io::Result<(PathBuf, PathBuf, std::fs::File)>
where
    F: FnMut(&Path) -> std::io::Result<std::fs::File>,
{
    let (stem, ext) = split_name_ext(base_name);
    for attempt in 0..10_000usize {
        let candidate = if attempt == 0 {
            base_name.to_string()
        } else {
            format!("{stem}_{}{ext}", attempt + 1)
        };
        let dest_path = files_dir.join(&candidate);
        if dest_path.symlink_metadata().is_ok() {
            continue;
        }
        let info_path = info_dir.join(format!("{candidate}.trashinfo"));
        match create_info(&info_path) {
            Ok(file) => return Ok((dest_path, info_path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "exhausted trash filename collision retries",
    ))
}

#[cfg(target_os = "linux")]
fn split_name_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
        _ => (name, ""),
    }
}

#[cfg(target_os = "linux")]
fn copy_path_recursive(src: &Path, dst: &Path, meta: &std::fs::Metadata) -> std::io::Result<()> {
    use std::fs;
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = fs::read_link(src)?;
        std::os::unix::fs::symlink(target, dst)?;
        Ok(())
    } else if ft.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let child_src = entry.path();
            let child_dst = dst.join(entry.file_name());
            let child_meta = fs::symlink_metadata(&child_src)?;
            copy_path_recursive(&child_src, &child_dst, &child_meta)?;
        }
        fs::set_permissions(dst, meta.permissions())?;
        Ok(())
    } else {
        fs::copy(src, dst)?;
        fs::set_permissions(dst, meta.permissions())?;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn remove_path_exact(path: &Path, is_real_dir: bool) -> std::io::Result<()> {
    if is_real_dir {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(target_os = "linux")]
fn remove_path_best_effort(path: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let _ = remove_path_exact(path, meta.file_type().is_dir());
    }
}

/// Moves `path` to the Windows Recycle Bin using `SHFileOperationW`.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn move_to_trash_native(path: &Path) -> Result<PathBuf, PlatformError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };

    if let Err(err) = std::fs::symlink_metadata(path) {
        return Err(PlatformError::new(format!(
            "cannot access '{}' to trash: {err}",
            path.display()
        )));
    }

    let abs_path = std::path::absolute(path).map_err(|err| {
        PlatformError::new(format!(
            "failed to absolutize path '{}': {err}",
            path.display()
        ))
    })?;

    let mut wide: Vec<u16> = abs_path.as_os_str().encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let flags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16;
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR::from_raw(wide.as_ptr()),
        fFlags: flags,
        ..Default::default()
    };

    // SAFETY: `wide` is double-null-terminated UTF-16 and lives for the entire call; `op` is a valid stack struct.
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 || op.fAnyOperationsAborted.as_bool() {
        return Err(PlatformError::new(format!(
            "SHFileOperationW failed for '{}' (code {rc}, aborted={})",
            abs_path.display(),
            op.fAnyOperationsAborted.as_bool()
        )));
    }
    Ok(abs_path)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn move_to_trash_native(_path: &Path) -> Result<PathBuf, PlatformError> {
    Err(PlatformError::new("native trash is unsupported on this OS"))
}
