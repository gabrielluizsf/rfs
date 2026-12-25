use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Writes `content` to `target` by staging it in a temporary sibling file and
/// publishing it with an atomic rename, so the previous file is never truncated
/// in place.
///
/// When `append` is true, the current content of `target` is copied into the
/// temporary file before `content` is appended.
pub(crate) fn atomic_write(target: &Path, content: &[u8], append: bool) -> io::Result<()> {
    let parent = parent_dir(target);
    let (file, path) = create_temp(parent)?;
    let mut temp = TempFileGuard {
        file: Some(file),
        path,
        committed: false,
    };

    if append {
        copy_existing(target, temp.file.as_mut().expect("temp file is open"))?;
    }

    let handle = temp.file.as_mut().expect("temp file is open");
    handle.write_all(content)?;
    handle.sync_all()?;
    apply_permissions(handle, target)?;

    // Windows cannot rename a file while it is still open.
    drop(temp.file.take());
    fs::rename(&temp.path, target)?;
    temp.committed = true;
    sync_parent(parent);
    Ok(())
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

fn create_temp(parent: &Path) -> io::Result<(File, PathBuf)> {
    for _ in 0..128 {
        let path = parent.join(format!(".rfs-tmp-{}", temp_token()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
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
