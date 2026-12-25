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
        self.entries()
            .iter()
            .any(|name| name.starts_with(".rfs-tmp-"))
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
    assert!(
        !LocalFileSystem::new()
            .with_atomic(true)
            .with_atomic(false)
            .atomic
    );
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
    let fs = LocalFileSystem::new()
        .with_atomic(true)
        .with_follow_symlinks(false);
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
    let plain = dir.path("plain.txt");
    LocalFileSystem::new().create_file(&plain, b"x").unwrap();
    let plain_mode = fs::metadata(&plain).unwrap().permissions().mode() & 0o777;
    assert_eq!(metadata.permissions().mode() & 0o777, plain_mode);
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
    let plain = dir.path("plain.txt");
    fs.create_file(&fresh, b"private").unwrap();
    LocalFileSystem::new()
        .create_file(&plain, b"private")
        .unwrap();
    let atomic_mode = fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
    let plain_mode = fs::metadata(&plain).unwrap().permissions().mode() & 0o777;
    assert_eq!(atomic_mode, plain_mode);
}

#[cfg(unix)]
#[test]
fn atomic_create_new_file_uses_umask_compatible_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new("umask-mode");
    let fs = LocalFileSystem::new().with_atomic(true);
    let atomic_file = dir.path("atomic.txt");
    let plain_file = dir.path("plain.txt");

    fs.create_file(&atomic_file, b"hello").unwrap();
    LocalFileSystem::new()
        .create_file(&plain_file, b"hello")
        .unwrap();

    let atomic_mode = std::fs::metadata(&atomic_file)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    let plain_mode = std::fs::metadata(&plain_file).unwrap().permissions().mode() & 0o777;
    assert_eq!(atomic_mode, plain_mode);
}

#[cfg(unix)]
#[test]
fn atomic_follow_symlinks_replaces_target_not_link() {
    use std::os::unix::fs::symlink;

    let dir = TestDir::new("follow-symlink");
    let fs = LocalFileSystem::new().with_atomic(true);
    let target = dir.path("target.txt");
    let link = dir.path("link.txt");
    LocalFileSystem::new().create_file(&target, b"old").unwrap();
    symlink(&target, &link).unwrap();

    fs.create_file(&link, b"new").unwrap();

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
    assert!(std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
}

#[cfg(unix)]
#[test]
fn atomic_follow_symlinks_false_replaces_link() {
    use std::os::unix::fs::symlink;

    let dir = TestDir::new("follow-symlink-false");
    let fs = LocalFileSystem::new()
        .with_atomic(true)
        .with_follow_symlinks(false);
    let target = dir.path("target.txt");
    let link = dir.path("link.txt");
    LocalFileSystem::new().create_file(&target, b"old").unwrap();
    symlink(&target, &link).unwrap();

    fs.create_file(&link, b"new").unwrap();

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    assert!(!std::fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(std::fs::read_to_string(&link).unwrap(), "new");
}

#[cfg(unix)]
#[test]
fn atomic_write_refuses_readonly_target() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TestDir::new("readonly");
    let fs = LocalFileSystem::new().with_atomic(true);
    let file = dir.path("readonly.txt");
    LocalFileSystem::new().create_file(&file, b"old").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();

    let err = fs.create_file(&file, b"new").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "old");

    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn create_new_fails_when_exists() {
    let dir = TestDir::new("create-new");
    let fs = LocalFileSystem::new().with_atomic(true);
    let file = dir.path("file.txt");
    fs.create_new(&file, b"one").unwrap();
    let err = fs.create_new(&file, b"two").unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one");
}

#[test]
fn rename_fails_when_destination_exists() {
    let dir = TestDir::new("rename");
    let fs = LocalFileSystem::new();
    let from = dir.path("from.txt");
    let to = dir.path("to.txt");
    fs.create_file(&from, b"a").unwrap();
    fs.create_file(&to, b"b").unwrap();
    let err = fs.rename(&from, &to).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
}

#[test]
fn read_bytes_and_metadata_and_list_dir_work() {
    let dir = TestDir::new("extras");
    let fs = LocalFileSystem::new();
    let file = dir.path("file.bin");
    let sub = dir.path("sub");
    fs.create_file(&file, &[0xff, 0x00, 0x41]).unwrap();
    fs.create_dir(&sub).unwrap();

    assert_eq!(fs.read_bytes(&file).unwrap(), vec![0xff, 0x00, 0x41]);
    let meta = fs.metadata(&file).unwrap();
    assert!(meta.is_file());
    assert!(!meta.is_dir());
    assert_eq!(meta.len(), 3);
    assert!(fs.exists(&file).unwrap());
    assert!(!fs.exists(dir.path("missing")).unwrap());

    let entries = fs.list_dir(&dir.0).unwrap();
    assert!(entries.iter().any(|e| e.name == "file.bin" && !e.is_dir));
    assert!(entries.iter().any(|e| e.name == "sub" && e.is_dir));
}

#[test]
fn temp_prefix_helper_is_exposed() {
    assert!(rfs_br::is_temp_file(".rfs-tmp-abc"));
    assert!(!rfs_br::is_temp_file("file.txt"));
}

#[test]
fn compat_value_allows_unit_style_calls() {
    let dir = TestDir::new("compat");
    let file = dir.path("compat.txt");
    rfs_br::file_system::LocalFileSystem
        .create_file(&file, b"ok")
        .unwrap();
    let content = rfs_br::file_system::LocalFileSystem
        .read_file(&file)
        .unwrap();
    assert_eq!(content, "ok");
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
