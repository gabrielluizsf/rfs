use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Controls how an atomic write is published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PublishMode {
    Replace,
    CreateNew,
}

/// Parameters for an atomic write.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AtomicWrite<'a> {
    pub target: &'a Path,
    pub content: &'a [u8],
    pub append: bool,
    pub follow_symlinks: bool,
    pub sync: bool,
    pub publish: PublishMode,
}

/// Writes content by staging it in a temporary sibling file and publishing it
/// atomically, so the previous file is never truncated in place.
pub(crate) fn atomic_write(req: AtomicWrite<'_>) -> io::Result<()> {
    let target = resolve_target(req.target, req.follow_symlinks, req.publish)?;
    let target = target.as_path();
    ensure_target_allowed(target, req.publish)?;

    let parent = parent_dir(target);
    let (file, path) = create_temp(parent, is_regular_file(target))?;
    let mut temp = TempFileGuard {
        file: Some(file),
        path,
        committed: false,
    };

    if req.append {
        copy_existing(target, temp.file.as_mut().expect("temp file is open"))?;
    }

    let handle = temp.file.as_mut().expect("temp file is open");
    handle.write_all(req.content)?;
    apply_permissions(handle, target)?;
    if req.sync {
        handle.sync_all()?;
    }

    // Windows cannot rename a file while it is still open.
    drop(temp.file.take());
    match req.publish {
        PublishMode::Replace => {
            fs::rename(&temp.path, target)?;
        }
        PublishMode::CreateNew => {
            fs::hard_link(&temp.path, target)?;
            fs::remove_file(&temp.path)?;
        }
    }
    temp.committed = true;
    if req.sync {
        sync_parent(parent);
    }
    Ok(())
}

fn resolve_target(
    target: &Path,
    follow_symlinks: bool,
    publish: PublishMode,
) -> io::Result<PathBuf> {
    if !follow_symlinks || publish == PublishMode::CreateNew {
        return Ok(target.to_path_buf());
    }
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() => fs::canonicalize(target),
        Ok(_) => Ok(target.to_path_buf()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target.to_path_buf()),
        Err(error) => Err(error),
    }
}

fn ensure_target_allowed(target: &Path, publish: PublishMode) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(metadata) => {
            if publish == PublishMode::CreateNew {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "target file already exists",
                ));
            }
            if metadata.permissions().readonly() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "target file is read-only",
                ));
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

struct TempFileGuard {
    file: Option<File>,
    path: PathBuf,
    committed: bool,
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        drop(self.file.take());
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn parent_dir(target: &Path) -> &Path {
    match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

fn is_regular_file(target: &Path) -> bool {
    fs::symlink_metadata(target).is_ok_and(|metadata| metadata.is_file())
}

/// Creates the staging file. With `private`, only the owner can open it on Unix: the
/// target already has its own permissions, which are applied after the content is written.
fn create_temp(parent: &Path, private: bool) -> io::Result<(File, PathBuf)> {
    for _ in 0..128 {
        let path = parent.join(format!("{}{}", crate::TEMP_PREFIX, temp_token()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(if private { 0o600 } else { 0o666 });
        }
        #[cfg(not(unix))]
        let _ = private;
        match options.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not create a unique temporary file",
    ))
}

fn copy_existing(target: &Path, temp: &mut File) -> io::Result<()> {
    let mut existing = File::open(target)?;
    io::copy(&mut existing, temp).map(|_| ())
}

fn apply_permissions(temp: &File, target: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        if let Ok(metadata) = fs::symlink_metadata(target) {
            if metadata.is_file() {
                // File::set_permissions uses fchmod on Unix, avoiding a path race.
                temp.set_permissions(metadata.permissions())?;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = (temp, target);
    Ok(())
}

#[cfg(unix)]
fn sync_parent(parent: &Path) {
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_parent(_parent: &Path) {}

fn temp_token() -> String {
    let mut entropy = [0u8; 8];
    #[cfg(unix)]
    {
        if File::open("/dev/urandom")
            .and_then(|mut source| source.read_exact(&mut entropy))
            .is_err()
        {
            fill_fallback(&mut entropy);
        }
    }
    #[cfg(not(unix))]
    fill_fallback(&mut entropy);

    let mut token = String::with_capacity(entropy.len() * 2);
    for byte in entropy {
        token.push_str(&format!("{byte:02x}"));
    }
    token
}

fn fill_fallback(entropy: &mut [u8]) {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let value = nanos ^ counter.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ pid.rotate_left(32);
    entropy.copy_from_slice(&value.to_ne_bytes());
}
