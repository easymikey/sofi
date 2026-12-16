use std::{fs, io, path::Path};

/// Write a fixture.
/// # Errors
/// Returns the write error.
pub fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    fs::write(path, contents)
}

/// Create a fixture directory.
/// # Errors
/// Returns the creation error.
pub fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir(path)
}

/// Create a sparse fixture.
/// # Errors
/// Returns a creation or resize error.
pub fn sparse(path: &Path, len: u64) -> io::Result<()> {
    fs::File::create(path)?.set_len(len)
}

/// Read a fixture as UTF-8.
/// # Errors
/// Returns a read or decoding error.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    fs::read_to_string(path)
}

#[cfg(unix)]
/// Create a symbolic link.
/// # Errors
/// Returns the link error.
pub fn symlink(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    std::os::unix::fs::symlink(from, to)
}

#[cfg(unix)]
/// Set Unix permissions.
/// # Errors
/// Returns the permissions error.
pub fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

/// Set the modification time without changing contents.
/// # Errors
/// Returns an open or timestamp error.
pub fn set_modified(path: &Path, since_epoch: std::time::Duration) -> io::Result<()> {
    fs::File::options().write(true).open(path)?.set_modified(std::time::UNIX_EPOCH + since_epoch)
}
