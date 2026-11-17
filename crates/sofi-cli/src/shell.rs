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
        self, Change, Check, Kept, Magnitude, Manifest, MarkupError, Module, Request, Selection,
        Tag,
    },
    exchange::{InCache, Registry},
    fetch::{self as wanted, RegistryError},
    file::{Cause, Error as FileError, File},
    npmrc::interpolate,
    registry::Packument as Parsed,
    secret::{Bearer, Text},
};

use crate::dependencies::package_field;
use sofi_core::package::{Integrity, PackageId, PackageName, TarballUrl};

/// The largest tarball taken from the registry, so one response cannot fill memory.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

/// The most a tarball may unpack to, so a small gzip bomb cannot fill the disk.
const MAX_UNPACKED: u64 = 2 * 1024 * 1024 * 1024;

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
            magnitude: match change.magnitude {
                sofi::Magnitude::Major => Magnitude::Major,
                sofi::Magnitude::Minor => Magnitude::Minor,
            },
            tag: Tag(change.tag),
            message: change.message,
        })
        .collect();
    Ok(Module { manifest: request.manifest.clone(), changes, kept })
}

/// The `custom-elements.json` of `manifest`, and the cache the generator
/// needs for it: a file is its own path; a cached manifest is found through
/// the `customElements` of its package.json, in the cache only when it holds
/// the directory the integrity `manifest` names.
fn manifest_path<'c>(
    cache: Option<&'c Cache>,
    manifest: &Manifest,
) -> Result<(PathBuf, Option<&'c Cache>), elements::Error> {
    let unreadable = |source| elements::Error::Unreadable { manifest: manifest.clone(), source };
    let (id, integrity) = match manifest {
        Manifest::File(path) => return Ok((path.clone(), None)),
        Manifest::Cached(release) => (&release.0, &release.1),
    };
    let uncached = || unreadable(FileError::Uncached(id.clone()));
    let cache = cache.ok_or_else(uncached)?;
    let InCache::Dir(library) = in_cache(Some(cache), integrity) else {
        return Err(uncached());
    };
    let package_json = library.join("package.json");
    let text = std::fs::read_to_string(&package_json).map_err(|error| {
        unreadable(FileError::Read { path: package_json.clone(), cause: Cause(error.kind()) })
    })?;
    let path = package_field(&text, "customElements")
        .and_then(|field| sofi::package_file(&library, &field))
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
pub(crate) fn linted(check: &Check) -> Result<Vec<MarkupError>, elements::Error> {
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
            linter.check(&source.text, syntax).into_iter().map(|error| MarkupError {
                file: source.path.clone(),
                line: error.line,
                message: error.to_string(),
                tag: Tag(error.tag.into()),
            })
        })
        .collect())
}

/// Where `cache` keeps the package with the digest `integrity`: a directory
/// that is there was placed after the tarball matched the digest.
pub(crate) fn in_cache(cache: Option<&Cache>, integrity: &Integrity) -> InCache {
    match cache.map(|cache| cache.package(integrity)) {
        None => InCache::NoCache,
        Some(dir) if dir.exists() => InCache::Dir(dir.path().to_path_buf()),
        Some(_) => InCache::Absent,
    }
}

/// `package` in `cache`, unless it is there under its digest; what it is, by
/// the `customElements` of its package.json.
pub(crate) fn fetch(
    cache: Option<&Cache>,
    package: &wanted::Package,
) -> Result<wanted::Unpacked, wanted::Error> {
    let (dir, fresh) = placed(cache.ok_or(wanted::Error::NoCache)?, package)?;
    let elements = std::fs::read_to_string(dir.path().join("package.json"))
        .ok()
        .and_then(|json| package_field(&json, "customElements"));
    let kind = elements.map(|_| wanted::Kind::Library).unwrap_or(wanted::Kind::Script);
    Ok(wanted::Unpacked { fresh, kind })
}

/// `package` could not be put into the cache because of `source`.
fn failure(package: &wanted::Package, source: RegistryError) -> wanted::Error {
    wanted::Error::Download { id: package.id.clone(), source }
}

/// `package` could not be put into the cache: the world said `kind`.
fn stalled(package: &wanted::Package, kind: ErrorKind) -> wanted::Error {
    failure(
        package,
        RegistryError::NoAnswer {
            name: package.id.name.clone(),
            registry: package.registry.url.clone(),
            cause: Cause(kind),
        },
    )
}

/// Where the tarball of `package` is served: the registry says.
fn target(package: &wanted::Package) -> Result<TarballUrl, wanted::Error> {
    let text =
        packument_text(&package.id.name, &package.registry).map_err(|e| failure(package, e))?;
    let packument: Parsed = text.parse().map_err(|_| stalled(package, ErrorKind::InvalidData))?;
    let release = packument
        .releases
        .get(&package.id.version)
        .ok_or_else(|| stalled(package, ErrorKind::NotFound))?;
    Ok(release.tarball.clone())
}

/// `package` in `cache` and its directory: left alone when it is there under
/// its digest, else downloaded, which only a tarball with that digest is.
fn placed(
    cache: &Cache,
    package: &wanted::Package,
) -> Result<(PackageDir, wanted::Fresh), wanted::Error> {
    let integrity = &package.integrity;
    // The digest is known, so a cached package needs no registry.
    let dir = cache.package(integrity);
    if dir.exists() {
        return Ok((dir, wanted::Fresh::Cached));
    }
    let tarball = target(package)?;
    let bytes = tarball_bytes(package, tarball.as_str()).map_err(|e| failure(package, e))?;
    matches_integrity(&bytes, integrity)
        .then_some(())
        .ok_or_else(|| failure(package, RegistryError::Mismatch))?;
    dir.store(|into| unpack(&bytes, into, MAX_UNPACKED))
        .map_err(|error| stalled(package, error.kind()))?;
    Ok((dir, wanted::Fresh::Downloaded))
}

/// The registry did not answer `name`, for `kind`.
fn no_answer(name: &PackageName, registry: &Registry, kind: ErrorKind) -> RegistryError {
    RegistryError::NoAnswer {
        name: name.clone(),
        registry: registry.url.clone(),
        cause: Cause(kind),
    }
}

/// `request` with the registry's token and a limit of `seconds` for the whole call;
/// a status of 400 or more is an answer, not an error.
fn timed<B>(
    request: ureq::RequestBuilder<B>,
    token: Option<&Bearer>,
    seconds: u64,
) -> ureq::RequestBuilder<B> {
    let request = match token {
        Some(token) => request.header("Authorization", token.expose()),
        None => request,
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
    registry: &Registry,
    not_found: RegistryError,
) -> Result<ureq::Body, RegistryError> {
    let response = sent.map_err(|error| no_answer(name, registry, kind_of(&error)))?;
    match response.status().as_u16() {
        200..=299 => Ok(response.into_body()),
        401 | 403 => {
            Err(RegistryError::Unauthorized { name: name.clone(), registry: registry.url.clone() })
        }
        404 => Err(not_found),
        _ => Err(no_answer(name, registry, ErrorKind::Other)),
    }
}

/// The tarball at `url` of `package`; the registry's token goes only to the
/// registry's own address.
fn tarball_bytes(package: &wanted::Package, url: &str) -> Result<Vec<u8>, RegistryError> {
    let (name, registry) = (&package.id.name, &package.registry);
    let own = url.strip_prefix(registry.url.as_str()).is_some_and(|rest| rest.starts_with('/'));
    let token = if own { registry.token.as_ref() } else { None };
    answered(
        timed(ureq::get(url), token, 300).call(),
        name,
        registry,
        no_answer(name, registry, ErrorKind::NotFound),
    )?
    .with_config()
    .limit(MAX_TARBALL)
    .read_to_vec()
    .map_err(|error| no_answer(name, registry, kind_of(&error)))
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
        Ok(bytes) => Ok(File::Found { path: path.to_owned(), bytes, mode: mode_of(path) }),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Ok(File::Missing { path: path.to_owned() })
        }
        Err(error) => Err(FileError::Read { path: path.to_owned(), cause: Cause(error.kind()) }),
    }
}

/// The Unix permission bits of `path`; none on a system without them.
#[cfg(unix)]
fn mode_of(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).ok().map(|meta| meta.permissions().mode() & 0o7777)
}

/// The Unix permission bits of `path`; none on a system without them.
#[cfg(not(unix))]
const fn mode_of(_: &Path) -> Option<u32> {
    None
}

/// Gives `path` the permission bits `mode`, where the system has them.
#[cfg(unix)]
pub(crate) fn chmod(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Gives `path` the permission bits `mode`, where the system has them.
#[cfg(not(unix))]
pub(crate) const fn chmod(_: &Path, _: u32) -> io::Result<()> {
    Ok(())
}

/// Directories that hold no runtime file.
const SKIPPED: &[&str] = &["node_modules", "test", "tests", "docs", "__tests__"];

/// The files under `dir`, relative to it, without following symlinks or
/// entering a directory of `SKIPPED` or `out`, the canonical directory the run
/// writes into, which would otherwise be copied into itself.
pub(crate) fn listed(dir: &Path, out: Option<&Path>) -> Result<Vec<PathBuf>, FileError> {
    walk(dir, out).map(|files| {
        files.iter().filter_map(|file| file.strip_prefix(dir).ok()).map(Path::to_path_buf).collect()
    })
}

/// The files under `dir`, each with `dir` in front.
fn walk(dir: &Path, out: Option<&Path>) -> Result<Vec<PathBuf>, FileError> {
    let unreadable =
        |error: io::Error| FileError::Read { path: dir.to_owned(), cause: Cause(error.kind()) };
    std::fs::read_dir(dir)
        .map_err(unreadable)?
        .map(|entry| entry.map_err(unreadable).and_then(|entry| entry_files(&entry, out)))
        .collect::<Result<Vec<_>, _>>()
        .map(|found| found.concat())
}

/// The files of one directory `entry`: itself, or those under it.
fn entry_files(entry: &std::fs::DirEntry, out: Option<&Path>) -> Result<Vec<PathBuf>, FileError> {
    let path = entry.path();
    let kind = entry.file_type().ok();
    let skipped = entry.file_name().to_str().is_some_and(|name| SKIPPED.contains(&name))
        || out.is_some_and(|out| std::fs::canonicalize(&path).is_ok_and(|real| real == out));
    if kind.is_some_and(|kind| kind.is_dir()) && !skipped {
        walk(&path, out)
    } else if kind.is_some_and(|kind| kind.is_file()) {
        Ok(vec![path])
    } else {
        Ok(Vec::new())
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

/// The packument of `name` as the registry sends it.
pub(crate) fn packument_text(
    name: &PackageName,
    registry: &Registry,
) -> Result<String, RegistryError> {
    let request = ureq::get(registry.url.packument(name).as_str()).header("Accept", ACCEPT);
    let missing = RegistryError::NotFound { name: name.clone(), registry: registry.url.clone() };
    answered(timed(request, registry.token.as_ref(), 60).call(), name, registry, missing)?
        .with_config()
        .limit(MAX_PACKUMENT)
        .read_to_string()
        .map_err(|error| no_answer(name, registry, kind_of(&error)))
}

/// What the registry warns of `name` at `version`, an advisory per line
/// as `id title`: npm's bulk advisory endpoint, asked for this release alone.
pub(crate) fn advisory_text(id: &PackageId, registry: &Registry) -> Result<String, RegistryError> {
    let PackageId { name, version } = id;
    let asked = serde_json::json!({ name.as_str(): [version.to_string()] }).to_string();
    let url = format!("{}/-/npm/v1/security/advisories/bulk", registry.url.as_str());
    let request = ureq::post(&url).header("Content-Type", "application/json");
    let sent = timed(request, registry.token.as_ref(), 60).send(asked.as_str());
    answered(sent, name, registry, no_answer(name, registry, ErrorKind::NotFound))?
        .with_config()
        .limit(MAX_PACKUMENT)
        .read_to_string()
        .map_err(|error| no_answer(name, registry, kind_of(&error)))
        .and_then(|body| {
            serde_json::from_str(&body)
                .map_err(|_| no_answer(name, registry, ErrorKind::InvalidData))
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

/// Whether `bytes` has the sha512 digest `integrity` keeps.
fn matches_integrity(bytes: &[u8], integrity: &Integrity) -> bool {
    integrity.to_string() == format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes)))
}

/// Writes the files of the `.tgz` `bytes` into `into`, without their leading
/// `package/`. Only regular files are written: no link can point out of `into`.
/// A stream that unpacks to more than `limit` bytes is cut short and fails.
fn unpack(bytes: &[u8], into: &Path, limit: u64) -> io::Result<()> {
    std::fs::create_dir_all(into).and_then(|()| {
        tar::Archive::new(flate2::read::GzDecoder::new(bytes).take(limit))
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
#[expect(clippy::disallowed_methods, reason = "the tests check what the shell wrote on disk")]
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
        let integrity = TINY_INTEGRITY.parse::<Integrity>().unwrap();
        assert!(matches_integrity(TINY, &integrity));
        assert!(matches_integrity(
            TINY,
            &format!("sha1-eA== {TINY_INTEGRITY}").parse::<Integrity>().unwrap()
        ));
        assert!(!matches_integrity(b"tampered", &integrity));
    }

    #[test]
    fn a_tarball_unpacks_without_its_package_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let integrity = TINY_INTEGRITY.parse::<Integrity>().unwrap();
        let tiny = Cache::new(tmp.path()).package(&integrity);
        tiny.store(|into| unpack(TINY, into, MAX_UNPACKED)).unwrap();
        let dir = tiny.path();
        assert_eq!(
            std::fs::read_to_string(dir.join("index.d.ts")).unwrap(),
            "export type Tiny = \"a\" | \"b\";\n"
        );
        assert!(dir.join("package.json").is_file());
        // Nothing but the package is left in its parent.
        assert_eq!(std::fs::read_dir(dir.parent().unwrap()).unwrap().count(), 1);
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
        unpack(&bytes, &into, MAX_UNPACKED).unwrap();

        // then only the plain file lands, and only inside the package
        assert!(!tmp.path().join("x.js").exists());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        assert!(!std::fs::symlink_metadata(into.join("link")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(into.join("ok.js")).unwrap(), "fine");
    }

    #[test]
    fn a_tarball_that_unpacks_past_the_limit_fails() {
        // given a small gzip of a file larger than the limit
        let tmp = tempfile::tempdir().unwrap();
        let bytes = tarball(&[("package/big.js", None, &[b'x'; 4096])]).unwrap();

        // when it is unpacked with a limit below that size
        let result = unpack(&bytes, &tmp.path().join("big@1.0.0"), 1024);

        // then it fails
        assert!(result.is_err());
    }
}
