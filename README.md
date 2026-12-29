# 📁 RFS - Rust File System

**RFS** is a simple and extensible Rust library that abstracts basic file system operations like creating, reading, writing, and deleting files and directories.

---

## ✨ Features

- Create and write to files
- Read files as `String` or raw bytes
- Read files of any size in pieces, without loading them whole
- Create directories (including nested ones)
- Delete, rename, inspect and list files/directories
- Optional atomic writes (temporary file + atomic publish, never truncating the original)
- Trait-based interface: easy to test and extend

---

## 🔧 Usage

```rust
use rfs_br::file_system::{FileSystem, LocalFileSystem};

fn main() -> std::io::Result<()> {
    let fs = LocalFileSystem::new();

    fs.create_file("example.txt", b"Hello, world!")?;
    fs.write_file("example.txt", b"\nAppended content")?;

    let content = fs.read_file("example.txt")?;
    println!("{}", content);

    fs.delete_file("example.txt")?;
    Ok(())
}
```

## 🔒 Atomic writes

By default, writes go directly to the file. Enable atomic mode on `LocalFileSystem`
when a failed or interrupted write must never truncate or corrupt an existing file:

```rust
use rfs_br::file_system::{FileSystem, LocalFileSystem};

fn main() -> std::io::Result<()> {
    let fs = LocalFileSystem::new().with_atomic(true);

    fs.create_file("example.txt", b"Original content")?;
    // The existing file is replaced only after the new content is fully written.
    fs.create_file("example.txt", b"Updated content")?;
    // write_file still appends, using the same atomic replacement.
    fs.write_file("example.txt", b" + more")?;

    assert_eq!(fs.read_file("example.txt")?, "Updated content + more");
    fs.delete_file("example.txt")?;
    Ok(())
}
```

Atomic mode stages content in a private temporary file in the same directory and
publishes it atomically. On Unix, existing file permissions are preserved and new
files respect the process `umask`.

Options:
- `with_follow_symlinks(false)`: replace the symlink itself instead of updating its target (default follows the target).
- `with_sync(false)`: skip `fsync` for faster frequent saves.

Helpers:
- `create_new(path, content)`: fails if the file already exists.
- `rename(from, to)`: fails if destination already exists.
- `read_range(path, offset, len)`: reads only a piece of a file, for files too big to load whole.
- `open_at(path, offset)`: opens a file for streaming from a position.
- `read_bytes`, `metadata`, `exists`, `canonicalize`, `list_dir`.
- `rfs_br::TEMP_PREFIX` / `rfs_br::is_temp_file(name)` to filter temporary files.