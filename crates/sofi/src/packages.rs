//! Resolves npm package specifiers and locates tarballs in Sofi's digest-addressed cache.

#[cfg(feature = "packages")]
use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(feature = "packages")]
use oxc_resolver::{FileSystem, FileSystemOs};
#[cfg(feature = "packages")]
use serde::{Deserialize, de::IgnoredAny};
#[cfg(feature = "packages")]
use sofi_types::codegen::Error;
#[cfg(feature = "packages")]
use sofi_types::{cargo_toml::CargoToml, integrity::Integrity, pin::Pins};

pub(crate) mod exports;
#[cfg(test)]
mod exports_cases;

/// Stores unpacked npm packages under `npm/<algorithm>/<hex>/` keyed by tarball [`Integrity`].
///
/// # Examples
///
/// ```
/// # use sofi::Integrity;
/// # let sri: Integrity = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?;
/// let lit = sofi::Cache::new("/c").package(&sri);
/// assert!(lit.path().starts_with("/c/npm/sha512"));
/// # Ok::<(), sofi::ParseError>(())
/// ```
#[cfg(feature = "packages")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    root: PathBuf,
}

#[cfg(feature = "packages")]
impl Cache {
    /// Creates a [`Cache`] rooted at `root`.
    ///
    /// # Examples
    ///
    /// ```
    /// let cache = sofi::Cache::new("../../tests/fixtures/cache");
    /// # let _ = cache;
    /// ```
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Resolves the current user's cache (`$XDG_CACHE_HOME/sofi`, `~/.cache/sofi`, or `%LOCALAPPDATA%\sofi`).
    ///
    /// # Examples
    ///
    /// ```
    /// let cache = sofi::Cache::user();
    /// # let _ = cache;
    /// ```
    #[must_use]
    pub fn user() -> Option<Self> {
        Self::from_env(crate::build_host::env_path)
    }

    pub(crate) fn from_env(var: impl FnMut(&'static str) -> Option<PathBuf>) -> Option<Self> {
        user_root(var).map(Self::new)
    }

    /// Returns the [`PackageDir`] for a tarball with digest `integrity`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi::Integrity;
    /// # let sri: Integrity = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?;
    /// let dir = sofi::Cache::new("/c").package(&sri);
    /// assert!(dir.path().starts_with("/c/npm/sha512"));
    /// # Ok::<(), sofi::ParseError>(())
    /// ```
    #[must_use]
    pub fn package(&self, integrity: &Integrity) -> PackageDir {
        PackageDir(self.npm().join(integrity.cache_path()))
    }

    /// The directory the packages are in.
    pub(crate) fn npm(&self) -> PathBuf {
        self.root.join("npm")
    }
}

/// The root of the user's cache with the environment given as a function.
#[cfg(feature = "packages")]
fn user_root(mut var: impl FnMut(&'static str) -> Option<PathBuf>) -> Option<PathBuf> {
    var("XDG_CACHE_HOME")
        .map(|dir| dir.join("sofi"))
        .or_else(|| var("HOME").map(|home| home.join(".cache").join("sofi")))
        .or_else(|| var("LOCALAPPDATA").map(|dir| dir.join("sofi")))
}

/// Points to one package's digest directory in a [`Cache`].
///
/// # Examples
///
/// ```
/// # use sofi::Integrity;
/// # let sri: Integrity = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?;
/// let lit = sofi::Cache::new("/nowhere").package(&sri);
/// assert!(!lit.exists());
/// # Ok::<(), sofi::ParseError>(())
/// ```
#[cfg(feature = "packages")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDir(PathBuf);

#[cfg(feature = "packages")]
impl PackageDir {
    /// Returns the filesystem path of this cached package directory.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi::Integrity;
    /// # let sri: Integrity = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?;
    /// let lit = sofi::Cache::new("/c").package(&sri);
    /// assert!(lit.path().starts_with("/c/npm/sha512"));
    /// # Ok::<(), sofi::ParseError>(())
    /// ```
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Reports whether real algorithm/digest directories and a regular `package.json` exist.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi::Integrity;
    /// # let sri: Integrity = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?;
    /// assert!(!sofi::Cache::new("/nowhere").package(&sri).exists());
    /// # Ok::<(), sofi::ParseError>(())
    /// ```
    #[must_use]
    pub fn exists(&self) -> bool {
        self.check(&FileSystemOs).is_ok()
    }

    // Preserve NotFound for Cargo watches, but never watch through a link.
    fn check(&self, fs: &impl FileSystem) -> io::Result<()> {
        Self::check_at(fs, self.path())
    }

    fn check_at(fs: &impl FileSystem, dir: &Path) -> io::Result<()> {
        let parent = dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
        Self::require_dir(fs, parent)?;
        Self::require_dir(fs, dir)?;
        let manifest = fs.symlink_metadata(&dir.join("package.json"))?;
        (!manifest.is_symlink() && manifest.is_file())
            .then_some(())
            .ok_or_else(Self::invalid_manifest)
    }

    fn invalid_manifest() -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, "package must contain a regular package.json")
    }

    fn require_dir(fs: &impl FileSystem, path: &Path) -> io::Result<()> {
        let metadata = fs.symlink_metadata(path)?;
        (!metadata.is_symlink() && metadata.is_dir())
            .then_some(())
            .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "unsafe cache entry"))
    }

    /// Stages files produced by `unpack` in a temporary sibling and atomically renames into place.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidData`] if `unpack` omits a regular `package.json`,
    /// or propagates unpacking and filesystem errors unless another process published first.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi::Integrity;
    /// # let tmp = tempfile::tempdir()?;
    /// # let sri: Integrity = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse()?;
    /// let tiny = sofi::Cache::new(tmp.path()).package(&sri);
    /// tiny.store(|dir| std::fs::write(dir.join("package.json"), b"{}"))?;
    /// assert!(tiny.exists());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn store(&self, unpack: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        // Another run may have placed it first.
        self.place(unpack).or_else(|error| self.exists().then_some(()).ok_or(error))
    }

    fn place(&self, unpack: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        let parent = self.path().parent().ok_or(io::ErrorKind::InvalidInput)?;
        crate::files::bounded::create_dir_all(parent)?;
        Self::require_dir(&FileSystemOs, parent)?;
        let staging = crate::files::bounded::staging_dir(parent)?;
        unpack(staging.path())?;
        match Self::check_at(&FileSystemOs, staging.path()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(Self::invalid_manifest()),
            result => result,
        }?;
        crate::files::bounded::rename(staging.path(), self.path())?;
        drop(staging.keep());
        Ok(())
    }
}

/// The `[pins]` of a config file alone: the rest of the file is the command
/// line's business.
#[cfg(feature = "packages")]
#[derive(serde::Deserialize)]
struct PinsOnly {
    #[serde(default)]
    pins: Pins,
}

/// The bytes of the file `path`; none when there is no such file.
#[cfg(feature = "packages")]
fn bytes_of(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match crate::files::bounded::read_text_bytes(path) {
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::Read { path: path.to_path_buf(), source }),
        Ok(bytes) => Ok(Some(bytes)),
    }
}

#[cfg(feature = "packages")]
fn config_text<'a>(path: &Path, bytes: &'a [u8]) -> Result<&'a str, Error> {
    // The config check defers decoding but reports the same cause as fs::read_to_string.
    std::str::from_utf8(bytes).map_err(|_| Error::Read {
        path: path.to_path_buf(),
        source: io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8"),
    })
}

/// The `[pins]` of the config in `dir`, with the path read: the
/// `[package.metadata.sofi]` table of its `Cargo.toml`, else its `sofi.toml`;
/// none when there is neither, as cargo reads a Cargo.lock that may not exist.
///
/// # Errors
///
/// A file cannot be read, or is not TOML with valid pins, or the config is
/// in both.
#[cfg(feature = "packages")]
pub(crate) fn sofi_toml_pins(dir: &Path) -> Result<Option<(PathBuf, Pins)>, Error> {
    let (sofi_toml, cargo_toml) = (dir.join("sofi.toml"), dir.join("Cargo.toml"));
    let pins_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Pins { path, source: Box::new(source) }
    };
    let cargo_bytes = bytes_of(&cargo_toml)?;
    let cargo = cargo_bytes
        .as_deref()
        .map(|bytes| {
            toml_edit::de::Deserializer::parse(config_text(&cargo_toml, bytes)?)
                .map_err(pins_error(&cargo_toml))
        })
        .transpose()?;
    let Some(standalone) = bytes_of(&sofi_toml)? else {
        let config = cargo
            .map(CargoToml::<PinsOnly>::deserialize)
            .transpose()
            .map_err(pins_error(&cargo_toml))?
            .and_then(CargoToml::into_table);
        return Ok(config.map(|PinsOnly { pins }| (cargo_toml, pins)));
    };
    if let Some(cargo) = cargo
        && CargoToml::<IgnoredAny>::deserialize(cargo)
            .map_err(pins_error(&cargo_toml))?
            .into_table()
            .is_some()
    {
        return Err(Error::BothConfigs { sofi_toml, cargo_toml });
    }
    let text = config_text(&sofi_toml, &standalone)?;
    let PinsOnly { pins } = toml_edit::de::from_str(text).map_err(pins_error(&sofi_toml))?;
    Ok(Some((sofi_toml, pins)))
}

#[cfg(test)]
#[cfg(feature = "packages")]
mod tests {
    use std::{
        io,
        path::{Path, PathBuf},
    };

    use rstest::{fixture, rstest};
    use sofi_test_common::fixture;
    use sofi_types::{codegen::Error, integrity::Integrity, package_name::PackageName};
    use tempfile::TempDir;

    use crate::{
        packages::{Cache, PackageDir, sofi_toml_pins, user_root},
        test_support::integrity,
    };

    const BAD_LIT_TOML: &[u8] = b"[dependencies]\n\"@acme/ui\" = \"^1\"\n[pins]\nlit = { version = \"3.3.1\", integrity = \"not an integrity\" }\n";

    #[fixture]
    fn tiny_cache() -> (TempDir, PackageDir) {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = Cache::new(tmp.path()).package(&integrity(b"tiny"));
        (tmp, pkg)
    }

    /// The cache root when the environment holds `vars`.
    fn root(vars: &[(&str, &str)]) -> Option<PathBuf> {
        let var = |name: &str| vars.iter().find(|v| v.0 == name).map(|v| PathBuf::from(v.1));
        user_root(var)
    }

    #[rstest]
    #[case::xdg(&[("XDG_CACHE_HOME", "/x"), ("HOME", "/h"), ("LOCALAPPDATA", "/l")], Some("/x/sofi"))]
    #[case::home(&[("HOME", "/h"), ("LOCALAPPDATA", "/l")], Some("/h/.cache/sofi"))]
    #[case::local_app_data(&[("LOCALAPPDATA", "/l")], Some("/l/sofi"))]
    #[case::none(&[], None)]
    fn the_cache_root_follows_xdg_then_home_then_local_app_data(
        #[case] vars: &[(&str, &str)],
        #[case] expected: Option<&str>,
    ) {
        assert_eq!(root(vars), expected.map(PathBuf::from));
    }

    #[test]
    fn the_pins_come_from_the_cargo_toml_metadata_unless_a_sofi_toml_is_there_too() {
        let tmp = tempfile::tempdir().unwrap();
        let table = "[package.metadata.sofi.pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        fixture::write(tmp.path().join("Cargo.toml"), table).unwrap();
        let read = sofi_toml_pins(tmp.path()).unwrap();
        assert_eq!(
            read.map(|(path, pins)| (path, pins.iter().count())),
            Some((tmp.path().join("Cargo.toml"), 1))
        );

        fixture::write(tmp.path().join("sofi.toml"), "").unwrap();
        assert!(matches!(sofi_toml_pins(tmp.path()), Err(Error::BothConfigs { .. })));
    }

    #[test]
    fn sofi_toml_pins_returns_none_for_empty_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(sofi_toml_pins(tmp.path()).unwrap().is_none());
    }

    #[rstest]
    #[case::bad_sofi_toml(&[("sofi.toml", BAD_LIT_TOML)], "cannot read the pins of {dir}/sofi.toml")]
    #[case::invalid_standalone_utf8(&[("sofi.toml", &b"\xff"[..])], "cannot read {dir}/sofi.toml")]
    #[case::cargo_syntax_before_standalone(
        &[("sofi.toml", &b"\xff"[..]), ("Cargo.toml", &b"[package"[..])],
        "cannot read the pins of {dir}/Cargo.toml"
    )]
    #[case::invalid_cargo_pins(
        &[("Cargo.toml", &b"[package.metadata.sofi]\npins = 42\n"[..])],
        "cannot read the pins of {dir}/Cargo.toml"
    )]
    #[case::conflicting_with_invalid_pins(
        &[("sofi.toml", &b"\xff"[..]), ("Cargo.toml", &b"[package.metadata.sofi]\npins = 42\n"[..])],
        "the config is in both {dir}/sofi.toml and {dir}/Cargo.toml"
    )]
    fn sofi_toml_pins_handles_precedence_and_errors(
        #[case] files: &[(&str, &[u8])],
        #[case] expected_err: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let (): () = files
            .iter()
            .map(|&(name, bytes)| fixture::write(tmp.path().join(name), bytes).unwrap())
            .collect();
        let err = sofi_toml_pins(tmp.path()).unwrap_err().to_string();
        assert_eq!(err, expected_err.replace("{dir}", &tmp.path().display().to_string()));
    }

    #[rstest]
    #[case::standalone("sofi.toml")]
    #[case::cargo_metadata("Cargo.toml")]
    fn invalid_config_encoding_preserves_the_file_read_error(#[case] file: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(file);
        let bytes = b"pins = \xff";
        fixture::write(&path, bytes).unwrap();
        let expected = io::read_to_string(bytes.as_slice()).unwrap_err();

        let error = sofi_toml_pins(tmp.path()).unwrap_err();
        let source =
            std::error::Error::source(&error).unwrap().downcast_ref::<io::Error>().unwrap();
        assert_eq!(
            (error.to_string(), source.kind(), source.to_string()),
            (format!("cannot read {}", path.display()), expected.kind(), expected.to_string())
        );
    }

    fn writes_then_fails(dir: &Path) -> io::Result<()> {
        fixture::write(dir.join("package.json"), "{}")?;
        Err(io::ErrorKind::Other.into())
    }

    fn write_with_manifest(dir: &Path, manifest: fn(&Path) -> io::Result<()>) -> io::Result<()> {
        fixture::write(dir.join("index.js"), "{}")?;
        manifest(&dir.join("package.json"))
    }

    #[rstest]
    fn cache_links_require_a_regular_manifest(tiny_cache: (TempDir, PackageDir)) {
        let (tmp, package) = tiny_cache;
        fixture::create_dir(package.path()).unwrap();
        assert!(!package.exists());
        fixture::create_dir(package.path().join("package.json")).unwrap();
        assert!(!package.exists());
        drop(tmp);
    }

    #[cfg(unix)]
    #[test]
    fn cache_links_cannot_redirect_a_fresh_download() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let package = cache.package(&integrity(b"tiny"));
        let outside = tempfile::tempdir().unwrap();
        fixture::create_dir(cache.npm()).unwrap();
        fixture::symlink(outside.path(), package.path().parent().unwrap()).unwrap();
        assert_eq!(
            package.store(|dir| fixture::write(dir.join("package.json"), "{}")).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        assert_eq!(fixture::entries(outside.path()).unwrap().len(), 0);
    }

    #[rstest]
    #[case::missing(|_: &Path| Ok(()))]
    #[case::directory(|path: &Path| fixture::create_dir(path))]
    #[cfg(unix)]
    #[case::symlink(|path: &Path| fixture::symlink("index.js", path))]
    fn invalid_manifest_leaves_the_cache_clean_for_retry(
        tiny_cache: (TempDir, PackageDir),
        #[case] manifest: fn(&Path) -> io::Result<()>,
    ) {
        let (tmp, tiny) = tiny_cache;
        let failed = tiny.store(|dir| write_with_manifest(dir, manifest));
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!fixture::exists(tiny.path()).unwrap());
        assert_eq!(fixture::entries(tiny.path().parent().unwrap()).unwrap().len(), 0);

        tiny.store(|dir| fixture::write(dir.join("package.json"), "{}")).unwrap();
        assert!(tiny.exists());
        drop(tmp);
    }

    #[rstest]
    fn invalid_staging_does_not_displace_a_concurrent_store(tiny_cache: (TempDir, PackageDir)) {
        let (tmp, tiny) = tiny_cache;
        tiny.store(|_| tiny.store(|dir| fixture::write(dir.join("package.json"), "{}"))).unwrap();
        assert_eq!(fixture::read_text(tiny.path().join("package.json")).unwrap(), "{}");
        assert_eq!(fixture::entries(tiny.path().parent().unwrap()).unwrap().len(), 1);
        drop(tmp);
    }

    #[rstest]
    fn a_failed_store_leaves_no_package_and_no_staging(tiny_cache: (TempDir, PackageDir)) {
        let (tmp, tiny) = tiny_cache;
        let failed = tiny.store(writes_then_fails);
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::Other);
        assert!(!fixture::exists(tiny.path()).unwrap());
        let beside = tiny.path().parent().unwrap();
        assert_eq!(fixture::entries(beside).unwrap().len(), 0);
        drop(tmp);
    }

    fn write_both(outer: &Path, second: &PackageDir) -> io::Result<()> {
        fixture::write(outer.join("package.json"), "first")?;
        second.store(|dir| fixture::write(dir.join("package.json"), "second"))
    }

    #[test]
    fn overlapping_stores_publish_their_own_files() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let first = cache.package(&integrity(b"first"));
        let second = cache.package(&integrity(b"second"));
        first.store(|dir| write_both(dir, &second)).unwrap();
        assert_eq!(fixture::read_text(first.path().join("package.json")).unwrap(), "first");
        assert_eq!(fixture::read_text(second.path().join("package.json")).unwrap(), "second");
    }

    #[rstest]
    fn a_package_placed_by_another_run_is_kept(tiny_cache: (TempDir, PackageDir)) {
        let (tmp, tiny) = tiny_cache;
        tiny.store(|dir| fixture::write(dir.join("package.json"), "{}")).unwrap();
        tiny.store(|dir| fixture::write(dir.join("package.json"), "{ }")).unwrap();
        assert_eq!(fixture::read_text(tiny.path().join("package.json")).unwrap(), "{}");
        drop(tmp);
    }

    #[test]
    fn a_package_lives_at_the_algorithm_and_hex_of_its_digest() {
        let cache = Cache::new("/c");
        let sri = "sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>().unwrap();
        assert_eq!(
            cache.package(&sri).0,
            Path::new(
                "/c/npm/sha512/01020300000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"
            )
        );
    }

    #[test]
    fn the_pins_are_the_pins_table_of_sofi_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let real = integrity(b"lit 3.3.1");
        let toml = format!(
            "[dependencies]\n\"@acme/ui\" = \"^1\"\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{real}\" }}\n"
        );
        fixture::write(tmp.path().join("sofi.toml"), toml).unwrap();
        let (path, pins) = sofi_toml_pins(tmp.path()).unwrap().unwrap();
        assert_eq!(path, tmp.path().join("sofi.toml"));
        let lit = "lit".parse::<PackageName>().unwrap();
        let pin = pins.get(&lit).unwrap();
        assert_eq!(pin.version.to_string(), "3.3.1");
        assert_eq!(pin.integrity, real);
    }
}
