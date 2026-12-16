//! Packages: resolving specifiers through package.json `exports` and the
//! pins of `sofi.toml`, and where sofi's cache keeps each package.

#[cfg(feature = "packages")]
use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(feature = "packages")]
use oxc_resolver::{FileSystem, FileSystemOs};
#[cfg(feature = "packages")]
use serde::{Deserialize, de::IgnoredAny};
#[cfg(all(test, feature = "packages"))]
use sofi_types::package_name::PackageName;
#[cfg(feature = "packages")]
use sofi_types::{cargo_toml::CargoToml, integrity::Integrity, pin::Pins};

#[cfg(feature = "packages")]
use crate::Error;

pub(crate) mod exports;
#[cfg(test)]
mod exports_cases;

/// sofi's package cache: the directory `sofi fetch` fills, a package at
/// `npm/<algorithm>/<hex>/` named by the digest of its tarball, and generation
/// reads dependency types from. A directory that is there was filled from a
/// tarball that matched the digest.
///
/// # Examples
///
/// ```
/// use sofi::Integrity;
///
/// let cache = sofi::Cache::new("/c");
/// let lit = cache.package(&"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?);
/// assert!(lit.path().ends_with("npm/sha512/01020300000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"));
/// # Ok::<(), sofi::ParseError>(())
/// ```
#[cfg(feature = "packages")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    root: PathBuf,
}

#[cfg(feature = "packages")]
impl Cache {
    /// The cache in the directory `root`.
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

    /// The cache of the user running sofi: `$XDG_CACHE_HOME/sofi`, else
    /// `~/.cache/sofi`, else `%LOCALAPPDATA%\sofi`; none without any of them.
    /// Both the library and the `sofi` binary use it unless told another.
    ///
    /// # Examples
    ///
    /// ```
    /// let cache = sofi::Cache::user();
    /// # let _ = cache;
    /// ```
    #[must_use]
    pub fn user() -> Option<Self> {
        Self::from_env(env_path)
    }

    pub(crate) fn from_env(var: impl FnMut(&'static str) -> Option<PathBuf>) -> Option<Self> {
        user_root(var).map(Self::new)
    }

    /// Where the cache keeps the package whose tarball has the digest
    /// `integrity`.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::Integrity;
    ///
    /// let cache = sofi::Cache::new("/c");
    /// let dir = cache.package(&"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?);
    /// assert_eq!(dir.path(), std::path::Path::new("/c/npm/sha512/01020300000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"));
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

/// The non-empty environment variable `name`, as a path.
#[cfg(feature = "packages")]
pub(crate) fn env_path(name: &str) -> Option<PathBuf> {
    sofi_io::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// The root of the user's cache with the environment given as a function.
#[cfg(feature = "packages")]
fn user_root(mut var: impl FnMut(&'static str) -> Option<PathBuf>) -> Option<PathBuf> {
    var("XDG_CACHE_HOME")
        .map(|dir| dir.join("sofi"))
        .or_else(|| var("HOME").map(|home| home.join(".cache").join("sofi")))
        .or_else(|| var("LOCALAPPDATA").map(|dir| dir.join("sofi")))
}

/// The directory of one package in the [`Cache`], which may not be there.
///
/// # Examples
///
/// ```
/// use sofi::Integrity;
///
/// let lit = sofi::Cache::new("/nowhere").package(&"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?);
/// assert!(!lit.exists());
/// # Ok::<(), sofi::ParseError>(())
/// ```
#[cfg(feature = "packages")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDir(PathBuf);

#[cfg(feature = "packages")]
impl PackageDir {
    /// The directory.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::Integrity;
    ///
    /// let lit = sofi::Cache::new("/c").package(&"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?);
    /// assert_eq!(lit.path(), std::path::Path::new("/c/npm/sha512/01020300000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"));
    /// # Ok::<(), sofi::ParseError>(())
    /// ```
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Whether the algorithm and digest are real directories and `package.json`
    /// is a regular file. A symlink at any of these levels is a cache miss.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::Integrity;
    ///
    /// let lit = sofi::Cache::new("/nowhere").package(&"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?);
    /// assert!(!lit.exists());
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

    /// Puts the files `unpack` writes into the directory it is given in place of
    /// `self`. The files go into a sibling first and are renamed into place, so
    /// the package is there whole or not at all: the caller has matched the
    /// tarball against the digest that names the directory, and a directory that
    /// exists is such a package.
    ///
    /// # Errors
    ///
    /// Returns [`io::ErrorKind::InvalidData`] if `unpack` succeeds without a regular
    /// `package.json`, or propagates errors from unpacking and publishing. If another
    /// run placed the package meanwhile, the existing package wins instead.
    ///
    /// # Examples
    ///
    /// ```
    /// use sofi::Integrity;
    ///
    /// let tmp = tempfile::tempdir()?;
    /// let tiny = sofi::Cache::new(tmp.path()).package(&"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==".parse::<Integrity>()?);
    /// # fn unpack(dir:&std::path::Path) -> std::io::Result<()> {
    /// #     sofi_io::replace(&dir.join("package.json"), b"{}")
    /// # }
    /// tiny.store(unpack)?;
    /// assert!(tiny.exists());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn store(&self, unpack: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        // Another run may have placed it first.
        self.place(unpack).or_else(|error| self.exists().then_some(()).ok_or(error))
    }

    fn place(&self, unpack: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        let parent = self.path().parent().ok_or(io::ErrorKind::InvalidInput)?;
        sofi_io::create_dir_all(parent)?;
        Self::require_dir(&FileSystemOs, parent)?;
        let staging = sofi_io::staging_dir(parent)?;
        unpack(staging.path())?;
        match Self::check_at(&FileSystemOs, staging.path()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(Self::invalid_manifest()),
            result => result,
        }?;
        sofi_io::rename(staging.path(), self.path())?;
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
    match crate::files::read::text_bytes(path) {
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
    use super::*;
    use crate::test_support::integrity;

    /// The cache root when the environment holds `vars`.
    fn root(vars: &[(&str, &str)]) -> Option<PathBuf> {
        let var = |name: &str| vars.iter().find(|v| v.0 == name).map(|v| PathBuf::from(v.1));
        user_root(var)
    }

    #[test]
    fn the_cache_root_follows_xdg_then_home_then_local_app_data() {
        let all = &[("XDG_CACHE_HOME", "/x"), ("HOME", "/h"), ("LOCALAPPDATA", "/l")];
        assert_eq!(root(all), Some("/x/sofi".into()));
        assert_eq!(root(&all[1..]), Some("/h/.cache/sofi".into()));
        assert_eq!(root(&all[2..]), Some("/l/sofi".into()));
        assert_eq!(root(&[]), None);
    }

    #[test]
    fn the_pins_come_from_the_cargo_toml_metadata_unless_a_sofi_toml_is_there_too() {
        let tmp = tempfile::tempdir().unwrap();
        let table = "[package.metadata.sofi.pins]\nlit = { version = \"3.3.1\", integrity = \"sha512-AQIDAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        sofi_io::fixtures::write(tmp.path().join("Cargo.toml"), table).unwrap();
        let read = sofi_toml_pins(tmp.path()).unwrap();
        assert_eq!(
            read.map(|(path, pins)| (path, pins.iter().count())),
            Some((tmp.path().join("Cargo.toml"), 1))
        );

        sofi_io::fixtures::write(tmp.path().join("sofi.toml"), "").unwrap();
        assert!(matches!(sofi_toml_pins(tmp.path()), Err(Error::BothConfigs { .. })));
    }

    #[rstest::rstest]
    #[case::empty_dir(None, None, None)]
    #[case::bad_sofi_toml(
        Some(lit_toml("not an integrity")),
        None,
        Some("cannot read the pins of {dir}/sofi.toml")
    )]
    #[case::invalid_standalone_utf8(Some("\u{fffd}".to_owned()), None, Some("cannot read {dir}/sofi.toml"))]
    #[case::cargo_syntax_before_standalone(Some("\u{fffd}".to_owned()), Some("[package"), Some("cannot read the pins of {dir}/Cargo.toml"))]
    #[case::invalid_cargo_pins(
        None,
        Some("[package.metadata.sofi]\npins = 42\n"),
        Some("cannot read the pins of {dir}/Cargo.toml")
    )]
    #[case::conflicting_with_invalid_pins(Some("\u{fffd}".to_owned()), Some("[package.metadata.sofi]\npins = 42\n"), Some("the config is in both {dir}/sofi.toml and {dir}/Cargo.toml"))]
    fn sofi_toml_pins_handles_precedence_and_errors(
        #[case] sofi_toml: Option<String>,
        #[case] cargo_toml: Option<&str>,
        #[case] expected_err: Option<&str>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        if let Some(text) = cargo_toml {
            sofi_io::fixtures::write(tmp.path().join("Cargo.toml"), text).unwrap();
        }
        if let Some(text) = sofi_toml {
            let bytes = if text == "\u{fffd}" { b"\xff".as_slice() } else { text.as_bytes() };
            sofi_io::fixtures::write(tmp.path().join("sofi.toml"), bytes).unwrap();
        }
        let result = sofi_toml_pins(tmp.path());
        match expected_err {
            None => assert!(result.unwrap().is_none()),
            Some(msg) => assert_eq!(
                result.unwrap_err().to_string(),
                msg.replace("{dir}", &tmp.path().display().to_string())
            ),
        }
    }

    #[rstest::rstest]
    #[case::standalone("sofi.toml")]
    #[case::cargo_metadata("Cargo.toml")]
    fn invalid_config_encoding_preserves_the_file_read_error(#[case] file: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(file);
        sofi_io::fixtures::write(&path, b"pins = \xff").unwrap();
        let expected = sofi_io::fixtures::read_to_string(&path).unwrap_err();

        let error = sofi_toml_pins(tmp.path()).unwrap_err();
        let source =
            std::error::Error::source(&error).unwrap().downcast_ref::<io::Error>().unwrap();
        assert_eq!(
            (error.to_string(), source.kind(), source.to_string()),
            (format!("cannot read {}", path.display()), expected.kind(), expected.to_string())
        );
    }

    fn writes_then_fails(dir: &Path) -> io::Result<()> {
        sofi_io::fixtures::write(dir.join("package.json"), "{}")?;
        Err(io::ErrorKind::Other.into())
    }

    #[test]
    fn cache_links_require_a_regular_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let package = Cache::new(tmp.path()).package(&integrity(b"tiny"));
        sofi_io::create_dir_all(package.path()).unwrap();
        assert!(!package.exists());
        sofi_io::fixtures::create_dir(package.path().join("package.json")).unwrap();
        assert!(!package.exists());
    }

    #[cfg(unix)]
    #[test]
    fn cache_links_cannot_redirect_a_fresh_download() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let package = cache.package(&integrity(b"tiny"));
        let outside = tempfile::tempdir().unwrap();
        sofi_io::fixtures::create_dir(cache.npm()).unwrap();
        sofi_io::fixtures::symlink(outside.path(), package.path().parent().unwrap()).unwrap();
        assert!(
            package.store(|dir| sofi_io::fixtures::write(dir.join("package.json"), "{}")).is_err()
        );
        assert_eq!(sofi_io::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[rstest::rstest]
    #[case::missing(|_: &Path| Ok(()))]
    #[case::directory(|path: &Path| sofi_io::fixtures::create_dir(path))]
    #[cfg(unix)]
    #[case::symlink(|path: &Path| sofi_io::fixtures::symlink("index.js", path))]
    fn invalid_manifest_leaves_the_cache_clean_for_retry(
        #[case] manifest: fn(&Path) -> io::Result<()>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let tiny = Cache::new(tmp.path()).package(&integrity(b"tiny"));
        let failed = tiny.store(|dir| {
            sofi_io::fixtures::write(dir.join("index.js"), "{}")?;
            manifest(&dir.join("package.json"))
        });
        assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert!(!sofi_io::exists(tiny.path()));
        assert_eq!(sofi_io::read_dir(tiny.path().parent().unwrap()).unwrap().count(), 0);

        tiny.store(|dir| sofi_io::fixtures::write(dir.join("package.json"), "{}")).unwrap();
        assert!(tiny.exists());
    }

    #[test]
    fn invalid_staging_does_not_displace_a_concurrent_store() {
        let tmp = tempfile::tempdir().unwrap();
        let tiny = Cache::new(tmp.path()).package(&integrity(b"tiny"));
        tiny.store(|_| tiny.store(|dir| sofi_io::fixtures::write(dir.join("package.json"), "{}")))
            .unwrap();
        assert_eq!(
            sofi_io::fixtures::read_to_string(tiny.path().join("package.json")).unwrap(),
            "{}"
        );
        assert_eq!(sofi_io::read_dir(tiny.path().parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_store_leaves_no_package_and_no_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let tiny = Cache::new(tmp.path()).package(&integrity(b"tiny"));
        let failed = tiny.store(writes_then_fails);
        assert!(failed.is_err());
        assert!(!sofi_io::exists(tiny.path()));
        let beside = tiny.path().parent().unwrap();
        assert_eq!(sofi_io::read_dir(beside).unwrap().count(), 0);
    }

    fn write_both(outer: &Path, second: &PackageDir) -> io::Result<()> {
        sofi_io::fixtures::write(outer.join("package.json"), "first")?;
        second.store(|dir| sofi_io::fixtures::write(dir.join("package.json"), "second"))
    }

    #[test]
    fn overlapping_stores_publish_their_own_files() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let first = cache.package(&integrity(b"first"));
        let second = cache.package(&integrity(b"second"));
        first.store(|dir| write_both(dir, &second)).unwrap();
        assert_eq!(
            sofi_io::fixtures::read_to_string(first.path().join("package.json")).unwrap(),
            "first"
        );
        assert_eq!(
            sofi_io::fixtures::read_to_string(second.path().join("package.json")).unwrap(),
            "second"
        );
    }

    #[test]
    fn a_package_placed_by_another_run_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let tiny = Cache::new(tmp.path()).package(&integrity(b"tiny"));
        tiny.store(|dir| sofi_io::fixtures::write(dir.join("package.json"), "{}")).unwrap();
        tiny.store(|dir| sofi_io::fixtures::write(dir.join("package.json"), "{ }")).unwrap();
        assert_eq!(
            sofi_io::fixtures::read_to_string(tiny.path().join("package.json")).unwrap(),
            "{}"
        );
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

    /// A `sofi.toml` that pins lit at 3.3.1 with `integrity`.
    fn lit_toml(integrity: &str) -> String {
        format!(
            "[dependencies]\n\"@acme/ui\" = \"^1\"\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{integrity}\" }}\n"
        )
    }

    #[test]
    fn the_pins_are_the_pins_table_of_sofi_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let real = integrity(b"lit 3.3.1");
        sofi_io::fixtures::write(tmp.path().join("sofi.toml"), lit_toml(&real.to_string()))
            .unwrap();
        let (path, pins) = sofi_toml_pins(tmp.path()).unwrap().unwrap();
        assert_eq!(path, tmp.path().join("sofi.toml"));
        let lit = "lit".parse::<PackageName>().unwrap();
        let pin = pins.get(&lit).unwrap();
        assert_eq!(pin.version.to_string(), "3.3.1");
        assert_eq!(pin.integrity, real);
    }
}
