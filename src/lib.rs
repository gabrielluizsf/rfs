mod atomic;
pub mod file_system;

/// Prefix used by atomic temporary files created by this crate.
pub const TEMP_PREFIX: &str = ".rfs-tmp-";

/// Returns true when a file name was created as an atomic temporary file by this crate.
pub fn is_temp_file(name: &str) -> bool {
    name.starts_with(TEMP_PREFIX)
}
