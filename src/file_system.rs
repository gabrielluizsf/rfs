use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;

use crate::atomic::atomic_write;

#[warn(dead_code)]
/// A trait defining a generic file system interface for file and directory operations.
///
/// This trait provides methods for basic file system interactions such as creating,
/// writing, reading, and deleting files and directories.
///
/// # Methods
///
/// - `create_file`: Creates a new file with the given content
/// - `create_dir`: Creates a directory (or nested directories)
/// - `write_file`: Appends content to an existing file
/// - `read_file`: Reads the entire content of a file as a string
/// - `delete_file`: Removes a specific file
/// - `delete_dir`: Removes a directory and its contents
///
/// # Errors
///
/// All methods return `io::Result<()>`, which allows handling of potential I/O errors
/// during file system operations.
pub trait FileSystem {
    fn create_file(&self, file: &str, content: &[u8]) -> io::Result<()>;
    fn create_dir(&self, path: &str) -> io::Result<()>;
    fn write_file(&self, file: &str, content: &[u8]) -> io::Result<()>;
    fn read_file(&self, file: &str) -> io::Result<String>;
    fn delete_file(&self, file: &str) -> io::Result<()>;
    fn delete_dir(&self, path: &str) -> io::Result<()>;
}

/// A local file system implementation that provides concrete methods for file system operations.
///
/// This struct implements the `FileSystem` trait, enabling standard file and directory
/// manipulation methods using the local machine's file system.
///
/// When `atomic` is enabled, `create_file` and `write_file` stage the new content in a
/// private temporary file in the same directory and publish it with an atomic rename,
/// so a failed write never truncates or corrupts the existing file. On Unix, existing
/// file permissions are preserved and new files are created with mode `0o600`.
/// With atomic writes, `write_file` still appends, by copying the existing content
/// into the temporary file before adding the new bytes.
///
/// # Examples
///
/// ```
/// use rfs_br::file_system::{FileSystem, LocalFileSystem};
///
/// # fn main() -> std::io::Result<()> {
/// let fs = LocalFileSystem::new().with_atomic(true);
/// fs.create_file("example.txt", b"Hello, world!")?;
/// fs.write_file("example.txt", b" Updated content")?;
/// assert_eq!(fs.read_file("example.txt")?, "Hello, world! Updated content");
/// fs.delete_file("example.txt")?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalFileSystem {
    /// Enables atomic writes (disabled by default).
    pub atomic: bool,
}

impl LocalFileSystem {
    /// Creates a local file system with atomic writes disabled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets whether `create_file` and `write_file` use atomic replacement.
    pub fn with_atomic(mut self, atomic: bool) -> Self {
        self.atomic = atomic;
        self
    }
}

impl FileSystem for LocalFileSystem {
    fn create_file(&self, file: &str, content: &[u8]) -> io::Result<()> {
        if self.atomic {
            return atomic_write(Path::new(file), content, false);
        }
        let mut f = fs::File::create(file)?;
        f.write_all(content)
    }

    fn create_dir(&self, path: &str) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn write_file(&self, file: &str, content: &[u8]) -> io::Result<()> {
        if self.atomic {
            return atomic_write(Path::new(file), content, true);
        }
        let mut f = fs::OpenOptions::new().append(true).open(file)?;
        f.write_all(content)
    }

    fn read_file(&self, file: &str) -> io::Result<String> {
        let mut f = fs::File::open(file)?;
        let mut content = String::new();
        f.read_to_string(&mut content)?;
        Ok(content)
    }

    fn delete_file(&self, file: &str) -> io::Result<()> {
        fs::remove_file(file)
    }
    fn delete_dir(&self, path: &str) -> io::Result<()> {
        fs::remove_dir_all(path)
    }
}
