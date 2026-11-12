//! `sofi fetch`: the packages of `[pins]`, or those a library's
//! package-lock.json names for a manifest given as a flag, into the cache that
//! `sofi gen` reads types from. The only command that uses the network.

use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use nodejs_semver::Version;
use sha2::{Digest as _, Sha512};

use crate::{
    config::{self, Pin},
    npmrc::{self, Npmrc, token_key},
    registry,
};

/// The largest tarball taken from the registry.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

#[derive(Debug, clap::Args)]
pub(crate) struct Fetch {
    /// The library's custom-elements.json; its package-lock.json is the
    /// nearest one above it. Default: the `[pins]` of the config file.
    #[arg(long)]
    manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("the library at {} has no package-lock.json; run npm install there once", dir.display())]
    NoLock { dir: PathBuf },
    #[error("{path}: {message}")]
    Unreadable { path: String, message: String },
    #[error("{0}")]
    Config(String),
    #[error(transparent)]
    Npmrc(#[from] npmrc::Error),
    #[error("no cache directory: set XDG_CACHE_HOME or HOME")]
    NoCache,
    #[error("{name}@{version}: {message}")]
    Package {
        name: String,
        version: String,
        message: String,
    },
}

/// One package of a lock file that goes into the cache.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Locked {
    pub(crate) name: String,
    pub(crate) version: String,
    /// The tarball's URL.
    resolved: String,
    /// The `sha512-<base64>` of the tarball.
    integrity: String,
}

impl Locked {
    /// Where the cache under `root` keeps this package; none when its name or
    /// version would leave the cache.
    pub(crate) fn dir(&self, root: &Path) -> Option<PathBuf> {
        sofi_core::package_dir(root, &self.name, &self.version)
    }

    fn failed(&self, message: impl Into<String>) -> Error {
        Error::Package {
            name: self.name.clone(),
            version: self.version.clone(),
            message: message.into(),
        }
    }
}

/// The cache `explicit` names, else the default root the library reads.
pub(crate) fn cache_dir(explicit: Option<&PathBuf>) -> Result<PathBuf, Error> {
    explicit
        .cloned()
        .or_else(sofi_core::cache_root)
        .ok_or(Error::NoCache)
}

/// The packages of a lockfileVersion 2 or 3 lock to install: every entry of
/// `packages` but the root and the dev-only ones.
// shortcut: an entry without `version`, `resolved` or `integrity` (a link, a
// git dependency) is skipped; upgrade when a library depends on one.
pub(crate) fn locked(lock: &serde_json::Value) -> Vec<Locked> {
    lock.get("packages")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, entry)| entry.get("dev") != Some(&serde_json::Value::Bool(true)))
        .filter_map(|(key, entry)| {
            let text = |field: &str| entry.get(field)?.as_str().map(str::to_owned);
            Some(Locked {
                name: key.rsplit_once("node_modules/")?.1.to_owned(),
                version: text("version")?,
                resolved: text("resolved")?,
                integrity: text("integrity")?,
            })
        })
        .collect()
}

/// Whether `bytes` hash to one of the `sha512-<base64>` digests in `integrity`.
fn verifies(bytes: &[u8], integrity: &str) -> bool {
    let digest = STANDARD.encode(Sha512::digest(bytes));
    integrity
        .split_whitespace()
        .filter_map(|hash| hash.strip_prefix("sha512-"))
        .any(|hash| hash == digest)
}

/// Writes the files of the `.tgz` `bytes` into `into`, without their leading
/// `package/`. Only regular files are written: no link can point out of `into`.
fn unpack(bytes: &[u8], into: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(into).and_then(|()| {
        tar::Archive::new(flate2::read::GzDecoder::new(bytes))
            .entries()?
            .try_for_each(|entry| extract(entry?, into))
    })
}

/// Writes `entry` under `into` when it is a regular file with a safe path.
// `mut` because tar's `unpack` takes `&mut self`.
fn extract(mut entry: tar::Entry<'_, impl Read>, into: &Path) -> std::io::Result<()> {
    let path: PathBuf = entry.path()?.components().skip(1).collect();
    let safe = !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    let target = into.join(&path);
    if safe && entry.header().entry_type().is_file() {
        target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| entry.unpack(&target).map(drop))
    } else {
        Ok(())
    }
}

/// Unpacks `bytes` into a sibling of `dir`, then renames it to `dir`: a
/// package is there whole or not at all.
fn install(bytes: &[u8], dir: &Path) -> std::io::Result<()> {
    let staging = dir.with_file_name(format!(".partial-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&staging));
    unpack(bytes, &staging)
        .and_then(|()| std::fs::rename(&staging, dir))
        .or_else(|error| {
            drop(std::fs::remove_dir_all(&staging));
            // Another `sofi fetch` may have installed it first.
            if dir.is_dir() { Ok(()) } else { Err(error) }
        })
}

/// A GET of the tarball at `url`, with the `.npmrc` token of its host.
fn request(
    npmrc: &Npmrc,
    url: &str,
) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    npmrc
        .token_for(url)
        .iter()
        .fold(ureq::get(url), |request, token| {
            request.header("Authorization", format!("Bearer {token}"))
        })
}

/// What a refused (401 or 403) tarball says, with the `.npmrc` line to add.
fn refusal(package: &Locked) -> String {
    let host = registry::host(&package.resolved);
    let refused = registry::Error::Refused {
        host: host.to_owned(),
        name: package.name.clone(),
        key: token_key(host),
    };
    format!("{refused}; {}", refused.help().unwrap_or_default())
}

/// Whether `url` is plain http to this machine, which a test registry uses.
fn is_loopback(url: &str) -> bool {
    let host = registry::host(url);
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    url.starts_with("http://")
        && matches!(name, "127.0.0.1" | "localhost")
        && port.bytes().all(|byte| byte.is_ascii_digit())
}

/// The tarball of `package`.
fn download(package: &Locked, npmrc: &Npmrc) -> Result<Vec<u8>, String> {
    let url = &package.resolved;
    if !(url.starts_with("https://") || is_loopback(url)) {
        return Err(format!("{url} is not an https URL"));
    }
    request(npmrc, url)
        .config()
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .call()
        .map_err(|error| {
            if matches!(error, ureq::Error::StatusCode(401 | 403)) {
                refusal(package)
            } else {
                error.to_string()
            }
        })?
        .into_body()
        .with_config()
        .limit(MAX_TARBALL)
        .read_to_vec()
        .map_err(|error| error.to_string())
}

/// Puts `package` into the cache under `root` unless it is there; whether it
/// was fetched.
fn ensure(package: &Locked, root: &Path, npmrc: &Npmrc) -> Result<bool, Error> {
    let dir = package
        .dir(root)
        .ok_or_else(|| package.failed("the name or version is not a plain path"))?;
    if dir.is_dir() {
        return Ok(false);
    }
    let bytes = download(package, npmrc).map_err(|message| package.failed(message))?;
    if !verifies(&bytes, &package.integrity) {
        return Err(package.failed("the tarball does not match its integrity hash"));
    }
    install(&bytes, &dir).map_err(|error| package.failed(error.to_string()))?;
    Ok(true)
}

/// Puts the package `name` at the version of `pin` into the cache under
/// `root` unless it is there, asking the registry `npmrc` routes `name` to for
/// the tarball's URL; whether it was fetched. The tarball must match the pin's
/// integrity, whatever the registry says.
fn ensure_pinned(
    name: &str,
    pin: &Pin,
    root: &Path,
    npmrc: &Npmrc,
) -> Result<bool, Error> {
    let pending = Locked {
        name: name.to_owned(),
        version: pin.version.clone(),
        resolved: String::new(),
        integrity: pin.integrity.clone(),
    };
    let dir = pending
        .dir(root)
        .ok_or_else(|| pending.failed("the name or version is not a plain path"))?;
    if dir.is_dir() {
        return Ok(false);
    }
    let resolved = npmrc
        .packument(name)
        .map_err(|error| {
            pending.failed(format!("{error}; {}", error.help().unwrap_or_default()))
        })
        .and_then(|packument| {
            Version::parse(&pin.version)
                .ok()
                .and_then(|version| packument.releases.get(&version).cloned())
                .map(|release| release.tarball)
                .ok_or_else(|| pending.failed("the registry has no such version"))
        })?;
    ensure(
        &Locked {
            resolved,
            ..pending
        },
        root,
        npmrc,
    )
}

/// The nearest package-lock.json above (or in) the directory of `manifest`.
pub(crate) fn lock_of(manifest: &Path) -> Result<PathBuf, Error> {
    let dir = manifest.parent().unwrap_or_else(|| Path::new(""));
    let absolute = std::path::absolute(if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    })
    .map_err(|error| Error::Unreadable {
        path: dir.display().to_string(),
        message: error.to_string(),
    })?;
    absolute
        .ancestors()
        .map(|ancestor| ancestor.join("package-lock.json"))
        .find(|lock| lock.is_file())
        .ok_or_else(|| Error::NoLock {
            dir: dir.to_path_buf(),
        })
}

/// The library directories of the path dependencies and the pins of the
/// config file.
pub(crate) fn inputs(config_path: &Path) -> Result<config::FetchInputs, Error> {
    let text =
        std::fs::read_to_string(config_path).map_err(|error| Error::Unreadable {
            path: config_path.display().to_string(),
            message: error.to_string(),
        })?;
    config::fetch_inputs(config_path, &text).map_err(|problems| {
        Error::Config(
            problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    })
}

/// Installs what `lock` names into the cache under `root`, one line per
/// package fetched and a summary; for a manifest given as a flag, which has no
/// `[pins]`.
pub(crate) fn fetch_lock(
    lock: &Path,
    root: &Path,
    npmrc: &Npmrc,
    out: &mut impl Write,
) -> Result<(), Error> {
    let unreadable = |message: String| Error::Unreadable {
        path: lock.display().to_string(),
        message,
    };
    let value = std::fs::read_to_string(lock)
        .map_err(|error| unreadable(error.to_string()))
        .and_then(|text| {
            serde_json::from_str(&text).map_err(|error| unreadable(error.to_string()))
        })?;
    let packages = locked(&value);
    let fetched = packages.iter().try_fold(0_usize, |count, package| {
        ensure(package, root, npmrc).map(|new| {
            if new {
                // A closed stream only loses the notes, not the run.
                drop(writeln!(
                    out,
                    "fetched {}@{}",
                    package.name, package.version
                ));
            }
            count + usize::from(new)
        })
    })?;
    drop(writeln!(
        out,
        "{}: {fetched} fetched, {} already cached",
        lock.display(),
        packages.len() - fetched
    ));
    Ok(())
}

/// Runs `sofi fetch`.
pub(crate) fn fetch(args: &Fetch, out: &mut impl Write) -> Result<(), Error> {
    let root = cache_dir(args.cache.as_ref())?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let npmrc = Npmrc::load(Path::new("."), home.as_deref(), &|name| {
        std::env::var(name).ok()
    })?;
    match &args.manifest {
        Some(manifest) => fetch_lock(&lock_of(manifest)?, &root, &npmrc, out),
        None => fetch_pins(&inputs(&args.config)?.1, &root, &npmrc, out),
    }
}

/// Installs the packages of `pins` into the cache under `root`, one line per
/// package fetched and a summary.
pub(crate) fn fetch_pins(
    pins: &BTreeMap<String, Pin>,
    root: &Path,
    npmrc: &Npmrc,
    out: &mut impl Write,
) -> Result<(), Error> {
    let fetched = pins.iter().try_fold(0_usize, |count, (name, pin)| {
        ensure_pinned(name, pin, root, npmrc).map(|new| {
            if new {
                // A closed stream only loses the notes, not the run.
                drop(writeln!(out, "fetched {name}@{}", pin.version));
            }
            count + usize::from(new)
        })
    })?;
    if !pins.is_empty() {
        drop(writeln!(
            out,
            "[pins]: {fetched} fetched, {} already cached",
            pins.len() - fetched
        ));
    }
    Ok(())
}

#[cfg(test)]
#[expect(clippy::panic_in_result_fn, reason = "assertions are how a test fails")]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A package tarball whose `integrity` is the sha512 of its bytes.
    const TINY: &[u8] = include_bytes!("../../../tests/fixtures/tiny-1.0.0.tgz");
    const TINY_INTEGRITY: &str = "sha512-7ThNhg4gUCTAuGM7jg15U0fXNM8vaueI+ubaBtyoPbImJEEXborKjBM0skz1LLPeDia5py+conHqJf0m++lgZQ==";

    fn npmrc_of(text: &str) -> Result<Npmrc, Box<dyn std::error::Error>> {
        let project = tempfile::tempdir()?;
        std::fs::write(project.path().join(".npmrc"), text)?;
        Ok(Npmrc::load(project.path(), None, &|_| None)?)
    }

    /// The `Authorization` header a tarball request at `url` carries.
    fn authorization(npmrc: &Npmrc, url: &str) -> Option<String> {
        request(npmrc, url)
            .headers_ref()
            .and_then(|headers| headers.get("Authorization"))
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    }

    #[test]
    fn a_tarball_on_a_private_registry_is_fetched_with_its_npmrc_token() -> TestResult {
        let npmrc = npmrc_of("//npm.acme.dev/:_authToken=s3cret\n")?;
        assert_eq!(
            authorization(&npmrc, "https://npm.acme.dev/lit/-/lit-3.3.1.tgz"),
            Some("Bearer s3cret".to_owned())
        );
        assert_eq!(
            authorization(&npmrc, "https://registry.npmjs.org/lit/-/lit-3.3.1.tgz"),
            None
        );
        Ok(())
    }

    #[test]
    fn a_refused_tarball_says_which_npmrc_line_is_missing() {
        let lit = Locked {
            resolved: "https://npm.acme.dev/lit/-/lit-3.3.1.tgz".to_owned(),
            ..package("lit", "3.3.1")
        };
        assert_eq!(
            refusal(&lit),
            "npm.acme.dev needs a token for lit; add this line to .npmrc: //npm.acme.dev/:_authToken=${NPM_TOKEN}"
        );
    }

    fn locked_from(text: &str) -> Result<Vec<Locked>, serde_json::Error> {
        Ok(locked(&serde_json::from_str(text)?))
    }

    fn package(name: &str, version: &str) -> Locked {
        Locked {
            name: name.to_owned(),
            version: version.to_owned(),
            resolved: format!("https://registry.npmjs.org/{name}/-/x-{version}.tgz"),
            integrity: "sha512-x".to_owned(),
        }
    }

    #[test]
    fn a_lock_lists_its_runtime_packages_without_the_root_and_dev_only_ones()
    -> TestResult {
        let found = locked_from(
            r#"{"lockfileVersion": 3, "packages": {
              "": {"name": "kit", "version": "0.0.0"},
              "node_modules/lit": {"version": "3.3.1", "resolved": "https://r/lit-3.3.1.tgz", "integrity": "sha512-a"},
              "node_modules/lit/node_modules/@lit/reactive": {"version": "2.0.0", "resolved": "https://r/reactive-2.0.0.tgz", "integrity": "sha512-b"},
              "node_modules/typescript": {"version": "5.9.2", "resolved": "https://r/ts.tgz", "integrity": "sha512-c", "dev": true},
              "node_modules/linked": {"resolved": "../linked", "link": true}
            }}"#,
        )?;
        assert_eq!(
            found,
            [
                Locked {
                    name: "lit".into(),
                    version: "3.3.1".into(),
                    resolved: "https://r/lit-3.3.1.tgz".into(),
                    integrity: "sha512-a".into(),
                },
                Locked {
                    name: "@lit/reactive".into(),
                    version: "2.0.0".into(),
                    resolved: "https://r/reactive-2.0.0.tgz".into(),
                    integrity: "sha512-b".into(),
                },
            ]
        );
        Ok(())
    }

    #[test]
    fn a_package_lives_at_name_at_version_and_cannot_leave_the_cache() {
        let dir = |name, version| package(name, version).dir(Path::new("/c"));
        assert_eq!(dir("lit", "3.3.1"), Some("/c/npm/lit@3.3.1".into()));
        assert_eq!(dir("@a/b", "1.0.0"), Some("/c/npm/@a/b@1.0.0".into()));
        assert_eq!(dir("../x", "1"), None);
        assert_eq!(dir("a", "1/../../x"), None);
    }

    #[test]
    fn only_https_and_local_http_tarballs_are_downloaded() -> TestResult {
        let npmrc = npmrc_of("")?;
        let refused = |url: &str| {
            let package = Locked {
                resolved: url.to_owned(),
                ..package("lit", "3.3.1")
            };
            download(&package, &npmrc).err().unwrap_or_default()
        };
        assert!(
            refused("http://registry.acme.dev/lit.tgz").contains("not an https URL")
        );
        assert!(
            refused("http://127.0.0.1@acme.dev/lit.tgz").contains("not an https URL")
        );
        assert!(
            refused("http://localhost:80@acme.dev/lit.tgz")
                .contains("not an https URL")
        );
        assert!(!refused("http://127.0.0.1:1/lit.tgz").contains("not an https URL"));
        assert!(!refused("http://localhost:1/lit.tgz").contains("not an https URL"));
        Ok(())
    }

    #[test]
    fn a_tarball_matches_only_its_own_digest() {
        assert!(verifies(TINY, TINY_INTEGRITY));
        assert!(verifies(TINY, &format!("sha1-x {TINY_INTEGRITY}")));
        assert!(!verifies(b"tampered", TINY_INTEGRITY));
        assert!(!verifies(TINY, "sha1-x"));
    }

    #[test]
    fn a_tarball_unpacks_without_its_package_directory() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("npm").join("tiny@1.0.0");
        install(TINY, &dir)?;
        assert_eq!(
            std::fs::read_to_string(dir.join("index.d.ts"))?,
            "export type Tiny = \"a\" | \"b\";\n"
        );
        assert!(dir.join("package.json").is_file());
        // Nothing but the package is left in its parent.
        assert_eq!(std::fs::read_dir(tmp.path().join("npm"))?.count(), 1);
        Ok(())
    }
}
