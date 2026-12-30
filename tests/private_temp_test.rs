#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use rfs_br::file_system::{FileSystem, LocalFileSystem};

const ATTEMPTS: usize = 50;

/// Permission bits of every temporary file currently in the directory.
fn temp_modes(dir: &Path) -> Vec<u32> {
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|entry| rfs_br::is_temp_file(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.permissions().mode() & 0o777)
        .collect()
}

/// Runs `write` while watching the directory, until a temporary file was seen.
fn watch_temp_modes(dir: &Path, write: impl Fn() + Sync) -> Vec<u32> {
    let mut seen = Vec::new();
    for _ in 0..ATTEMPTS {
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                write();
                done.store(true, Ordering::Release);
            });
            while !done.load(Ordering::Acquire) {
                seen.extend(temp_modes(dir));
            }
        });
        if !seen.is_empty() {
            break;
        }
    }
    assert!(!seen.is_empty(), "the temporary file was never observed");
    seen
}

fn check_private(name: &str, write: impl Fn(&LocalFileSystem, &Path) + Sync) {
    let dir = std::env::temp_dir().join(format!("rfs-private-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("secret.key");
    fs::write(&file, vec![b'x'; 8 << 20]).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();

    let local = LocalFileSystem::new().with_atomic(true).with_sync(false);
    let seen = watch_temp_modes(&dir, || write(&local, &file));
    let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    fs::remove_dir_all(&dir).unwrap();

    assert!(
        seen.iter().all(|mode| mode & 0o077 == 0),
        "other users could read the temporary file: {}",
        seen.iter()
            .map(|mode| format!("{mode:o} "))
            .collect::<String>()
    );
    assert_eq!(mode, 0o600);
}

#[test]
fn replacing_a_private_file_never_exposes_its_content() {
    let content = vec![b'y'; 8 << 20];
    check_private("replace", |local, file| {
        local.create_file(file.to_str().unwrap(), &content).unwrap();
    });
}

#[test]
fn appending_to_a_private_file_never_exposes_its_content() {
    check_private("append", |local, file| {
        local.write_file(file.to_str().unwrap(), b"more").unwrap();
    });
}
