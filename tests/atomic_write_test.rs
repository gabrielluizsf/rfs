use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};

use rfs_br::file_system::{FileSystem, LocalFileSystem};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rfs-atomic-{name}-{}-{}",
            std::process::id(),
            DIR_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    fn entries(&self) -> Vec<String> {
        fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }

    fn has_temp_files(&self) -> bool {
        self.entries().iter().any(|name| name.starts_with(".rfs-tmp-"))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn atomic_flag_defaults_to_false() {
    assert!(!LocalFileSystem::new().atomic);
    assert!(!LocalFileSystem::default().atomic);
    assert!(LocalFileSystem::new().with_atomic(true).atomic);
    assert!(!LocalFileSystem::new().with_atomic(true).with_atomic(false).atomic);
}

#[test]
fn atomic_create_file_replaces_content() {
    let dir = TestDir::new("create");
    let fs = LocalFileSystem::new().with_atomic(true);
    let file = dir.path("file.txt");

    fs.create_file(&file, b"old content").unwrap();
    fs.create_file(&file, b"new content").unwrap();

    assert_eq!(fs.read_file(&file).unwrap(), "new content");
    assert!(!dir.has_temp_files());
}

#[test]
fn atomic_write_file_appends_content() {
    let dir = TestDir::new("append");
    let fs = LocalFileSystem::new().with_atomic(true);
    let file = dir.path("file.txt");

    fs.create_file(&file, b"first").unwrap();
    fs.write_file(&file, b"-second").unwrap();
    assert_eq!(fs.read_file(&file).unwrap(), "first-second");
    assert!(!dir.has_temp_files());
}

#[test]
fn atomic_write_file_requires_existing_file() {
    let dir = TestDir::new("append-missing");
    let atomic = LocalFileSystem::new().with_atomic(true);
    let plain = LocalFileSystem::new();
    let file = dir.path("missing.txt");

    let plain_err = plain.write_file(&file, b"created").unwrap_err();
    let atomic_err = atomic.write_file(&file, b"created").unwrap_err();

    assert_eq!(plain_err.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(atomic_err.kind(), std::io::ErrorKind::NotFound);
    assert!(!dir.has_temp_files());
}

#[test]
fn failed_atomic_write_does_not_truncate_existing_file() {
    let dir = TestDir::new("failure");
    let fs = LocalFileSystem::new().with_atomic(true);
    let blocker = dir.path("blocker.txt");
    fs.create_file(&blocker, b"must stay intact").unwrap();

    let impossible = format!("{blocker}/child.txt");
    assert!(fs.create_file(&impossible, b"replacement").is_err());
    assert_eq!(fs.read_file(&blocker).unwrap(), "must stay intact");

    assert!(fs.write_file(&impossible, b"more data").is_err());
    assert_eq!(fs.read_file(&blocker).unwrap(), "must stay intact");
    assert!(!dir.has_temp_files());
}

#[test]
fn failed_atomic_rename_cleans_up_temp_file() {
    let dir = TestDir::new("rename-failure");
    let fs = LocalFileSystem::new().with_atomic(true);
    let target_dir = dir.path("target_dir");
    fs.create_dir(&target_dir).unwrap();

    assert!(fs.create_file(&target_dir, b"content").is_err());
    assert_eq!(dir.entries(), vec!["target_dir"]);
}

#[cfg(unix)]
#[test]
fn atomic_create_replaces_symlink_without_touching_target() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let dir = TestDir::new("symlink");
    let fs = LocalFileSystem::new().with_atomic(true);
    let secret = dir.path("secret.txt");
    let link = dir.path("link.txt");
    fs.create_file(&secret, b"secret").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
    symlink(&secret, &link).unwrap();

    fs.create_file(&link, b"replacement").unwrap();

    assert_eq!(fs.read_file(&link).unwrap(), "replacement");
    assert_eq!(fs.read_file(&secret).unwrap(), "secret");
    let metadata = fs::symlink_metadata(&link).unwrap();
    assert!(!metadata.file_type().is_symlink());
    assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn atomic_write_preserves_existing_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new("permissions");
    let fs = LocalFileSystem::new().with_atomic(true);
    let file = dir.path("file.txt");
    fs.create_file(&file, b"old").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

    fs.create_file(&file, b"new").unwrap();

    assert_eq!(fs.read_file(&file).unwrap(), "new");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640
    );

    let fresh = dir.path("fresh.txt");
    fs.create_file(&fresh, b"private").unwrap();
    assert_eq!(
        fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn concurrent_atomic_creates_never_mix_content() {
    let dir = TestDir::new("concurrent");
    let fs = LocalFileSystem::new().with_atomic(true);
    let file = Arc::new(dir.path("shared.txt"));
    let barrier = Arc::new(Barrier::new(8));
    let candidates: Vec<String> = (0..8)
        .map(|index| format!("version-{index:02}-{}", "x".repeat(4096)))
        .collect();

    let handles: Vec<_> = candidates
        .iter()
        .cloned()
        .map(|payload| {
            let file = Arc::clone(&file);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                fs.create_file(&file, payload.as_bytes()).unwrap();
            })
        })
        .collect();

    for handle in handles {
        handle.join().unwrap();
    }

    let content = fs.read_file(&file).unwrap();
    assert!(
        candidates.iter().any(|candidate| candidate == &content),
        "content was mixed or truncated"
    );
    assert!(!dir.has_temp_files());
}
