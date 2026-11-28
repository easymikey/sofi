//! The side of the dependency commands that touches the world: files, the
//! environment, the network and the cache directory. It performs the requests
//! the core's plans make.

use std::{
    io::{self, ErrorKind, Read},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use sha2::{Digest as _, Sha256, Sha384, Sha512};
use sofi::{Cache, PackageDir};
use sofi_core::{
    elements::{self, Check, FileMarkupError, Kept, Manifest, Module, Request, Selection},
    exchange::{InCache, Registry},
    fetch::{self as wanted, RegistryError},
    file::{Cause, Error as FileError, File},
    npmrc::interpolate,
    registry::Packument as Parsed,
    secret::{Bearer, Text},
};

use sofi_core::{
    integrity::{Algorithm, Integrity},
    package_json::PackageJson,
    package_name::{PackageId, PackageName},
    registry_url::TarballUrl,
};

/// The largest tarball taken from the registry, so one response cannot fill memory.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

/// The most a tarball may unpack to, so a small gzip bomb cannot fill the disk.
const MAX_UNPACKED: u64 = 2 * 1024 * 1024 * 1024;

/// The most entries a tarball may have, so a small gzip of empty files cannot fill the inodes.
const MAX_ENTRIES: usize = 100_000;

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
    let changes = sofi::__private::diff(old.as_ref(), new.as_ref());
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
        unreadable(FileError::Read { path: package_json.clone(), cause: Cause::from(&error) })
    })?;
    let path = serde_json::from_str::<PackageJson>(&text)
        .ok()
        .and_then(|package| package.custom_elements)
        .and_then(|field| sofi::__private::package_file(&library, &field))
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
    let elements = sofi::html::Elements::new(&path)
        .only(select.only.iter().cloned())
        .except(select.except.iter().cloned());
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
pub(crate) fn linted(check: &Check) -> Result<Vec<FileMarkupError>, elements::Error> {
    let elements = sofi::html::Elements::new(&check.manifest).rename(check.rename.iter().cloned());
    let generated = check
        .types
        .iter()
        .fold(elements, sofi::Elements::types)
        .generate()
        .map_err(|errors| refused(&Manifest::File(check.manifest.clone()), errors))?;
    let linter = sofi::__private::Linter::new(&generated);
    Ok(check
        .sources
        .iter()
        .flat_map(|source| {
            linter
                .check(&source.text, source.syntax)
                .into_iter()
                .map(|error| FileMarkupError { file: source.path.clone(), error })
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
        .and_then(|json| serde_json::from_str::<PackageJson>(&json).ok())
        .and_then(|manifest| manifest.custom_elements);
    let kind = elements.map(|_| wanted::Kind::Library).unwrap_or(wanted::Kind::Script);
    Ok(wanted::Unpacked { fresh, kind })
}

/// `package` could not be put into the cache because of `source`.
fn failure(package: &wanted::Package, source: RegistryError) -> wanted::Error {
    wanted::Error::Download { id: package.id.clone(), source }
}

/// `package` did not unpack into `path` of the cache: the world said `kind`;
/// a stream that is not gzip or tar, or ends early, is the archive's fault,
/// anything else the cache's.
fn unstored(package: &wanted::Package, path: &Path, error: &io::Error) -> wanted::Error {
    let (kind, cause) = (error.kind(), Cause::from(error));
    let unreadable =
        matches!(kind, ErrorKind::InvalidInput | ErrorKind::InvalidData | ErrorKind::UnexpectedEof);
    // A one-field tuple: `match_bool` refuses a `bool` match, and `if` is a nested block.
    match (unreadable,) {
        (true,) => {
            failure(package, RegistryError::Archive { name: package.id.name.clone(), cause })
        }
        (false,) => wanted::Error::Store { path: path.to_path_buf(), cause },
    }
}

/// Where the tarball of `package` is served: the registry says.
fn target(package: &wanted::Package) -> Result<TarballUrl, wanted::Error> {
    let registry = &package.registry.url;
    let text =
        packument_text(&package.id.name, &package.registry).map_err(|e| failure(package, e))?;
    let packument: Parsed = text.parse().map_err(|_| {
        failure(
            package,
            RegistryError::NotPackument {
                name: package.id.name.clone(),
                registry: registry.clone(),
            },
        )
    })?;
    packument.releases.get(&package.id.version).map(|release| release.tarball.clone()).ok_or_else(
        || {
            failure(
                package,
                RegistryError::NoVersion { id: package.id.clone(), registry: registry.clone() },
            )
        },
    )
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
    let bytes = tarball_bytes(package, &tarball).map_err(|e| failure(package, e))?;
    matches_integrity(&bytes, integrity)
        .then_some(())
        .ok_or_else(|| failure(package, RegistryError::Mismatch))?;
    sofi::__private::store_package(&dir, |into| unpack(&bytes, into, MAX_UNPACKED, MAX_ENTRIES))
        .map_err(|error| unstored(package, dir.path(), &error))?;
    Ok((dir, wanted::Fresh::Downloaded))
}

/// The registry did not answer `name`, for `kind`.
fn no_answer(name: &PackageName, registry: &Registry, kind: ErrorKind) -> RegistryError {
    RegistryError::NoAnswer {
        name: name.clone(),
        registry: registry.url.clone(),
        cause: Cause::from(kind),
    }
}

/// `request` with the registry's token and a limit of `seconds` for the whole call;
/// a status of 400 or more is an answer, not an error. A request to an https
/// URL stays on https through every redirect.
fn timed<B>(
    request: ureq::RequestBuilder<B>,
    token: Option<&Bearer>,
    seconds: u64,
) -> ureq::RequestBuilder<B> {
    let request = match token {
        Some(token) => request.header("Authorization", token.expose()),
        None => request,
    };
    let secure = request.uri_ref().and_then(|uri| uri.scheme_str()) == Some("https");
    request
        .config()
        .http_status_as_error(false)
        .https_only(secure)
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

/// The tarball at `tarball` of `package`; it gets the `.npmrc` token whose key
/// is the longest prefix of its URL, so no host without a key sees a token.
/// A redirect goes without the token: ureq drops `Authorization` when it follows one.
fn tarball_bytes(
    package: &wanted::Package,
    tarball: &TarballUrl,
) -> Result<Vec<u8>, RegistryError> {
    let (name, registry) = (&package.id.name, &package.registry);
    answered(
        timed(ureq::get(tarball.as_str()), registry.tarball_token(tarball), 300).call(),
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
    sofi::__private::replace_file(&target, bytes)
}

/// The file at `path` as the plan asks for it; a missing file is an answer,
/// not an error.
pub(crate) fn found(path: &Path) -> Result<File, FileError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(File::Found { path: path.to_owned(), bytes, mode: mode_of(path) }),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Ok(File::Missing { path: path.to_owned() })
        }
        Err(error) => Err(FileError::Read { path: path.to_owned(), cause: Cause::from(&error) }),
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

/// Lists package files, including explicitly selected bundles in test or documentation folders.
pub(crate) fn listed(
    dir: &Path,
    out: Option<&Path>,
    selected: Option<&[PathBuf]>,
) -> Result<Vec<PathBuf>, FileError> {
    if selected.is_some()
        && std::fs::symlink_metadata(dir)
            .map_err(|error| FileError::Read { path: dir.to_owned(), cause: Cause::from(&error) })?
            .is_symlink()
    {
        return Ok(Vec::new());
    }
    let selected = selected.map(|paths| paths.iter().map(|p| dir.join(p)).collect::<Vec<_>>());
    walk(dir, |entry| entry_files(entry, out, selected.as_deref()))
        .map(|files| relative(dir, &files))
}

fn relative(dir: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    files.iter().filter_map(|file| file.strip_prefix(dir).ok()).map(Path::to_path_buf).collect()
}

/// Lists every published file under `dir`, including hidden files and source-excluded names.
pub(crate) fn published(dir: &Path, out: &Path) -> Result<Vec<PathBuf>, FileError> {
    if published_dir_exists(dir, out)? {
        walk(dir, published_entry).map(|files| relative(dir, &files))
    } else {
        Ok(Vec::new())
    }
}

/// Checks the output path from its root down so even a dangling scope link is reported.
fn published_dir_exists(dir: &Path, out: &Path) -> Result<bool, FileError> {
    if dir != out
        && let Some(parent) =
            dir.parent().filter(|p| !p.as_os_str().is_empty() && p.starts_with(out))
        && !published_dir_exists(parent, out)?
    {
        return Ok(false);
    }
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_symlink() => Err(FileError::Symlink { link: dir.to_owned() }),
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => {
            Err(FileError::Read { path: dir.to_owned(), cause: ErrorKind::NotADirectory.into() })
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(FileError::Read { path: dir.to_owned(), cause: Cause::from(&error) }),
    }
}

fn published_entry(entry: &std::fs::DirEntry) -> Result<Vec<PathBuf>, FileError> {
    let path = entry.path();
    let kind = entry
        .file_type()
        .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) })?;
    if kind.is_dir() {
        walk(&path, published_entry)
    } else if kind.is_file() {
        Ok(vec![path])
    } else if kind.is_symlink() {
        Err(FileError::Symlink { link: path })
    } else {
        Err(FileError::Read { path, cause: ErrorKind::InvalidData.into() })
    }
}

/// The files under `dir`, each with `dir` in front.
fn walk(
    dir: &Path,
    files: impl Fn(&std::fs::DirEntry) -> Result<Vec<PathBuf>, FileError>,
) -> Result<Vec<PathBuf>, FileError> {
    let unreadable =
        |error: io::Error| FileError::Read { path: dir.to_owned(), cause: Cause::from(&error) };
    std::fs::read_dir(dir)
        .map_err(unreadable)?
        .map(|entry| entry.map_err(unreadable).and_then(|entry| files(&entry)))
        .collect::<Result<Vec<_>, _>>()
        .map(|found| found.concat())
}

/// The files of one directory `entry`: itself, or those under it.
fn entry_files(
    entry: &std::fs::DirEntry,
    out: Option<&Path>,
    selected: Option<&[PathBuf]>,
) -> Result<Vec<PathBuf>, FileError> {
    let path = entry.path();
    if selected.is_some_and(|files| !files.iter().any(|file| file.starts_with(&path))) {
        return Ok(Vec::new());
    }
    let kind = entry
        .file_type()
        .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) })?;
    let name = entry.file_name();
    let skipped = match selected {
        Some(files) => name.eq_ignore_ascii_case("node_modules") || files.contains(&path),
        None => name.to_str().is_some_and(|name| SKIPPED.contains(&name)),
    };
    if kind.is_dir()
        && !skipped
        && !out.is_some_and(|out| std::fs::canonicalize(&path).is_ok_and(|real| real == out))
    {
        walk(&path, |child| entry_files(child, out, selected))
    } else if kind.is_file() && selected.is_none_or(|files| files.contains(&path)) {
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
        Err(error) => Err(FileError::Read { path, cause: Cause::from(&error) }),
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
    answered(timed(request, registry.token(), 60).call(), name, registry, missing)?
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
    let sent = timed(request, registry.token(), 60).send(asked.as_str());
    answered(sent, name, registry, no_answer(name, registry, ErrorKind::NotFound))?
        .with_config()
        .limit(MAX_PACKUMENT)
        .read_to_string()
        .map_err(|error| no_answer(name, registry, kind_of(&error)))
        .and_then(|body| {
            serde_json::from_str(&body)
                .ok()
                .and_then(|answer| advisory_lines(name.as_str(), &answer))
                .ok_or_else(|| no_answer(name, registry, ErrorKind::InvalidData))
        })
}

/// The advisories of `name` in npm's answer, a line `id title` each: the id is the
/// last segment of the advisory's URL, the title has its whitespace squeezed to one line.
fn advisory_lines(name: &str, answer: &serde_json::Value) -> Option<String> {
    let line = |advisory: &serde_json::Value| {
        let id = advisory.get("url")?.as_str()?.rsplit('/').next()?;
        let title = advisory.get("title")?.as_str()?.split_whitespace().collect::<Vec<_>>();
        (!id.is_empty() && !id.contains(char::is_whitespace) && !title.is_empty())
            .then(|| format!("{id} {}", title.join(" ")))
    };
    let found = answer.as_object()?.iter().try_fold(None, |found, (package, records)| {
        let lines = records.as_array()?.iter().map(line).collect::<Option<Vec<_>>>()?;
        Some((package == name).then_some(lines).or(found))
    })?;
    Some(found.unwrap_or_default().join("\n"))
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

/// Whether `bytes` has the digest of `integrity`, hashed with its algorithm.
fn matches_integrity(bytes: &[u8], integrity: &Integrity) -> bool {
    let hashed = match integrity.algorithm() {
        Algorithm::Sha256 => Sha256::digest(bytes).to_vec(),
        Algorithm::Sha384 => Sha384::digest(bytes).to_vec(),
        Algorithm::Sha512 => Sha512::digest(bytes).to_vec(),
    };
    integrity.digest() == hashed
}

/// Writes the files of the `.tgz` `bytes` into `into`, without their leading
/// `package/`. Only regular files are written: no link can point out of `into`.
/// A stream that unpacks to more than `limit` bytes is cut short and fails, and
/// so does one of more than `entries` entries.
fn unpack(bytes: &[u8], into: &Path, limit: u64, entries: usize) -> io::Result<()> {
    std::fs::create_dir_all(into)?;
    tar::Archive::new(flate2::read::GzDecoder::new(bytes).take(limit))
        .entries()?
        .enumerate()
        .try_for_each(|(at, entry)| {
            extract((at < entries).then_some(entry).ok_or(ErrorKind::InvalidData)??, into)
        })
}

/// Writes `entry` under `into` when it is a regular file with a safe path, as
/// 0o755 when the entry has an execute bit and 0o644 otherwise, as npm does.
// `mut` because tar's `unpack` takes `&mut self`.
fn extract(mut entry: tar::Entry<'_, impl Read>, into: &Path) -> io::Result<()> {
    let path: PathBuf = entry.path()?.components().skip(1).collect();
    let safe = !path.as_os_str().is_empty()
        && path.components().all(|part| matches!(part, Component::Normal(_)));
    let target = into.join(&path);
    if safe && entry.header().entry_type().is_file() {
        let mode = match entry.header().mode()? & 0o111 {
            0 => 0o644,
            _ => 0o755,
        };
        target
            .parent()
            .map(std::fs::create_dir_all)
            .unwrap_or(Ok(()))
            .and_then(|()| entry.unpack(&target).map(drop))
            .and_then(|()| chmod(&target, mode))
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "the tests check what the shell wrote on disk")]
mod tests {
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
        sync::mpsc,
    };

    use rstest::rstest;
    use sofi_core::npmrc::Registries;

    use std::io::Write as _;

    use super::*;

    #[test]
    fn bundle_listing_enters_only_selected_documentation_and_test_paths() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let bundle = PathBuf::from("docs/tests/ui.min.js");
        let map = PathBuf::from("docs/tests/ui.min.js.map");
        let nested = PathBuf::from("docs/node_modules/other/ui.min.js");
        std::fs::create_dir_all(dir.join("docs/tests")).unwrap();
        std::fs::create_dir_all(dir.join("docs/node_modules/other")).unwrap();
        std::fs::write(dir.join(&bundle), []).unwrap();
        std::fs::write(dir.join(&map), []).unwrap();
        std::fs::write(dir.join(&nested), []).unwrap();
        assert_eq!(listed(dir, None, None).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            listed(dir, None, Some(&[bundle.clone(), nested])).unwrap(),
            core::slice::from_ref(&bundle)
        );
        let selected = [bundle, map];
        let found: std::collections::BTreeSet<_> =
            listed(dir, None, Some(&selected)).unwrap().into_iter().collect();
        assert_eq!(found, selected.into_iter().collect());
    }

    #[cfg(unix)]
    #[test]
    fn bundle_listing_skips_linked_files_directories_and_package_roots() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let outside = tempfile::tempdir().unwrap();
        let bundle = PathBuf::from("ui.min.js");
        std::fs::write(outside.path().join(&bundle), []).unwrap();
        std::os::unix::fs::symlink(outside.path().join(&bundle), dir.join(&bundle)).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.join("docs")).unwrap();
        let selected = [bundle.clone(), Path::new("docs").join(&bundle)];
        assert_eq!(listed(dir, None, Some(&selected)).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            listed(&dir.join("docs"), None, Some(&[bundle])).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn published_lists_hidden_files_and_source_exclusions_relative_to_the_package() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("pkg@1");
        assert_eq!(published(&dir, temp.path()).unwrap(), Vec::<PathBuf>::new());
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/.stale"), []).unwrap();
        assert_eq!(published(&dir, temp.path()).unwrap(), [PathBuf::from("docs/.stale")]);
    }

    #[cfg(unix)]
    #[test]
    fn published_preserves_the_read_error_of_an_inaccessible_directory() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private");
        std::fs::create_dir(&path).unwrap();
        chmod(&path, 0).unwrap();
        // A privileged process may still have access.
        let expected = std::fs::read_dir(&path)
            .map(|_| Vec::new())
            .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) });
        let files = published(temp.path(), temp.path());
        chmod(&path, 0o700).unwrap();
        assert_eq!(files, expected);
    }

    #[cfg(unix)]
    #[rstest]
    #[case::root("vendor")]
    #[case::scope("vendor/@scope")]
    #[case::package("vendor/@scope/pkg@1")]
    #[case::nested("vendor/@scope/pkg@1/sub")]
    fn published_refuses_a_directory_link(#[case] link: &str) {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join(link);
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let out = temp.path().join("vendor");
        assert_eq!(published(&out.join("@scope/pkg@1"), &out), Err(FileError::Symlink { link }));
    }

    #[cfg(unix)]
    #[test]
    fn published_refuses_a_dangling_link() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("bundle.min.js");
        std::os::unix::fs::symlink("missing", &link).unwrap();
        assert_eq!(published(temp.path(), temp.path()), Err(FileError::Symlink { link }));
    }

    #[cfg(unix)]
    #[test]
    fn published_refuses_a_socket() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("socket");
        let _socket = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        assert_eq!(
            published(temp.path(), temp.path()),
            Err(FileError::Read { path, cause: ErrorKind::InvalidData.into() })
        );
    }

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
    fn a_rewrite_keeps_a_symlinked_file_and_a_tmp_file_of_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.toml");
        let link = dir.path().join("sofi.toml");
        std::fs::write(&real, "old").unwrap();
        std::fs::write(dir.path().join("real.toml.tmp"), "mine").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        replace(&link, b"new").unwrap();
        assert_eq!(
            (
                std::fs::read_to_string(&real).unwrap(),
                std::fs::read_to_string(dir.path().join("real.toml.tmp")).unwrap(),
                std::fs::symlink_metadata(&link).unwrap().is_symlink(),
            ),
            ("new".to_owned(), "mine".to_owned(), true)
        );
    }

    #[test]
    fn each_tag_a_rename_breaks_is_its_own_reason() {
        let check = Check {
            manifest: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/diff-old.json"),
            types: None,
            rename: vec!["x-*=*".parse().unwrap()],
            sources: Vec::new(),
        };
        let said = linted(&check).err().ok_or("the rename was accepted").unwrap().to_string();
        assert!(
            said.ends_with(
                r#": renaming <x-button> with "x-*" = "*" gives "button", which is not a custom element name; renaming <x-old> with "x-*" = "*" gives "old", which is not a custom element name"#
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

    #[cfg(unix)]
    #[test]
    fn an_npmrc_that_cannot_be_read_names_its_path_then_the_os_text() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".npmrc")).unwrap();
        let error = npmrc_file(dir.path()).err().ok_or("a directory was read").unwrap();
        assert_eq!(
            chain(&error),
            [
                format!("cannot read {}", dir.path().join(".npmrc").display()),
                "Is a directory (os error 21)".to_owned()
            ]
        );
    }

    #[rstest]
    #[case::its_own_digest(TINY, TINY_INTEGRITY.to_owned(), true)]
    #[case::among_other_algorithms(TINY, format!("sha1-eA== {TINY_INTEGRITY}"), true)]
    #[case::other_bytes(&b"tampered"[..], TINY_INTEGRITY.to_owned(), false)]
    #[case::sha256(TINY, "sha256-BfbZfpKrqG/kKfU6oJJTtbOYP0vpd3bsWTUzFS+ZZMc=".to_owned(), true)]
    #[case::sha384(TINY, "sha384-92TKRVyyrereR3vlo7F6rZ4iv9koNL1gcTLx4mGvICZKGDfJBPh5iG7WaVV1/dy2".to_owned(), true)]
    #[case::sha384_of_other_bytes(&b"tampered"[..], "sha384-92TKRVyyrereR3vlo7F6rZ4iv9koNL1gcTLx4mGvICZKGDfJBPh5iG7WaVV1/dy2".to_owned(), false)]
    fn a_tarball_matches_a_digest_of_its_algorithm(
        #[case] bytes: &[u8],
        #[case] integrity: String,
        #[case] matches: bool,
    ) {
        assert_eq!(matches_integrity(bytes, &integrity.parse::<Integrity>().unwrap()), matches);
    }

    #[test]
    fn a_tarball_unpacks_without_its_package_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let integrity = TINY_INTEGRITY.parse::<Integrity>().unwrap();
        let tiny = Cache::new(tmp.path()).package(&integrity);
        sofi::__private::store_package(&tiny, |into| unpack(TINY, into, MAX_UNPACKED, MAX_ENTRIES))
            .unwrap();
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
    fn appended(builder: Tgz, raw: Raw<'_>) -> io::Result<Tgz> {
        let header = raw_header(tar::Header::new_gnu(), raw)?;
        appended_header(builder, &header, raw.2)
    }

    /// `builder` with the entry of `header` and `data` appended.
    // `mut` because tar's `append` takes `&mut self`.
    fn appended_header(mut builder: Tgz, header: &tar::Header, data: &[u8]) -> io::Result<Tgz> {
        builder.append(header, data).map(|()| builder)
    }

    /// `header` with the permission bits `mode`.
    // `mut` because tar's setters take `&mut self`.
    fn moded(mut header: tar::Header, mode: u32) -> tar::Header {
        header.set_mode(mode);
        header.set_cksum();
        header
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
        unpack(&bytes, &into, MAX_UNPACKED, MAX_ENTRIES).unwrap();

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
        let result = unpack(&bytes, &tmp.path().join("big@1.0.0"), 1024, MAX_ENTRIES);

        // then it fails
        assert!(result.is_err());
    }

    #[test]
    fn a_tarball_of_more_entries_than_the_cap_fails_as_an_unreadable_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let package = tiny("");
        let bytes = tarball(&[
            ("package/a.js", None, b"a"),
            ("package/b.js", None, b"b"),
            ("package/c.js", None, b"c"),
        ])
        .unwrap();

        let error = unpack(&bytes, &tmp.path().join("many@1.0.0"), MAX_UNPACKED, 2).unwrap_err();

        assert!(matches!(
            unstored(&package, tmp.path(), &error),
            wanted::Error::Download { source: RegistryError::Archive { .. }, .. }
        ));
    }

    #[test]
    fn a_tarball_at_the_cap_unpacks() {
        let tmp = tempfile::tempdir().unwrap();
        let bytes = tarball(&[("package/a.js", None, b"a"), ("package/b.js", None, b"b")]).unwrap();

        unpack(&bytes, &tmp.path().join("two@1.0.0"), MAX_UNPACKED, 2).unwrap();

        assert!(tmp.path().join("two@1.0.0/b.js").is_file());
    }

    #[cfg(unix)]
    #[rstest]
    #[case::everyone(0o777, 0o755)]
    #[case::nothing(0o000, 0o644)]
    #[case::private(0o600, 0o644)]
    #[case::group_writable(0o664, 0o644)]
    #[case::owner_executes(0o100, 0o755)]
    #[case::setuid(0o4755, 0o755)]
    fn an_unpacked_file_is_0o644_or_0o755_when_the_entry_executes(
        #[case] entry: u32,
        #[case] kept: u32,
    ) {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = tempfile::tempdir().unwrap();
        let header = raw_header(tar::Header::new_gnu(), ("package/a.js", None, b"x")).unwrap();
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let bytes = appended_header(tar::Builder::new(gzip), &moded(header, entry), b"x")
            .unwrap()
            .into_inner()
            .unwrap()
            .finish()
            .unwrap();
        let into = tmp.path().join("modes@1.0.0");

        unpack(&bytes, &into, MAX_UNPACKED, MAX_ENTRIES).unwrap();

        let mode = std::fs::metadata(into.join("a.js")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, kept);
    }

    /// `registry=…` and `tokens` of an `.npmrc` for the package `tiny`.
    fn tiny(npmrc: &str) -> wanted::Package {
        let name = "tiny".parse::<PackageName>().unwrap();
        wanted::Package {
            registry: Registries::read(&Text::new(npmrc.to_owned())).unwrap().of(&name),
            id: PackageId { name, version: "1.0.0".parse().unwrap() },
            integrity: TINY_INTEGRITY.parse().unwrap(),
        }
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";

    fn redirect(to: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    /// A server on a free port that answers its first request with `answer` and
    /// sends that request's head to the receiver.
    fn answering_once(answer: String) -> io::Result<(u16, mpsc::Receiver<String>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let (sent, head) = mpsc::channel();
        std::thread::spawn(move || drop(answered_head(&listener, &answer, &sent)));
        Ok((port, head))
    }

    /// Sends the head of the first request to `listener` to `sent`, lower-cased, and writes `answer`.
    fn answered_head(
        listener: &TcpListener,
        answer: &str,
        sent: &mpsc::Sender<String>,
    ) -> io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        let lines = BufReader::new(stream.try_clone()?)
            .lines()
            .map_while(Result::ok)
            .take_while(|line| !line.is_empty())
            .collect::<Vec<_>>();
        drop(sent.send(lines.join("\n").to_lowercase()));
        stream.write_all(answer.as_bytes())
    }

    #[test]
    fn a_tarball_goes_with_the_token_of_the_key_that_prefixes_its_url() {
        // given a registry at one path and a token key at another path of the same host
        let (port, head) = answering_once(OK.to_owned()).unwrap();
        let package = tiny(&format!(
            "registry=http://127.0.0.1:{port}/api\n//127.0.0.1:{port}/projects/42/:_authToken=project\n"
        ));
        let url =
            TarballUrl::try_from(format!("http://127.0.0.1:{port}/projects/42/tiny.tgz").as_str())
                .unwrap();

        // when the tarball is downloaded
        let bytes = tarball_bytes(&package, &url).unwrap();

        // then the server got the project token
        assert_eq!(bytes, b"ok");
        assert!(head.recv().unwrap().contains("authorization: bearer project"));
    }

    #[test]
    fn a_redirect_to_another_host_does_not_carry_the_token() {
        // given a registry with a token that redirects its tarball to another server
        let (other, seen_by_other) = answering_once(OK.to_owned()).unwrap();
        let (own, seen_by_own) =
            answering_once(redirect(&format!("http://127.0.0.1:{other}/tiny.tgz"))).unwrap();
        let package = tiny(&format!(
            "registry=http://127.0.0.1:{own}\n//127.0.0.1:{own}/:_authToken=s3cret\n"
        ));
        let url =
            TarballUrl::try_from(format!("http://127.0.0.1:{own}/tiny.tgz").as_str()).unwrap();

        // when the tarball is downloaded
        let bytes = tarball_bytes(&package, &url).unwrap();

        // then the registry got the token and the other server did not
        assert_eq!(bytes, b"ok");
        assert!(seen_by_own.recv().unwrap().contains("bearer s3cret"));
        assert!(!seen_by_other.recv().unwrap().contains("authorization"));
    }

    #[rstest]
    #[case::not_gzip(
        ErrorKind::InvalidInput,
        &["cannot download tiny@1.0.0", "the tarball of tiny is not a readable archive"],
    )]
    #[case::bad_data(
        ErrorKind::InvalidData,
        &["cannot download tiny@1.0.0", "the tarball of tiny is not a readable archive"],
    )]
    #[case::cut_short(
        ErrorKind::UnexpectedEof,
        &["cannot download tiny@1.0.0", "the tarball of tiny is not a readable archive"],
    )]
    #[case::read_only(
        ErrorKind::PermissionDenied,
        &["cannot write /cache/tiny", "permission denied"],
    )]
    #[case::disk_full(ErrorKind::StorageFull, &["cannot write /cache/tiny", "no storage space"])]
    fn an_unpack_failure_names_the_archive_or_the_cache_path(
        #[case] kind: ErrorKind,
        #[case] said: &[&str],
    ) {
        let error = unstored(&tiny(""), Path::new("/cache/tiny"), &io::Error::from(kind));
        assert_eq!(chain(&error)[..2], *said);
    }

    #[test]
    fn bytes_that_are_not_gzip_are_an_unreadable_archive() {
        // given a cache and bytes that are no gzip
        let tmp = tempfile::tempdir().unwrap();
        let package = tiny("");
        let dir = Cache::new(tmp.path()).package(&package.integrity);

        // when they are unpacked into it
        let unpacks = |into: &Path| unpack(b"not a tarball", into, MAX_UNPACKED, MAX_ENTRIES);
        let error = sofi::__private::store_package(&dir, unpacks).unwrap_err();

        // then the failure is the archive's, not the cache's
        assert!(matches!(
            unstored(&package, dir.path(), &error),
            wanted::Error::Download { source: RegistryError::Archive { .. }, .. }
        ));
    }
}
