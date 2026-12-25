# 📁 RFS - Rust File System

**RFS** is a simple and extensible Rust library that abstracts basic file system operations like creating, reading, writing, and deleting files and directories.

---

## ✨ Features

- Create and write to files
- Read files as `String`
- Create directories (including nested ones)
- Delete files and directories
- Optional atomic writes (temporary file + rename, never truncating the original)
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
publishes it with an atomic rename. On Unix, existing file permissions are
preserved and new files are created with mode `0o600`.