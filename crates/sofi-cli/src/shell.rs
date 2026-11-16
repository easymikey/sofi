//! The side of the dependency commands that touches the world: files, the
//! environment, the network and the cache directory. It performs the requests
//! the core's plans make.

use std::{
    ffi::{OsStr, OsString},
    io::{self, ErrorKind, Read, Write as _},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest as _, Sha512};
use sofi::{Cache, PackageDir};
use sofi_core::{
    elements::{
        self, Change, Check, Finding, Impact, Kept, Manifest, Module, Request, Selection, Tag,
    },
    exchange::{Auth, InCache, Release, Route},
    fetch::{self as wanted, RegistryError},
    file::{Cause, Error as FileError, File},
    npmrc::interpolate,
    registry::Packument as Parsed,
    secret::Text,
};

use crate::{dependencies::package_field, error::Error};
use sofi_core::package::{Integrity, PackageName, TarballUrl, Version};

/// The largest tarball taken from the registry, so one response cannot fill memory.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

/// The largest packument taken from a registry, so one response cannot fill memory.
const MAX_PACKUMENT: u64 = 64 * 1024 * 1024;

/// The abbreviated packument is enough, and far smaller; npm asks the same way.
const ACCEPT: &str = "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// What the elements changed from `request.since` to `request.manifest`, as
/// the generated Rust sees it.
pub(crate) fn described(
    cache: Option<&Cache>,
    request: &Request,
) -> Result<Module, elements::Error> {
    let old = generated(cache, &request.since, &request.select)?;
    let new = generated(cache, &request.manifest, &request.select)?;
    let kept = old.as_ref().or(new.as_ref()).map(|_| Kept::Elements).unwrap_or(Kept::Nothing);
    let changes = sofi::diff(old.as_ref(), new.as_ref())
        .into_iter()
        .map(|change| Change {
            impact: match change.impact {
                sofi::Impact::Breaking => Impact::Breaking,
                sofi::Impact::Additive => Impact::Additive,
            },
            tag: Tag(change.tag),
            what: change.what,
        })
        .collect();
    Ok(Module { manifest: request.manifest.clone(), changes, kept })
}

/// The `custom-elements.json` of `manifest`, and the cache the generator
/// needs for it: a file is its own path; a cached manifest is found through
/// the `customElements` of its package.json, in the cache only when it holds
/// the release with the integrity `manifest` names.
fn manifest_path<'c>(
    cache: Option<&'c Cache>,
    manifest: &Manifest,
) -> Result<(PathBuf, Option<&'c Cache>), elements::Error> {
    let unreadable = |source| elements::Error::Unreadable { manifest: manifest.clone(), source };
    let (name, version, integrity) = match manifest {
        Manifest::File(path) => return Ok((path.clone(), None)),
        Manifest::Cached { name, version, integrity } => (name, version, integrity),
    };
    let uncached =
        || unreadable(FileError::Uncached { name: name.clone(), version: version.clone() });
    let cache = cache.ok_or_else(uncached)?;
    let library =
        verified_dir(cache, name.as_str(), version, integrity.as_str()).ok_or_else(uncached)?;
    let package_json = library.path().join("package.json");
    let text = std::fs::read_to_string(&package_json).map_err(|error| {
        unreadable(FileError::Read { path: package_json.clone(), cause: Cause(error.kind()) })
    })?;
    let path = package_field(&text, "customElements")
        .and_then(|field| sofi::package_file(library.path(), &field))
        .ok_or_else(|| elements::Error::NoElements { manifest: manifest.clone() })?;
    Ok((path, Some(cache)))
}

/// The elements of `manifest` that `select` keeps. None when the selection
/// keeps no element.
fn generated(
    cache: Option<&Cache>,
    manifest: &Manifest,
    select: &Selection,
) -> Result<Option<sofi::Generated>, elements::Error> {
    let (path, cache) = manifest_path(cache, manifest)?;
    let elements = sofi::html::Elements::new(&path).only(&select.only).except(&select.except);
    let elements = select.types.iter().fold(elements, sofi::Elements::types);
    let elements =
        cache.into_iter().fold(elements, |elements, cache| elements.cache(cache.clone()));
    let empties = |error: &sofi::Error| {
        matches!(error, sofi::Error::NothingSelected { .. } | sofi::Error::NoElements { .. })
    };
    elements.generate().map(Some).or_else(|errors| {
        let errors: Vec<sofi::Error> = errors.into_iter().collect();
        let reasons = errors.iter().map(chained).collect();
        errors
            .iter()
            .all(empties)
            .then_some(None)
            .ok_or_else(|| elements::Error::Generator { manifest: manifest.clone(), reasons })
    })
}

/// What the generator said of the manifest `manifest`: no element, or each
/// of its errors.
fn refused(manifest: &Manifest, errors: sofi::Errors) -> elements::Error {
    let errors: Vec<sofi::Error> = errors.into_iter().collect();
    if errors.iter().all(|error| matches!(error, sofi::Error::NoElements { .. })) {
        return elements::Error::NoElements { manifest: manifest.clone() };
    }
    elements::Error::Generator {
        manifest: manifest.clone(),
        reasons: errors.iter().map(chained).collect(),
    }
}

/// The text of `error` and of each error under it, as `a: b: c`.
fn chained(error: &sofi::Error) -> String {
    let error: &dyn std::error::Error = error;
    std::iter::successors(Some(error), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// The mistakes in the sources of `check`, under the tags the generator
/// emits for its manifest.
pub(crate) fn linted(check: &Check) -> Result<Vec<Finding>, elements::Error> {
    let elements =
        check.rename.iter().fold(sofi::html::Elements::new(&check.manifest), |elements, rule| {
            elements.rename(&rule.from, &rule.to)
        });
    let generated = check
        .types
        .iter()
        .fold(elements, sofi::Elements::types)
        .generate()
        .map_err(|errors| refused(&Manifest::File(check.manifest.clone()), errors))?;
    let linter = sofi::Linter::new(&generated);
    Ok(check
        .sources
        .iter()
        .flat_map(|source| {
            let syntax = match source.syntax {
                elements::Syntax::Html => sofi::Syntax::Html,
                elements::Syntax::Maud => sofi::Syntax::Maud,
            };
            linter.check(&source.text, syntax).into_iter().map(|finding| Finding {
                file: source.path.clone(),
                line: finding.line,
                message: finding.to_string(),
                tag: Tag(finding.tag),
            })
        })
        .collect())
}

/// The directory in `cache` of the package `name` at `version`, when it is
/// there with the digest `integrity`.
pub(crate) fn verified_dir(
    cache: &Cache,
    name: &str,
    version: &Version,
    integrity: &str,
) -> Option<PackageDir> {
    cache.package(name, &version.to_string()).filter(|dir| dir.verified(integrity))
}

/// Where `cache` keeps `release`, when it has it with the release's digest.
pub(crate) fn in_cache(cache: Option<&Cache>, release: &Release) -> InCache {
    cache
        .map(|cache| {
            verified_dir(cache, release.name.as_str(), &release.version, release.integrity.as_str())
                .map(|dir| InCache::Dir(dir.path().to_path_buf()))
                .unwrap_or(InCache::Absent)
        })
        .unwrap_or(InCache::NoCache)
}

/// `package` in `cache`, unless it is there with the digest its check names:
/// the pin's or the lock's, else the one its registry gives now; what it is, by
/// the `customElements` of its package.json.
pub(crate) fn install(
    cache: Option<&Cache>,
    package: &wanted::Package,
) -> Result<wanted::Unpacked, wanted::Error> {
    let dir = cache
        .ok_or(wanted::Error::NoCache)?
        .package(package.name.as_str(), &package.version.to_string())
        .ok_or_else(|| stalled(package, ErrorKind::Unsupported))?;
    let fresh = placed(&dir, package)?;
    let elements = std::fs::read_to_string(dir.path().join("package.json"))
        .ok()
        .and_then(|json| package_field(&json, "customElements"));
    let kind = elements.map(|_| wanted::Kind::Library).unwrap_or(wanted::Kind::Script);
    Ok(wanted::Unpacked { fresh, kind })
}

/// `package` could not be put into the cache because of `source`.
fn failure(package: &wanted::Package, source: RegistryError) -> wanted::Error {
    wanted::Error::Download { name: package.name.clone(), version: package.version.clone(), source }
}

/// `package` could not be put into the cache: the world said `kind`.
fn stalled(package: &wanted::Package, kind: ErrorKind) -> wanted::Error {
    failure(
        package,
        RegistryError::NoAnswer {
            name: package.name.clone(),
            registry: package.route.registry.clone(),
            cause: Cause(kind),
        },
    )
}

/// The digest the tarball of `package` must have and where it is served: a
/// lock entry says both, the registry says the rest.
fn target(package: &wanted::Package) -> Result<(Integrity, TarballUrl), wanted::Error> {
    if let wanted::Check::Locked(located) = &package.check {
        let (tarball, integrity) = &**located;
        return Ok((integrity.clone(), tarball.clone()));
    }
    let text = packument_text(&package.name, &package.route).map_err(|e| failure(package, e))?;
    let packument: Parsed = text.parse().map_err(|_| stalled(package, ErrorKind::InvalidData))?;
    let release = packument
        .releases
        .get(&package.version)
        .ok_or_else(|| stalled(package, ErrorKind::NotFound))?;
    let integrity = package.check.digest().unwrap_or(&release.integrity).clone();
    Ok((integrity, release.tarball.clone()))
}

/// `package` in `dir`: left alone when it is there with its digest, else
/// downloaded, which only a tarball with the digest it must have is.
fn placed(dir: &PackageDir, package: &wanted::Package) -> Result<wanted::Fresh, wanted::Error> {
    let cached = |integrity: &Integrity| dir.verified(integrity.as_str());
    // The pin or the lock names the digest, so a cached package needs no registry.
    if package.check.digest().is_some_and(cached) {
        return Ok(wanted::Fresh::Cached);
    }
    let (integrity, tarball) = target(package)?;
    if cached(&integrity) {
        return Ok(wanted::Fresh::Cached);
    }
    let bytes = tarball_bytes(package, tarball.as_str()).map_err(|e| failure(package, e))?;
    let digest =
        verified(&bytes, &integrity).ok_or_else(|| failure(package, RegistryError::Mismatch))?;
    dir.install(&digest, |into| unpack(&bytes, into))
        .map_err(|error| stalled(package, error.kind()))?;
    Ok(wanted::Fresh::Downloaded)
}

/// The registry did not answer `name`, for `kind`.
fn no_answer(name: &PackageName, route: &Route, kind: ErrorKind) -> RegistryError {
    RegistryError::NoAnswer {
        name: name.clone(),
        registry: route.registry.clone(),
        cause: Cause(kind),
    }
}

/// `request` with the registry's token and a limit of `seconds` for the whole call;
/// a status of 400 or more is an answer, not an error.
fn timed<B>(
    request: ureq::RequestBuilder<B>,
    auth: &Auth,
    seconds: u64,
) -> ureq::RequestBuilder<B> {
    let request = match auth {
        Auth::Bearer(token) => request.header("Authorization", token.expose()),
        Auth::Anonymous => request,
    };
    request
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(seconds)))
        .build()
}

/// The body of a successful answer; a missing `name` is `not_found`, which the
/// three requests word each their own way.
fn answered(
    sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    name: &PackageName,
    route: &Route,
    not_found: RegistryError,
) -> Result<ureq::Body, RegistryError> {
    let response = sent.map_err(|error| no_answer(name, route, kind_of(&error)))?;
    match response.status().as_u16() {
        200..=299 => Ok(response.into_body()),
        401 | 403 => Err(RegistryError::Unauthorized {
            name: name.clone(),
            registry: route.registry.clone(),
        }),
        404 => Err(not_found),
        _ => Err(no_answer(name, route, ErrorKind::Other)),
    }
}

/// The tarball at `url` of `package`; the registry's token goes only to the
/// registry's own address.
fn tarball_bytes(package: &wanted::Package, url: &str) -> Result<Vec<u8>, RegistryError> {
    let (name, route) = (&package.name, &package.route);
    let own = url.strip_prefix(route.registry.as_str()).is_some_and(|rest| rest.starts_with('/'));
    let anonymous = Auth::Anonymous;
    let auth = if own { &route.auth } else { &anonymous };
    answered(
        timed(ureq::get(url), auth, 300).call(),
        name,
        route,
        no_answer(name, route, ErrorKind::NotFound),
    )?
    .with_config()
    .limit(MAX_TARBALL)
    .read_to_vec()
    .map_err(|error| no_answer(name, route, kind_of(&error)))
}

/// Writes `bytes` to `path` through a temporary file beside it and a rename,
/// so an interrupted write leaves the old file whole; its permissions stay.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    // A symlinked file keeps its link: the file it points at is replaced.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let temporary =
        PathBuf::from([target.as_os_str(), OsStr::new(".tmp")].into_iter().collect::<OsString>());
    let permissions = std::fs::metadata(&target).ok().map(|old| old.permissions());
    std::fs::File::create(&temporary)
        .and_then(|file| {
            // Set before the text goes in, so a token in `.npmrc` is never readable by others.
            permissions.map(|permissions| file.set_permissions(permissions)).unwrap_or(Ok(()))?;
            (&file).write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, &target))
        .inspect_err(|_| drop(std::fs::remove_file(&temporary)))
}

/// The file at `path` as the plan asks for it; a missing file is an answer,
/// not an error.
pub(crate) fn found(path: &Path) -> Result<File, FileError> {
    match std::fs::read(path) {
        // shortcut: no Unix mode is read, until `vendor` is ported and copies it.
        Ok(bytes) => Ok(File::Found { path: path.to_owned(), bytes, mode: None }),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Ok(File::Missing { path: path.to_owned() })
        }
        Err(error) => Err(FileError::Read { path: path.to_owned(), cause: Cause(error.kind()) }),
    }
}

/// The text of the `.npmrc` in `dir`; a missing file is an empty one.
fn npmrc_file(dir: &Path) -> Result<String, FileError> {
    let path = dir.join(".npmrc");
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(FileError::Read { path, cause: Cause(error.kind()) }),
    }
}

/// The `.npmrc` of the project in `dir` over the one of the home directory,
/// with each `${NAME}` the environment has filled in; one it has not stays,
/// and the plan names it when a line it routes by uses it.
pub(crate) fn npmrc_beside(dir: &Path) -> Result<Text, FileError> {
    let home = std::env::var_os("HOME")
        .map(|home| npmrc_file(Path::new(&home)))
        .transpose()?
        .unwrap_or_default();
    let text = format!("{home}\n{}", npmrc_file(dir)?);
    // The lookup always answers, so `interpolate` has no error to give.
    let filled = interpolate(&text, &|name| {
        Some(std::env::var(name).unwrap_or_else(|_| format!("${{{name}}}")))
    });
    Ok(Text::new(filled.unwrap_or(text)))
}

/// The packument of `name` as `route`'s registry sends it.
pub(crate) fn packument_text(name: &PackageName, route: &Route) -> Result<String, RegistryError> {
    let request = ureq::get(&route.registry.packument(name)).header("Accept", ACCEPT);
    let missing = RegistryError::NotFound { name: name.clone(), registry: route.registry.clone() };
    answered(timed(request, &route.auth, 60).call(), name, route, missing)?
        .with_config()
        .limit(MAX_PACKUMENT)
        .read_to_string()
        .map_err(|error| no_answer(name, route, kind_of(&error)))
}

/// What `route`'s registry warns of `name` at `version`, an advisory per line
/// as `id title`: npm's bulk advisory endpoint, asked for this release alone.
pub(crate) fn advisory_text(
    name: &PackageName,
    version: &Version,
    route: &Route,
) -> Result<String, RegistryError> {
    let asked = serde_json::json!({ name.as_str(): [version.to_string()] }).to_string();
    let url = format!("{}/-/npm/v1/security/advisories/bulk", route.registry.as_str());
    let request = ureq::post(&url).header("Content-Type", "application/json");
    let sent = timed(request, &route.auth, 60).send(asked.as_str());
    answered(sent, name, route, no_answer(name, route, ErrorKind::NotFound))?
        .with_config()
        .limit(MAX_PACKUMENT)
        .read_to_string()
        .map_err(|error| no_answer(name, route, kind_of(&error)))
        .and_then(|body| {
            serde_json::from_str(&body).map_err(|_| no_answer(name, route, ErrorKind::InvalidData))
        })
        .map(|answer| advisory_lines(name.as_str(), &answer))
}

/// The advisories of `name` in npm's answer, a line `id title` each: the id is the
/// last segment of the advisory's URL, the title has its whitespace squeezed to one line.
fn advisory_lines(name: &str, answer: &serde_json::Value) -> String {
    answer
        .get(name)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|advisory| {
            let id = advisory.get("url")?.as_str()?.rsplit('/').next()?;
            let title = advisory.get("title")?.as_str()?;
            Some(format!("{id} {}", title.split_whitespace().collect::<Vec<_>>().join(" ")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The kind of IO failure `error` is the closest to.
fn kind_of(error: &ureq::Error) -> ErrorKind {
    if let ureq::Error::Io(error) = error {
        error.kind()
    } else if matches!(error, ureq::Error::Timeout(_)) {
        ErrorKind::TimedOut
    } else {
        ErrorKind::Other
    }
}

/// The cache `explicit` names, else the default root the library reads.
pub(crate) fn cache_dir(explicit: Option<&PathBuf>) -> Result<Cache, Error> {
    explicit.map(Cache::new).or_else(Cache::user).ok_or(Error::NoCache)
}

/// The nearest package-lock.json above (or in) the directory of `manifest`;
/// none when there is none.
pub(crate) fn lock_of(manifest: &Path) -> Result<Option<PathBuf>, FileError> {
    let dir = manifest.parent().unwrap_or_else(|| Path::new(""));
    let absolute =
        std::path::absolute(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })
            .map_err(|error| FileError::Read {
                path: dir.to_owned(),
                cause: Cause(error.kind()),
            })?;
    Ok(absolute
        .ancestors()
        .map(|ancestor| ancestor.join("package-lock.json"))
        .find(|lock| lock.is_file()))
}

/// The nearest package-lock.json above `manifest` as the plan asks for it; a
/// missing lock is an answer, not an error.
pub(crate) fn lock_found(manifest: &Path) -> Result<File, FileError> {
    match lock_of(manifest)? {
        Some(lock) => found(&lock),
        None => Ok(File::Missing { path: manifest.with_file_name("package-lock.json") }),
    }
}

/// The `sha512-<base64>` digest of `bytes` when it is one of those in
/// `integrity`; a weaker digest there is never compared.
fn verified(bytes: &[u8], integrity: &Integrity) -> Option<String> {
    let digest = format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes)));
    integrity.as_str().split_whitespace().any(|hash| hash == digest).then_some(digest)
}

/// Writes the files of the `.tgz` `bytes` into `into`, without their leading
/// `package/`. Only regular files are written: no link can point out of `into`.
fn unpack(bytes: &[u8], into: &Path) -> io::Result<()> {
    std::fs::create_dir_all(into).and_then(|()| {
        tar::Archive::new(flate2::read::GzDecoder::new(bytes))
            .entries()?
            .try_for_each(|entry| extract(entry?, into))
    })
}

/// Writes `entry` under `into` when it is a regular file with a safe path.
// `mut` because tar's `unpack` takes `&mut self`.
fn extract(mut entry: tar::Entry<'_, impl Read>, into: &Path) -> io::Result<()> {
    let path: PathBuf = entry.path()?.components().skip(1).collect();
    let safe = !path.as_os_str().is_empty()
        && path.components().all(|part| matches!(part, Component::Normal(_)));
    let target = into.join(&path);
    if safe && entry.header().entry_type().is_file() {
        target
            .parent()
            .map(std::fs::create_dir_all)
            .unwrap_or(Ok(()))
            .and_then(|()| entry.unpack(&target).map(drop))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package tarball whose `integrity` is the sha512 of its bytes.
    const TINY: &[u8] = include_bytes!("../tests/fixtures/tiny-1.0.0.tgz");
    const TINY_INTEGRITY: &str = "sha512-7ThNhg4gUCTAuGM7jg15U0fXNM8vaueI+ubaBtyoPbImJEEXborKjBM0skz1LLPeDia5py+conHqJf0m++lgZQ==";

    #[cfg(unix)]
    #[test]
    fn a_rewrite_replaces_the_file_whole_and_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".npmrc");
        std::fs::write(&path, "//h/:_authToken=secret\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        replace(&path, b"registry=https://h/\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "registry=https://h/\n");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn each_tag_a_rename_breaks_is_its_own_reason() {
        let check = Check {
            manifest: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../sofi/tests/fixtures/diff-old.json"),
            types: None,
            rename: vec!["x-*=X-*".parse().unwrap()],
            sources: Vec::new(),
        };
        let said = linted(&check).err().ok_or("the rename was accepted").unwrap().to_string();
        assert!(
            said.ends_with(
                r#": renaming <x-button> with "x-*" = "X-*" gives "X-button", which is not a custom element name; renaming <x-old> with "x-*" = "X-*" gives "X-old", which is not a custom element name"#
            ),
            "{said}"
        );
    }

    /// `error` and each error of its `source()` chain, as the user reads them.
    fn chain(error: &dyn std::error::Error) -> Vec<String> {
        std::iter::successors(Some(error), |error| error.source())
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn an_npmrc_that_cannot_be_read_names_its_path_then_the_kind_alone() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".npmrc")).unwrap();
        let error = npmrc_file(dir.path()).err().ok_or("a directory was read").unwrap();
        assert_eq!(
            chain(&error),
            [
                format!("cannot read {}", dir.path().join(".npmrc").display()),
                "is a directory".to_owned()
            ]
        );
    }

    #[test]
    fn a_tarball_matches_only_its_own_sha512_digest() {
        let tiny = Some(TINY_INTEGRITY.to_owned());
        let integrity = Integrity::try_from(TINY_INTEGRITY).unwrap();
        assert_eq!(verified(TINY, &integrity), tiny);
        assert_eq!(
            verified(TINY, &Integrity::try_from(format!("sha1-x {TINY_INTEGRITY}")).unwrap()),
            tiny
        );
        assert_eq!(verified(b"tampered", &integrity), None);
    }

    #[test]
    fn a_tarball_unpacks_without_its_package_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let tiny =
            Cache::new(tmp.path()).package("tiny", "1.0.0").ok_or("not a plain name").unwrap();
        tiny.install(TINY_INTEGRITY, |into| unpack(TINY, into)).unwrap();
        let dir = tiny.path();
        assert_eq!(
            std::fs::read_to_string(dir.join("index.d.ts")).unwrap(),
            "export type Tiny = \"a\" | \"b\";\n"
        );
        assert!(dir.join("package.json").is_file());
        assert!(tiny.verified(TINY_INTEGRITY));
        // Nothing but the package is left in its parent.
        assert_eq!(std::fs::read_dir(tmp.path().join("npm")).unwrap().count(), 1);
    }

    /// A tar entry: its path as written, its symlink target, its contents.
    type Raw<'a> = (&'a str, Option<&'a Path>, &'a [u8]);

    type Tgz = tar::Builder<flate2::write::GzEncoder<Vec<u8>>>;

    /// `header` for `path` as written, which `tar::Header::set_path` would
    /// refuse for a `..`: a symlink to `link` when given, else a file of `data`.
    // `mut` because tar's setters take `&mut self`.
    fn raw_header(mut header: tar::Header, (path, link, data): Raw<'_>) -> io::Result<tar::Header> {
        header.as_old_mut().name.iter_mut().zip(path.bytes()).for_each(|(slot, byte)| *slot = byte);
        header.set_size(u64::try_from(data.len()).map_err(io::Error::other)?);
        header.set_mode(0o644);
        header.set_entry_type(
            link.map(|_| tar::EntryType::Symlink).unwrap_or(tar::EntryType::Regular),
        );
        link.map(|target| header.set_link_name(target)).unwrap_or(Ok(()))?;
        header.set_cksum();
        Ok(header)
    }

    /// `builder` with the entry `raw` appended.
    // `mut` because tar's `append` takes `&mut self`.
    fn appended(mut builder: Tgz, raw: Raw<'_>) -> io::Result<Tgz> {
        let header = raw_header(tar::Header::new_gnu(), raw)?;
        builder.append(&header, raw.2).map(|()| builder)
    }

    /// A `.tgz` of `entries`.
    fn tarball(entries: &[Raw<'_>]) -> io::Result<Vec<u8>> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        entries
            .iter()
            .try_fold(tar::Builder::new(gzip), |builder, &raw| appended(builder, raw))?
            .into_inner()?
            .finish()
    }

    #[test]
    fn no_tarball_entry_lands_outside_the_package() {
        // given a tarball that climbs out with `..` and through a symlink
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let into = tmp.path().join("npm").join("evil@1.0.0");
        let bytes = tarball(&[
            ("package/../../x.js", None, b"evil"),
            ("package/link", Some(&outside), b""),
            ("package/link/passwd", None, b"evil"),
            ("package/ok.js", None, b"fine"),
        ])
        .unwrap();

        // when it is unpacked
        unpack(&bytes, &into).unwrap();

        // then only the plain file lands, and only inside the package
        assert!(!tmp.path().join("x.js").exists());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert!(!std::fs::symlink_metadata(into.join("link")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(into.join("ok.js")).unwrap(), "fine");
    }
}
