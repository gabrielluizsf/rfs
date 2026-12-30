use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::atomic::{atomic_write, AtomicWrite, PublishMode};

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
/// so a failed write never truncates or corrupts the existing file.
///
/// Behavior details:
/// - existing file permissions are preserved (Unix copies mode from the target), and
///   until then only the owner can read the temporary file;
/// - new files use the process umask (temporary file created with mode `0o666` on Unix);
/// - by default a final symlink is followed and its target is updated; use
///   `with_follow_symlinks(false)` to replace the symlink itself;
/// - read-only targets are rejected with `PermissionDenied`;
/// - `sync` is enabled by default and can be disabled with `with_sync(false)`.
///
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
#[derive(Debug, Clone, Copy)]
pub struct LocalFileSystem {
    /// Enables atomic writes (disabled by default).
    pub atomic: bool,
    /// When true, atomic writes follow a final symbolic link and replace its
    /// target file instead of replacing the link itself.
    pub follow_symlinks: bool,
    /// When true, atomic writes sync file and parent directory before/after rename.
    pub sync: bool,
}

impl Default for LocalFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalFileSystem {
    /// Creates a local file system with atomic writes disabled.
    pub const fn new() -> Self {
        Self {
            atomic: false,
            follow_symlinks: true,
            sync: true,
        }
    }

    /// Sets whether `create_file` and `write_file` use atomic replacement.
    pub const fn with_atomic(mut self, atomic: bool) -> Self {
        self.atomic = atomic;
        self
    }

    /// Sets whether atomic writes follow a final symbolic link and update its target.
    pub const fn with_follow_symlinks(mut self, follow_symlinks: bool) -> Self {
        self.follow_symlinks = follow_symlinks;
        self
    }

    /// Sets whether atomic writes fsync the temp file and parent directory.
    pub const fn with_sync(mut self, sync: bool) -> Self {
        self.sync = sync;
        self
    }
}

/// Backward-compatible value so `LocalFileSystem.create_file(...)` keeps working.
#[allow(non_upper_case_globals)]
pub const LocalFileSystem: LocalFileSystem = LocalFileSystem::new();

impl LocalFileSystem {
    fn atomic_request<'a>(
        &'a self,
        path: &'a Path,
        content: &'a [u8],
        append: bool,
        publish: PublishMode,
    ) -> AtomicWrite<'a> {
        AtomicWrite {
            target: path,
            content,
            append,
            follow_symlinks: self.follow_symlinks,
            sync: self.sync,
            publish,
        }
    }

    /// Reads a file as raw bytes.
    pub fn read_bytes<P: AsRef<Path>>(&self, path: P) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    /// Opens a file for streaming, starting at `offset`.
    ///
    /// Use it to go through a file of any size without loading it whole.
    pub fn open_at<P: AsRef<Path>>(&self, path: P, offset: u64) -> io::Result<fs::File> {
        let mut file = fs::File::open(path)?;
        file.seek(SeekFrom::Start(offset))?;
        Ok(file)
    }

    /// Reads at most `len` bytes starting at `offset`.
    ///
    /// Returns fewer bytes when the file ends first, and none when `offset` is past the end.
    pub fn read_range<P: AsRef<Path>>(
        &self,
        path: P,
        offset: u64,
        len: u64,
    ) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        self.open_at(path, offset)?
            .take(len)
            .read_to_end(&mut out)?;
        Ok(out)
    }

    /// Writes bytes atomically only when the target does not already exist.
    pub fn create_new<P: AsRef<Path>>(&self, path: P, content: &[u8]) -> io::Result<()> {
        let path = path.as_ref();
        if self.atomic {
            return atomic_write(self.atomic_request(path, content, false, PublishMode::CreateNew));
        }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o666);
        }
        let mut file = options.open(path)?;
        file.write_all(content)
    }

    /// Renames a path and fails if the destination already exists.
    pub fn rename<P: AsRef<Path>, Q: AsRef<Path>>(&self, from: P, to: Q) -> io::Result<()> {
        let to = to.as_ref();
        match fs::symlink_metadata(to) {
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "destination already exists",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(from, to),
            Err(error) => Err(error),
        }
    }

    /// Returns metadata for a path without following the final symlink.
    pub fn metadata<P: AsRef<Path>>(&self, path: P) -> io::Result<FileMetadata> {
        let metadata = fs::symlink_metadata(path)?;
        Ok(FileMetadata::from_std(metadata))
    }

    /// Returns true when the path exists.
    pub fn exists<P: AsRef<Path>>(&self, path: P) -> io::Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Returns the canonical absolute path.
    pub fn canonicalize<P: AsRef<Path>>(&self, path: P) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }

    /// Lists entries in a directory.
    pub fn list_dir<P: AsRef<Path>>(&self, path: P) -> io::Result<Vec<DirEntryInfo>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            entries.push(DirEntryInfo {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path(),
                is_dir: file_type.is_dir(),
                is_symlink: file_type.is_symlink(),
            });
        }
        Ok(entries)
    }
}

/// Metadata for a file system entry.
#[derive(Debug, Clone, Copy)]
pub struct FileMetadata {
    is_dir: bool,
    is_file: bool,
    is_symlink: bool,
    len: u64,
    readonly: bool,
}

impl FileMetadata {
    fn from_std(metadata: fs::Metadata) -> Self {
        let file_type = metadata.file_type();
        Self {
            is_dir: file_type.is_dir(),
            is_file: file_type.is_file(),
            is_symlink: file_type.is_symlink(),
            len: metadata.len(),
            readonly: metadata.permissions().readonly(),
        }
    }

    pub fn is_dir(&self) -> bool {
        self.is_dir
    }
    pub fn is_file(&self) -> bool {
        self.is_file
    }
    pub fn is_symlink(&self) -> bool {
        self.is_symlink
    }
    pub fn len(&self) -> u64 {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn readonly(&self) -> bool {
        self.readonly
    }
}

/// Entry returned by `LocalFileSystem::list_dir`.
#[derive(Debug, Clone)]
pub struct DirEntryInfo {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_symlink: bool,
}

impl FileSystem for LocalFileSystem {
    fn create_file(&self, file: &str, content: &[u8]) -> io::Result<()> {
        if self.atomic {
            return atomic_write(self.atomic_request(
                Path::new(file),
                content,
                false,
                PublishMode::Replace,
            ));
        }
        let mut f = fs::File::create(file)?;
        f.write_all(content)
    }

    fn create_dir(&self, path: &str) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn write_file(&self, file: &str, content: &[u8]) -> io::Result<()> {
        if self.atomic {
            return atomic_write(self.atomic_request(
                Path::new(file),
                content,
                true,
                PublishMode::Replace,
            ));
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
