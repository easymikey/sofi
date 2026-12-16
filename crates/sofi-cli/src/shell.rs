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
    advisory::AdvisoryRecord,
    elements::{
        self, FileFinding, Kept, LintRequest, Manifest, ManifestComparison, ManifestDiff, Selection,
    },
    exchange::{InCache, PackumentMap, PackumentResponse, Registry},
    fetch::{self, RegistryError},
    file::{Cause, CopyPair, CopyStatus, Error as FileError, File},
    integrity::{Algorithm, Integrity},
    package_json::PackageJson,
    package_name::{PackageId, PackageName},
    registry_url::TarballUrl,
    report::Expected,
    secret::Text,
};

/// Keep-alive HTTP connection pools for verified TLS and per-registry strict-ssl opt-outs.
pub(crate) struct HttpPool {
    verified: ureq::Agent,
    unverified: ureq::Agent,
}

impl HttpPool {
    /// Builds keep-alive HTTP agents with verified platform roots and a no-redirect strict-ssl bypass.
    pub(crate) fn new() -> Self {
        Self { verified: build_agent(false), unverified: build_agent(true) }
    }

    fn agent_for(&self, url: &str, registry: &Registry) -> &ureq::Agent {
        select_agent(self, url, registry)
    }
}

fn select_agent<'a>(pool: &'a HttpPool, url: &str, registry: &Registry) -> &'a ureq::Agent {
    let exempt =
        url.parse::<ureq::http::Uri>().is_ok_and(|uri| allows_unverified_https(&uri, registry));
    if exempt { &pool.unverified } else { &pool.verified }
}

fn build_agent(skip_cert_verification: bool) -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .disable_verification(skip_cert_verification)
        .build();
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .save_redirect_history(true)
        .tls_config(tls);
    let config = if skip_cert_verification { config.max_redirects(0) } else { config };
    ureq::Agent::new_with_config(config.build())
}

/// The largest tarball taken from the registry, so one response cannot fill memory.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

/// The most a tarball may unpack to, so a small gzip bomb cannot fill the disk.
const MAX_UNPACKED: u64 = 2 * 1024 * 1024 * 1024;

/// The most entries a tarball may have, so a small gzip of empty files cannot fill the inodes.
const MAX_ENTRIES: usize = 100_000;

/// The largest packument or advisory response taken from a registry, so one response cannot fill memory.
const MAX_REGISTRY_JSON: u64 = 64 * 1024 * 1024;

/// The abbreviated packument is enough, and far smaller; npm asks the same way.
const PACKUMENT_ACCEPT: &str =
    "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// Compares the selected elements of the two manifests as the generated Rust sees them.
pub(crate) fn compare_manifests(
    cache: Option<&Cache>,
    comparison: &ManifestComparison,
) -> Result<ManifestDiff, elements::Error> {
    let old = generate_selection(cache, &comparison.before, &comparison.selection)?;
    let new = generate_selection(cache, &comparison.after, &comparison.selection)?;
    let kept = old.as_ref().or(new.as_ref()).map(|_| Kept::Elements).unwrap_or(Kept::Nothing);
    let changes = sofi::diff::diff(old.as_ref(), new.as_ref());
    Ok(ManifestDiff { after: comparison.after.clone(), changes, kept })
}

/// The `custom-elements.json` of `manifest`, and the cache the generator
/// needs for it: a file is its own path; a cached manifest is found through
/// the `customElements` of its package.json, in the cache only when it holds
/// the directory the integrity `manifest` names.
fn resolve_manifest<'c>(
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
    let text = read_text(&package_json).map_err(|error| {
        unreadable(FileError::Read { path: package_json.clone(), cause: Cause::from(&error) })
    })?;
    let path = serde_json::from_str::<PackageJson>(&text)
        .ok()
        .and_then(|package| package.custom_elements_target())
        .map(|target| target.join_under(&library))
        .ok_or_else(|| elements::Error::NoElements { manifest: manifest.clone() })?;
    Ok((path, Some(cache)))
}

/// Generates the selected elements of one manifest. An empty selection returns `None`.
fn generate_selection(
    cache: Option<&Cache>,
    manifest: &Manifest,
    selection: &Selection,
) -> Result<Option<sofi::GeneratedModule>, elements::Error> {
    let (path, cache) = resolve_manifest(cache, manifest)?;
    let elements = sofi::html::Elements::new(&path)
        .only(selection.only.iter().cloned())
        .except(selection.except.iter().cloned());
    let elements = selection.types.iter().fold(elements, sofi::Elements::types);
    let elements =
        cache.into_iter().fold(elements, |elements, cache| elements.cache(cache.clone()));
    let empties = |error: &sofi::Error| {
        matches!(error, sofi::Error::NothingSelected { .. } | sofi::Error::NoElements { .. })
    };
    elements.generate().map(Some).or_else(|errors| {
        let errors: Vec<sofi::Error> = errors.into_iter().collect();
        let reasons = errors.iter().map(error_chain).collect();
        errors
            .iter()
            .all(empties)
            .then_some(None)
            .ok_or_else(|| elements::Error::Generator { manifest: manifest.clone(), reasons })
    })
}

/// What the generator said of the manifest `manifest`: no element, or each
/// of its errors.
fn manifest_error(manifest: &Manifest, errors: sofi::Errors) -> elements::Error {
    let errors: Vec<sofi::Error> = errors.into_iter().collect();
    if errors.iter().all(|error| matches!(error, sofi::Error::NoElements { .. })) {
        return elements::Error::NoElements { manifest: manifest.clone() };
    }
    elements::Error::Generator {
        manifest: manifest.clone(),
        reasons: errors.iter().map(error_chain).collect(),
    }
}

/// The text of `error` and of each error under it, as `a: b: c`.
fn error_chain(error: &sofi::Error) -> String {
    let error: &dyn std::error::Error = error;
    std::iter::successors(Some(error), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

/// Finds mistakes in each markup source under the tags the generator emits for the manifest(s).
pub(crate) fn lint_markup(
    cache: Option<&Cache>,
    request: &LintRequest,
) -> Result<Vec<FileFinding>, elements::Error> {
    let generated: Vec<_> =
        request
            .targets
            .iter()
            .map(|target| {
                let elements = sofi::html::Elements::new(&target.manifest)
                    .only(target.only.iter().cloned())
                    .except(target.except.iter().cloned())
                    .rename(target.rename.iter().cloned())
                    .cache(cache.cloned())
                    .pins(request.pins.clone());
                target.types.iter().fold(elements, sofi::Elements::types).generate().map_err(
                    |errors| manifest_error(&Manifest::File(target.manifest.clone()), errors),
                )
            })
            .collect::<Result<_, _>>()?;
    let linter = sofi::lint::Linter::from_modules(&generated);
    Ok(request
        .sources
        .iter()
        .flat_map(|source| {
            linter
                .check(&source.text, source.syntax)
                .into_iter()
                .map(|finding| FileFinding { file: source.path.clone(), finding })
        })
        .collect())
}

/// Only a complete, non-symlinked package counts as a cache hit.
pub(crate) fn in_cache(cache: Option<&Cache>, integrity: &Integrity) -> InCache {
    match cache.map(|cache| cache.package(integrity)) {
        None => InCache::NoCache,
        Some(dir) if dir.exists() => InCache::Dir(dir.path().to_path_buf()),
        Some(_) => InCache::Absent,
    }
}

/// `package` in `cache`, unless it is there under its digest; what it is, by
/// the `customElements` of its package.json. Reuses already-fetched packuments when present.
pub(crate) fn fetch(
    http: &HttpPool,
    cache: Option<&Cache>,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<fetch::FetchOutcome, fetch::Error> {
    let (dir, status) =
        cache_package(http, cache.ok_or(fetch::Error::NoCache)?, package, packuments)?;
    let manifest_path = read_text(dir.path().join("package.json"))
        .ok()
        .and_then(|json| serde_json::from_str::<PackageJson>(&json).ok())
        .and_then(|package_json| package_json.custom_elements);
    let kind =
        manifest_path.map(|_| fetch::PackageKind::Library).unwrap_or(fetch::PackageKind::Script);
    Ok(fetch::FetchOutcome { status, kind })
}

/// `package` could not be put into the cache because of `source`.
fn download_error(package: &fetch::Package, source: RegistryError) -> fetch::Error {
    fetch::Error::Download { id: package.id.clone(), source }
}

/// `package` did not unpack into `path` of the cache: the world said `kind`;
/// a stream that is not gzip or tar, or ends early, is the archive's fault,
/// anything else the cache's.
fn unpack_error(package: &fetch::Package, path: &Path, error: &io::Error) -> fetch::Error {
    let (kind, cause) = (error.kind(), Cause::from(error));
    let unreadable =
        matches!(kind, ErrorKind::InvalidInput | ErrorKind::InvalidData | ErrorKind::UnexpectedEof);
    if unreadable {
        download_error(package, RegistryError::Archive { name: package.id.name.clone(), cause })
    } else {
        fetch::Error::Store { path: path.to_path_buf(), cause }
    }
}

/// Reuses a parsed answer or fetches one for a pinned package.
fn cached_or_fetched_packument(
    http: &HttpPool,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<PackumentResponse, fetch::Error> {
    let key = (package.id.name.clone(), package.registry.clone());
    packuments
        .get(&key)
        .cloned()
        .unwrap_or_else(|| fetch_packument(http, &key.0, &key.1))
        .map_err(|err| download_error(package, err))
}

/// Where the tarball of `package` is served: the cached packument or the registry says.
fn resolve_tarball_url(
    http: &HttpPool,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<TarballUrl, fetch::Error> {
    let registry = &package.registry.url;
    let packument =
        cached_or_fetched_packument(http, package, packuments)?.parsed().map_err(|_| {
            download_error(
                package,
                RegistryError::NotPackument {
                    name: package.id.name.clone(),
                    registry: registry.clone(),
                },
            )
        })?;
    if let Some(release) = packument.releases().get(&package.id.version) {
        return Ok(release.tarball.clone());
    }
    let cause = if packument.shasum_only().contains(&package.id.version) {
        sofi_core::registry::LegacyShasum(package.id.clone()).into()
    } else {
        RegistryError::NoVersion { id: package.id.clone(), registry: registry.clone() }
    };
    Err(download_error(package, cause))
}

/// `package` in `cache` and its directory: left alone when it is there under
/// its digest, else downloaded, which only a tarball with that digest is.
fn cache_package(
    http: &HttpPool,
    cache: &Cache,
    package: &fetch::Package,
    packuments: &PackumentMap,
) -> Result<(PackageDir, fetch::FetchStatus), fetch::Error> {
    let integrity = &package.integrity;
    // The digest is known, so a cached package needs no registry.
    let dir = cache.package(integrity);
    if dir.exists() {
        return Ok((dir, fetch::FetchStatus::Cached));
    }
    let tarball = resolve_tarball_url(http, package, packuments)?;
    let bytes =
        download_tarball(http, package, &tarball).map_err(|e| download_error(package, e))?;
    matches_integrity(&bytes, integrity)
        .then_some(())
        .ok_or_else(|| download_error(package, RegistryError::Mismatch))?;
    dir.store(|into| unpack(&bytes, into, MAX_UNPACKED, MAX_ENTRIES))
        .map_err(|error| unpack_error(package, dir.path(), &error))?;
    Ok((dir, fetch::FetchStatus::Downloaded))
}

/// The registry did not answer `name`, for `kind`.
fn no_answer(name: &PackageName, registry: &Registry, kind: ErrorKind) -> RegistryError {
    RegistryError::NoAnswer {
        name: name.clone(),
        registry: registry.url.clone(),
        cause: Cause::from(kind),
    }
}

/// Add the token, scheme rule, and request timeout while preserving `HttpPool` connection sharing.
fn registry_request<B>(
    request: ureq::RequestBuilder<B>,
    registry: &Registry,
    timeout_seconds: u64,
) -> ureq::RequestBuilder<B> {
    let uri = request.uri_ref();
    let https_only = uri.and_then(ureq::http::Uri::scheme_str) == Some("https");
    let request = match uri.and_then(|uri| registry.tokens.for_url(&uri.to_string())) {
        Some(token) => request.header("Authorization", token.expose()),
        None => request,
    };
    request
        .config()
        .https_only(https_only)
        .timeout_global(Some(Duration::from_secs(timeout_seconds)))
        .build()
}

/// Checks the concrete request before allowing a registry's TLS exception.
fn allows_unverified_https(uri: &ureq::http::Uri, registry: &Registry) -> bool {
    uri.scheme_str() == Some("https")
        && uri.authority().is_some_and(|authority| {
            registry.allows_unverified_https(authority.as_str(), uri.path())
        })
}

/// Reports only the final host. Signed URLs and credentials must stay out of diagnostics.
fn access_denied(
    response: &ureq::http::Response<ureq::Body>,
    name: &PackageName,
    registry: &Registry,
) -> RegistryError {
    use ureq::ResponseExt as _;

    let uri = response.get_uri();
    let authority = uri
        .authority()
        .and_then(|authority| authority.as_str().rsplit('@').next())
        .unwrap_or_default();
    let status = response.status().as_u16();
    let help = if response.get_redirect_history().is_some_and(|history| history.len() > 1) {
        "no token was forwarded after the redirect; check access to the redirect destination"
            .to_owned()
    } else if registry.tokens.for_url(&uri.to_string()).is_some() {
        match status {
            401 => "a token was sent; check whether it is valid for this endpoint",
            _ => "a token was sent; check whether it has read access to this package",
        }
        .to_owned()
    } else if uri.to_string().starts_with(&format!("{}/", registry.url.as_str())) {
        format!(
            "no token was sent; for private packages add {}:_authToken=${{NPM_TOKEN}} to .npmrc",
            registry.url.token_key()
        )
    } else {
        "no token was sent; check the .npmrc token scope for this download endpoint".to_owned()
    };
    RegistryError::Unauthorized {
        name: name.clone(),
        authority: authority.into(),
        status,
        help: help.into_boxed_str(),
    }
}

/// The body of a successful answer; a missing `name` is `not_found`, which the
/// three requests word each their own way.
fn response_body(
    sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    name: &PackageName,
    registry: &Registry,
    not_found: RegistryError,
) -> Result<ureq::Body, RegistryError> {
    let response = sent.map_err(|error| request_error(name, registry, &error))?;
    match response.status().as_u16() {
        200..=299 => Ok(response.into_body()),
        401 | 403 => Err(access_denied(&response, name, registry)),
        404 => Err(not_found),
        _ => Err(no_answer(name, registry, ErrorKind::Other)),
    }
}

/// The tarball at `tarball` of `package`; it gets the `.npmrc` token whose key
/// is the longest prefix of its URL, so no host without a key sees a token.
/// A redirect goes without the token: ureq drops `Authorization` when it follows one.
fn download_tarball(
    http: &HttpPool,
    package: &fetch::Package,
    tarball: &TarballUrl,
) -> Result<Vec<u8>, RegistryError> {
    let (name, registry) = (&package.id.name, &package.registry);
    let request = http.agent_for(tarball.as_str(), registry).get(tarball.as_str());
    response_body(
        registry_request(request, registry, 300).call(),
        name,
        registry,
        no_answer(name, registry, ErrorKind::NotFound),
    )?
    .with_config()
    .limit(MAX_TARBALL)
    .read_to_vec()
    .map_err(|error| no_answer(name, registry, kind_of(&error)))
}

/// Missing means an unoccupied name, not a dangling symbolic link.
pub(crate) fn check_project_edit(
    path: &Path,
    condition: Expected,
    original: &File,
) -> Result<(), FileError> {
    let matches = match (condition, original) {
        (Expected::Missing, File::Found { .. }) => false,
        (Expected::OriginalRead, File::Found { .. }) => read_file(path)? == *original,
        (_, File::Missing { path: expected }) => match std::fs::symlink_metadata(path) {
            Ok(_) => false,
            Err(error) if error.kind() == ErrorKind::NotFound => path == expected,
            Err(error) => {
                return Err(FileError::Read { path: path.to_owned(), cause: Cause::from(&error) });
            }
        },
    };
    matches.then_some(()).ok_or_else(|| FileError::ConfigChanged { path: path.to_owned() })
}

/// Stages a project edit beside its target and publishes it only against the original read.
pub(crate) fn replace_project_file(original: &File, bytes: &[u8]) -> Result<bool, FileError> {
    use std::io::Write as _;

    let (path, expected) = match original {
        File::Found { path, bytes: held, .. } => (path, Some(held.as_slice())),
        File::Missing { path } => (path, None),
    };
    let changed = || FileError::ConfigChanged { path: path.clone() };
    let failed =
        |error: io::Error| FileError::Write { path: path.clone(), cause: Cause::from(&error) };
    let conflict = |error: io::Error, kind| {
        (error.kind() == kind).then(changed).unwrap_or_else(|| failed(error))
    };
    if expected == Some(bytes) {
        return (read_file(path)? == *original).then_some(false).ok_or_else(changed);
    }

    let target = match expected {
        None => path.clone(),
        Some(_) => std::fs::canonicalize(path).unwrap_or_else(|_| path.clone()),
    };
    let parent =
        target.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(failed)?;
    let lock = target.with_added_extension("sofi-lock");
    // All Sofi writers use the same staging name, including writers through symlinks.
    let staged = tempfile::Builder::new()
        .prefix(lock.file_name().unwrap_or_default())
        .rand_bytes(0)
        .make_in(parent, |lock| std::fs::File::create_new(lock))
        .map_err(|error| match error {
            held if held.kind() == ErrorKind::AlreadyExists => FileError::ConfigLocked { lock },
            other => failed(other),
        })?;
    if expected.is_some() {
        let metadata =
            std::fs::metadata(&target).map_err(|error| conflict(error, ErrorKind::NotFound))?;
        staged.as_file().set_permissions(metadata.permissions()).map_err(failed)?;
    }
    staged.as_file().write_all(bytes).and_then(|()| staged.as_file().sync_all()).map_err(failed)?;
    if expected.is_some() && read_file(path)? != *original {
        return Err(changed());
    }
    if expected.is_some() {
        staged.persist(target).map_err(|error| failed(error.error))?;
    } else {
        staged
            .persist_noclobber(target)
            .map_err(|error| conflict(error.error, ErrorKind::AlreadyExists))?;
    }
    Ok(true)
}

pub(crate) fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(sofi_io::read_text_bytes(path.as_ref())?)
        .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

/// The file at `path` as the plan asks for it; a missing file is an answer,
/// not an error.
pub(crate) fn read_file(path: &Path) -> Result<File, FileError> {
    match sofi_io::read_text_bytes(path) {
        Ok(bytes) => Ok(File::Found { path: path.to_owned(), bytes, mode: mode_of(path) }),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Ok(File::Missing { path: path.to_owned() })
        }
        Err(error) => Err(FileError::Read { path: path.to_owned(), cause: Cause::from(&error) }),
    }
}

/// Compare generated bytes without the input size limit or a second full copy.
pub(crate) fn output_matches(path: &Path, bytes: &[u8]) -> Result<bool, FileError> {
    match sofi_io::unchanged(path, bytes) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        result => result
            .map_err(|error| FileError::Read { path: path.to_owned(), cause: Cause::from(&error) }),
    }
}

/// Compares `pair.from` against `pair.to` without loading file bytes into memory.
/// A copy keeps the source's permissions, minus group and other write bits.
pub(crate) fn check_copy(pair: &CopyPair) -> Result<CopyStatus, FileError> {
    check_copy_as(pair, |mode| mode & 0o755)
}

/// Like [`check_copy`], for a copy that gets `written_mode(source mode)`.
pub(crate) fn check_copy_as(
    pair: &CopyPair,
    written_mode: fn(u32) -> u32,
) -> Result<CopyStatus, FileError> {
    let (from_file, from_meta) = open_regular(&pair.from)?;
    let source_mode = mode_of_meta(Some(&from_meta));
    let dest = match open_regular(&pair.to) {
        Ok(dest) => dest,
        Err(FileError::Missing { .. }) => return Ok(CopyStatus::Copy { source_mode }),
        Err(err) => return Err(err),
    };
    let (to_file, to_meta) = dest;
    let expected_mode = source_mode.map(written_mode);
    let actual_mode = mode_of_meta(Some(&to_meta));
    let same_meta = expected_mode.is_none_or(|mode| Some(mode) == actual_mode)
        && from_meta.len() == to_meta.len();
    if same_meta
        && files_equal(FileCursor::new(from_file, &pair.from), FileCursor::new(to_file, &pair.to))?
    {
        Ok(CopyStatus::Unchanged)
    } else {
        Ok(CopyStatus::Copy { source_mode })
    }
}

fn open_regular(path: &Path) -> Result<(std::fs::File, std::fs::Metadata), FileError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => return Err(FileError::Symlink { link: path.to_owned() }),
        Ok(meta) if meta.is_dir() => {
            return Err(FileError::Read {
                path: path.to_owned(),
                cause: ErrorKind::IsADirectory.into(),
            });
        }
        Ok(meta) if !meta.is_file() => {
            return Err(FileError::Read {
                path: path.to_owned(),
                cause: ErrorKind::InvalidData.into(),
            });
        }
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(FileError::Missing { path: path.to_owned() });
        }
        Err(err) => {
            return Err(FileError::Read { path: path.to_owned(), cause: Cause::from(&err) });
        }
    };
    let file = std::fs::File::open(path)
        .map_err(|err| FileError::Read { path: path.to_owned(), cause: Cause::from(&err) })?;
    Ok((file, meta))
}

struct FileCursor<'a> {
    file: std::fs::File,
    path: &'a Path,
    buf: [u8; 16 * 1024],
}

impl<'a> FileCursor<'a> {
    const fn new(file: std::fs::File, path: &'a Path) -> Self {
        Self { file, path, buf: [0_u8; 16 * 1024] }
    }
}

fn files_equal(mut from: FileCursor<'_>, mut to: FileCursor<'_>) -> Result<bool, FileError> {
    std::iter::repeat_with(|| compare_next_chunk(&mut from, &mut to))
        .find_map(Result::transpose)
        .transpose()
        .map(|outcome| outcome.unwrap_or(true))
}

fn compare_next_chunk(
    from: &mut FileCursor<'_>,
    to: &mut FileCursor<'_>,
) -> Result<Option<bool>, FileError> {
    let read_len = from
        .file
        .read(&mut from.buf)
        .map_err(|err| FileError::Read { path: from.path.to_owned(), cause: Cause::from(&err) })?;
    let Some(from_slice) = from.buf.get(..read_len) else {
        return Ok(Some(false));
    };
    compare_chunk(to, from_slice)
}

fn compare_chunk(to: &mut FileCursor<'_>, from_slice: &[u8]) -> Result<Option<bool>, FileError> {
    if from_slice.is_empty() {
        let at_eof = to.file.read(&mut to.buf).map(|n| n == 0).map_err(|err| FileError::Read {
            path: to.path.to_owned(),
            cause: Cause::from(&err),
        })?;
        return Ok(Some(at_eof));
    }
    let Some(to_slice) = to.buf.get_mut(..from_slice.len()) else {
        return Ok(Some(false));
    };
    match to.file.read_exact(to_slice) {
        Ok(()) if from_slice == to_slice => Ok(None),
        Ok(()) => Ok(Some(false)),
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => Ok(Some(false)),
        Err(err) => Err(FileError::Read { path: to.path.to_owned(), cause: Cause::from(&err) }),
    }
}

/// The Unix permission bits, absent when metadata or Unix modes are unavailable.
fn mode_of_meta(meta: Option<&std::fs::Metadata>) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.map(|file| file.permissions().mode() & 0o7777)
    }
    #[cfg(not(unix))]
    {
        let _: Option<&std::fs::Metadata> = meta;
        None
    }
}

/// The Unix permission bits of `path`; none on a system without them.
fn mode_of(path: &Path) -> Option<u32> {
    mode_of_meta(std::fs::metadata(path).ok().as_ref())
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

/// Lists package files, including explicitly selected bundles in test or documentation folders.
pub(crate) fn list_package_files(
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

/// Lists every file in the vendor output under `dir`, including hidden files and source-excluded names.
pub(crate) fn list_vendored_files(dir: &Path, out: &Path) -> Result<Vec<PathBuf>, FileError> {
    if vendor_dir_exists(dir, out)? {
        walk(dir, vendored_entry_files).map(|files| relative(dir, &files))
    } else {
        Ok(Vec::new())
    }
}

/// Checks the output path from its root down so even a dangling scope link is reported.
fn vendor_dir_exists(dir: &Path, out: &Path) -> Result<bool, FileError> {
    if dir != out
        && let Some(parent) =
            dir.parent().filter(|p| !p.as_os_str().is_empty() && p.starts_with(out))
        && !vendor_dir_exists(parent, out)?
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

fn vendored_entry_files(entry: &std::fs::DirEntry) -> Result<Vec<PathBuf>, FileError> {
    let path = entry.path();
    let kind = entry
        .file_type()
        .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) })?;
    if kind.is_dir() {
        walk(&path, vendored_entry_files)
    } else if kind.is_file() {
        Ok(vec![path])
    } else if kind.is_symlink() {
        Err(FileError::Symlink { link: path })
    } else {
        Err(FileError::Read { path, cause: ErrorKind::InvalidData.into() })
    }
}

enum FlatStep<I, E> {
    Items(I),
    Error(Option<E>),
}

impl<T, I: Iterator<Item = T>, E> Iterator for FlatStep<I, E> {
    type Item = Result<T, E>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Items(iter) => iter.next().map(Ok),
            Self::Error(err) => err.take().map(Err),
        }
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
        .flat_map(|entry| match entry.map_err(unreadable).and_then(|entry| files(&entry)) {
            Ok(paths) => FlatStep::Items(paths.into_iter()),
            Err(error) => FlatStep::Error(Some(error)),
        })
        .collect()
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
    if selected.is_none() && !sofi_core::package_json::ordinary_package_name(&name, kind.is_dir()) {
        return Ok(Vec::new());
    }
    let skipped = selected
        .is_some_and(|files| name.eq_ignore_ascii_case("node_modules") || files.contains(&path));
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
    match read_text(&path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(FileError::Read { path, cause: Cause::from(&error) }),
    }
}

/// The `.npmrc` of the project in `dir` over the one of the home directory,
/// with the environment values the plan needs to resolve active settings.
pub(crate) fn npmrc_beside(dir: &Path) -> Result<Text, FileError> {
    let home = std::env::var_os("HOME")
        .map(|home| npmrc_file(Path::new(&home)))
        .transpose()?
        .unwrap_or_default();
    let text = format!("{home}\n{}", npmrc_file(dir)?);
    Ok(Text::with_env(text, |name| std::env::var(name).ok()))
}

/// Fetch and parse the packument of `name`.
pub(crate) fn fetch_packument(
    http: &HttpPool,
    name: &PackageName,
    registry: &Registry,
) -> Result<PackumentResponse, RegistryError> {
    let url = registry.url.packument_url(name);
    let request =
        http.agent_for(url.as_str(), registry).get(url.as_str()).header("Accept", PACKUMENT_ACCEPT);
    let missing = RegistryError::NotFound { name: name.clone(), registry: registry.url.clone() };
    response_body(registry_request(request, registry, 60).call(), name, registry, missing)?
        .with_config()
        .limit(MAX_REGISTRY_JSON)
        .read_to_string()
        .map(|text| PackumentResponse::from(text.as_str()))
        .map_err(|error| no_answer(name, registry, kind_of(&error)))
}

/// Fetches the npm bulk advisories for one release.
pub(crate) fn advisories(
    http: &HttpPool,
    id: &PackageId,
    registry: &Registry,
) -> Result<Vec<AdvisoryRecord>, RegistryError> {
    let PackageId { name, version } = id;
    let request_body = serde_json::json!({ name.as_str(): [version.to_string()] }).to_string();
    let url = format!("{}/-/npm/v1/security/advisories/bulk", registry.url.as_str());
    let request =
        http.agent_for(&url, registry).post(&url).header("Content-Type", "application/json");
    let sent = registry_request(request, registry, 60).send(request_body.as_str());
    response_body(sent, name, registry, no_answer(name, registry, ErrorKind::NotFound))?
        .with_config()
        .limit(MAX_REGISTRY_JSON)
        .read_to_string()
        .map_err(|error| no_answer(name, registry, kind_of(&error)))
        .and_then(|body| {
            serde_json::from_str(&body)
                .ok()
                .and_then(|answer| parse_advisories(name, &answer))
                .ok_or_else(|| no_answer(name, registry, ErrorKind::InvalidData))
        })
}

fn advisory_record(advisory: &serde_json::Value) -> Option<AdvisoryRecord> {
    let id = advisory.get("url")?.as_str()?.rsplit('/').next()?;
    let title = advisory.get("title")?.as_str()?.split_whitespace().collect::<Vec<_>>();
    (!id.is_empty() && !id.contains(char::is_whitespace) && !title.is_empty())
        .then(|| AdvisoryRecord { id: id.to_owned(), title: title.join(" ") })
}

/// Reads npm's advisory identifiers and normalizes titles for single-line output.
fn parse_advisories(name: &PackageName, answer: &serde_json::Value) -> Option<Vec<AdvisoryRecord>> {
    let found = answer.as_object()?.iter().try_fold(None, |found, (package, records)| {
        let lines = records.as_array()?.iter().map(advisory_record).collect::<Option<Vec<_>>>()?;
        Some((package == name.as_str()).then_some(lines).or(found))
    })?;
    Some(found.unwrap_or_default())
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

/// Separates certificate verification failures from ordinary network and I/O errors.
fn request_error(name: &PackageName, registry: &Registry, error: &ureq::Error) -> RegistryError {
    let tls = if let ureq::Error::Rustls(tls) = error {
        Some(tls)
    } else if let ureq::Error::Io(io) = error {
        io.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>())
    } else {
        None
    };
    let Some(rustls::Error::InvalidCertificate(certificate)) = tls else {
        return no_answer(name, registry, kind_of(error));
    };
    let reason = if matches!(certificate, rustls::CertificateError::UnknownIssuer) {
        fetch::CertificateError::UnknownIssuer
    } else {
        fetch::CertificateError::Rejected
    };
    RegistryError::Certificate { name: name.clone(), registry: registry.url.clone(), reason }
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
mod tests {
    use rstest::rstest;
    use sofi_core::npmrc::Registries;
    use sofi_testkit::serve_once;

    use super::*;

    #[rstest]
    #[case("https://packages.example:8443/npm/@acme%2fui", true)]
    #[case("https://PACKAGES.example:8443/npm/ui.tgz", true)]
    #[case("https://packages.example:8443/npm-other/ui.tgz", false)]
    #[case("https://packages.example.other:8443/npm/ui.tgz", false)]
    #[case("https://packages.example/npm/ui.tgz", false)]
    #[case("http://packages.example:8443/npm/ui.tgz", false)]
    fn tls_exception_matches_only_the_registry_endpoint(#[case] url: &str, #[case] matches: bool) {
        let config = sofi_core::config::Config::read(
            Path::new("sofi.toml"),
            "[registries.corp]\nurl='https://packages.example:8443/npm/'\nscopes=['@corp']\nstrict-ssl=false",
            Registries::default(),
        ).unwrap();
        let registry = config.registries().of(&"@corp/ui".parse().unwrap());
        assert_eq!(allows_unverified_https(&url.parse().unwrap(), &registry), matches);
    }

    #[rstest]
    #[case("@corp/ui", "/team-mirror/ui.tgz", true)]
    #[case("@corp/ui", "/team/ui.tgz", false)]
    #[case("@corp/ui", "/team", false)]
    #[case("@corp/ui", "/private/ui.tgz", false)]
    #[case("@corp/ui", "/default/ui.tgz", false)]
    #[case("@corp/ui", "/previous/ui.tgz", false)]
    #[case("@corp/ui", "/team/test/ui.tgz", true)]
    #[case("@team/ui", "/team/test/ui.tgz", false)]
    #[case("@test/ui", "/other/ui.tgz", false)]
    fn a_tarball_under_a_nested_registry_uses_both_origin_and_destination_tls_policy(
        #[case] package: &str,
        #[case] path: &str,
        #[case] unverified: bool,
    ) {
        let npmrc = Registries::read(&Text::new(
            "registry=https://packages.example/default\n@private:registry=https://packages.example/private\n@corp:registry=https://packages.example/previous".to_owned()
        )).unwrap();
        let config = sofi_core::config::Config::read(
            Path::new("sofi.toml"),
            r#"[registries.corp]
url = "https://packages.example"
scopes = ["@corp"]
strict-ssl = false
[registries.verified]
url = "https://packages.example/team"
scopes = ["@team"]
[registries.test]
url = "https://packages.example/team/test"
scopes = ["@test"]
strict-ssl = false"#,
            npmrc,
        )
        .unwrap();
        let registry = config.registries().of(&package.parse().unwrap());
        let target = format!("https://packages.example{path}").parse().unwrap();
        assert_eq!(allows_unverified_https(&target, &registry), unverified);
    }

    #[rstest]
    #[case::unknown_issuer(
        true,
        Some(rustls::CertificateError::UnknownIssuer),
        Some(fetch::CertificateError::UnknownIssuer)
    )]
    #[case::unknown_issuer_direct(
        false,
        Some(rustls::CertificateError::UnknownIssuer),
        Some(fetch::CertificateError::UnknownIssuer)
    )]
    #[case::expired_certificate(
        true,
        Some(rustls::CertificateError::Expired),
        Some(fetch::CertificateError::Rejected)
    )]
    #[case::invalid_data(true, None, None)]
    fn a_registry_certificate_failure_has_a_trust_hint(
        #[case] wrapped: bool,
        #[case] rejected: Option<rustls::CertificateError>,
        #[case] expected: Option<fetch::CertificateError>,
    ) {
        let package = tiny("registry=https://packages.example/");
        let (name, registry) = (&package.id.name, &package.registry);
        let wire_error = match (wrapped, rejected) {
            (true, Some(reason)) => ureq::Error::Io(io::Error::new(
                ErrorKind::InvalidData,
                rustls::Error::InvalidCertificate(reason),
            )),
            (false, Some(reason)) => ureq::Error::Rustls(rustls::Error::InvalidCertificate(reason)),
            (_, None) => ureq::Error::Io(io::Error::from(ErrorKind::InvalidData)),
        };
        let missing =
            RegistryError::NotFound { name: name.clone(), registry: registry.url.clone() };
        let error = response_body(Err(wire_error), name, registry, missing).unwrap_err();
        if let Some(reason) = expected {
            assert_eq!(
                error,
                RegistryError::Certificate {
                    name: name.clone(),
                    registry: registry.url.clone(),
                    reason,
                }
            );
            let help = miette::Diagnostic::help(&error).unwrap().to_string();
            assert!(help.contains("system certificate store"));
        } else {
            assert!(matches!(error, RegistryError::NoAnswer { .. }));
        }
    }

    #[test]
    fn two_writers_that_read_a_missing_config_preserve_the_first_creation() {
        let project = tempfile::tempdir().unwrap();
        let path = project.path().join("sofi.toml");
        let missing = read_file(&path).unwrap();

        assert_eq!(replace_project_file(&missing, b"# first\n"), Ok(true));
        assert_eq!(
            replace_project_file(&missing, b"# second\n"),
            Err(FileError::ConfigChanged { path: path.clone() })
        );
        assert_eq!(std::fs::read(path).unwrap(), b"# first\n");
    }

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
        assert_eq!(list_package_files(dir, None, None).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            list_package_files(dir, None, Some(&[bundle.clone(), nested])).unwrap(),
            core::slice::from_ref(&bundle)
        );
        let selected = [bundle, map];
        let found: std::collections::BTreeSet<_> =
            list_package_files(dir, None, Some(&selected)).unwrap().into_iter().collect();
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
        assert_eq!(list_package_files(dir, None, Some(&selected)).unwrap(), Vec::<PathBuf>::new());
        assert_eq!(
            list_package_files(&dir.join("docs"), None, Some(&[bundle])).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn vendored_listing_includes_hidden_files_and_source_exclusions_relative_to_the_package() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("pkg@1");
        assert_eq!(list_vendored_files(&dir, temp.path()).unwrap(), Vec::<PathBuf>::new());
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/.stale"), []).unwrap();
        assert_eq!(list_vendored_files(&dir, temp.path()).unwrap(), [PathBuf::from("docs/.stale")]);
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_preserves_the_read_error_of_an_inaccessible_directory() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("private");
        std::fs::create_dir(&path).unwrap();
        chmod(&path, 0).unwrap();
        // A privileged process may still have access.
        let expected = std::fs::read_dir(&path)
            .map(|_| Vec::new())
            .map_err(|error| FileError::Read { path: path.clone(), cause: Cause::from(&error) });
        let files = list_vendored_files(temp.path(), temp.path());
        chmod(&path, 0o700).unwrap();
        assert_eq!(files, expected);
    }

    #[cfg(unix)]
    #[rstest]
    #[case::root("vendor")]
    #[case::scope("vendor/@scope")]
    #[case::package("vendor/@scope/pkg@1")]
    #[case::nested("vendor/@scope/pkg@1/sub")]
    fn vendored_listing_refuses_a_directory_link(#[case] link: &str) {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join(link);
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        let out = temp.path().join("vendor");
        assert_eq!(
            list_vendored_files(&out.join("@scope/pkg@1"), &out),
            Err(FileError::Symlink { link })
        );
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_refuses_a_dangling_link() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("bundle.min.js");
        std::os::unix::fs::symlink("missing", &link).unwrap();
        assert_eq!(list_vendored_files(temp.path(), temp.path()), Err(FileError::Symlink { link }));
    }

    #[cfg(unix)]
    #[test]
    fn vendored_listing_refuses_a_socket() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("socket");
        let _socket = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        assert_eq!(
            list_vendored_files(temp.path(), temp.path()),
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
        assert_eq!(
            replace_project_file(&read_file(&path).unwrap(), b"registry=https://h/\n"),
            Ok(true)
        );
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
        assert_eq!(replace_project_file(&read_file(&link).unwrap(), b"new"), Ok(true));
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
        let request = LintRequest {
            targets: vec![elements::LintTarget {
                manifest: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../tests/fixtures/diff-old.json"),
                types: None,
                only: Vec::new(),
                except: Vec::new(),
                rename: vec!["x-*=*".parse().unwrap()],
            }],
            pins: None,
            sources: Vec::new(),
        };
        let message =
            lint_markup(None, &request).err().ok_or("the rename was accepted").unwrap().to_string();
        assert!(
            message.ends_with(
                r#": renaming <x-button> with "x-*" = "*" gives "button", which is not a custom element name; renaming <x-old> with "x-*" = "*" gives "old", which is not a custom element name"#
            ),
            "{message}"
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

    #[cfg(unix)]
    #[rstest]
    #[case::algorithm(2)]
    #[case::digest(1)]
    #[case::manifest(0)]
    fn cli_rejects_cache_links(#[case] level: usize) {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let integrity = TINY_INTEGRITY.parse::<Integrity>().unwrap();
        let package = cache.package(&integrity);
        package.store(|dir| std::fs::write(dir.join("package.json"), "{}")).unwrap();
        assert_eq!(in_cache(Some(&cache), &integrity), InCache::Dir(package.path().into()));
        let manifest = package.path().join("package.json");
        let target = manifest.ancestors().nth(level).unwrap();
        let other = tmp.path().join("other");
        let link = other.join(target.strip_prefix(tmp.path()).unwrap());
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(target, link).unwrap();
        let linked = Cache::new(other);
        assert_eq!(in_cache(Some(&linked), &integrity), InCache::Absent);
        assert!(!linked.package(&integrity).exists());
    }

    #[test]
    fn cli_rejects_oversized_package_metadata() {
        let tmp = tempfile::NamedTempFile::new().unwrap();
        tmp.as_file().set_len(64 * 1024 * 1024 + 1).unwrap();
        assert!(matches!(read_file(tmp.path()), Err(FileError::Read { path, cause })
            if path == tmp.path() && cause == Cause::from(ErrorKind::FileTooLarge)));
    }

    #[test]
    fn a_tarball_unpacks_without_its_package_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let integrity = TINY_INTEGRITY.parse::<Integrity>().unwrap();
        let tiny = Cache::new(tmp.path()).package(&integrity);
        tiny.store(|into| unpack(TINY, into, MAX_UNPACKED, MAX_ENTRIES)).unwrap();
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
    type TarEntryFixture<'a> = (&'a str, Option<&'a Path>, &'a [u8]);

    type TarballBuilder = tar::Builder<flate2::write::GzEncoder<Vec<u8>>>;

    /// `header` for `path` as written, which `tar::Header::set_path` would
    /// refuse for a `..`: a symlink to `link` when given, else a file of `data`.
    // `mut` because tar's setters take `&mut self`.
    fn raw_header(
        mut header: tar::Header,
        (path, link, data): TarEntryFixture<'_>,
    ) -> io::Result<tar::Header> {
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
    fn append_entry(
        builder: TarballBuilder,
        raw: TarEntryFixture<'_>,
    ) -> io::Result<TarballBuilder> {
        let header = raw_header(tar::Header::new_gnu(), raw)?;
        append_header(builder, &header, raw.2)
    }

    /// `builder` with the entry of `header` and `data` appended.
    // `mut` because tar's `append` takes `&mut self`.
    fn append_header(
        mut builder: TarballBuilder,
        header: &tar::Header,
        data: &[u8],
    ) -> io::Result<TarballBuilder> {
        builder.append(header, data).map(|()| builder)
    }

    /// `header` with the permission bits `mode`.
    // `mut` because tar's setters take `&mut self`.
    fn with_mode(mut header: tar::Header, mode: u32) -> tar::Header {
        header.set_mode(mode);
        header.set_cksum();
        header
    }

    /// A `.tgz` of `entries`.
    fn tarball(entries: &[TarEntryFixture<'_>]) -> io::Result<Vec<u8>> {
        let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        entries
            .iter()
            .try_fold(tar::Builder::new(gzip), |builder, &raw| append_entry(builder, raw))?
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
            unpack_error(&package, tmp.path(), &error),
            fetch::Error::Download { source: RegistryError::Archive { .. }, .. }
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
        let bytes = append_header(tar::Builder::new(gzip), &with_mode(header, entry), b"x")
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
    fn tiny(npmrc: &str) -> fetch::Package {
        let name = "tiny".parse::<PackageName>().unwrap();
        fetch::Package {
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

    #[test]
    fn resolve_tarball_url_reuses_packument_without_network() {
        let package = tiny("registry=http://127.0.0.1:1/");
        let expected = TarballUrl::try_from("https://packages.example/tiny-1.0.0.tgz").unwrap();
        let packument_json = serde_json::json!({
            "versions": {
                "1.0.0": {
                    "dist": {
                        "tarball": expected.as_str(),
                        "integrity": TINY_INTEGRITY
                    }
                }
            }
        })
        .to_string();
        let packuments = PackumentMap::from([(
            (package.id.name.clone(), package.registry.clone()),
            Ok(packument_json.as_str().into()),
        )]);
        assert_eq!(resolve_tarball_url(&HttpPool::new(), &package, &packuments), Ok(expected));
    }

    #[test]
    fn an_advisory_uses_the_token_for_its_request_path() {
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
        let (port, head) = serve_once(response.to_owned()).unwrap();
        let package = tiny(&format!(
            "registry=http://127.0.0.1:{port}/api\n//127.0.0.1:{port}/api/:_authToken=metadata\n//127.0.0.1:{port}/api/-/npm/v1/security/:_authToken=audit\n"
        ));
        advisories(&HttpPool::new(), &package.id, &package.registry).unwrap();
        let request = head.recv().unwrap();
        assert!(request.contains("authorization: bearer audit"));
        assert!(!request.contains("bearer metadata"));
    }

    #[test]
    fn a_tarball_goes_with_the_token_of_the_key_that_prefixes_its_url() {
        // given a registry at one path and a token key at another path of the same host
        let (port, head) = serve_once(OK.to_owned()).unwrap();
        let package = tiny(&format!(
            "registry=http://127.0.0.1:{port}/api\n//127.0.0.1:{port}/projects/42/:_authToken=project\n"
        ));
        let url =
            TarballUrl::try_from(format!("http://127.0.0.1:{port}/projects/42/tiny.tgz").as_str())
                .unwrap();

        // when the tarball is downloaded
        let bytes = download_tarball(&HttpPool::new(), &package, &url).unwrap();

        // then the server got the project token
        assert_eq!(bytes, b"ok");
        assert!(head.recv().unwrap().contains("authorization: bearer project"));
    }

    #[rstest]
    #[case::direct(false, "a token was sent")]
    #[case::redirected(true, "no token was forwarded")]
    fn a_forbidden_tarball_names_the_download_host_and_its_credentials(
        #[case] redirected: bool,
        #[case] advice: &str,
    ) {
        let denied = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let (download, seen) = serve_once(denied.to_owned()).unwrap();
        let target = format!("http://127.0.0.1:{download}/tiny.tgz?signature=hidden");
        let registry = if redirected { serve_once(redirect(&target)).unwrap().0 } else { 1 };
        let package = tiny(&format!(
            "registry=http://127.0.0.1:{registry}\n//127.0.0.1:{download}/:_authToken=secret\n"
        ));
        let origin =
            if redirected { format!("http://127.0.0.1:{registry}/tiny.tgz") } else { target };
        let url = TarballUrl::try_from(origin.as_str()).unwrap();
        let error = download_tarball(&HttpPool::new(), &package, &url).unwrap_err();
        assert_eq!(error.to_string(), format!("127.0.0.1:{download} returned HTTP 403 for tiny"));
        assert!(matches!(error, RegistryError::Unauthorized { help, .. } if help.contains(advice)));
        assert_eq!(seen.recv().unwrap().contains("authorization: bearer secret"), !redirected);
    }

    #[test]
    fn a_redirect_to_another_host_does_not_carry_the_token() {
        // given a registry with a token that redirects its tarball to another server
        let (other, seen_by_other) = serve_once(OK.to_owned()).unwrap();
        let (own, seen_by_own) =
            serve_once(redirect(&format!("http://127.0.0.1:{other}/tiny.tgz"))).unwrap();
        let package = tiny(&format!(
            "registry=http://127.0.0.1:{own}\n//127.0.0.1:{own}/:_authToken=s3cret\n"
        ));
        let url =
            TarballUrl::try_from(format!("http://127.0.0.1:{own}/tiny.tgz").as_str()).unwrap();

        // when the tarball is downloaded
        let bytes = download_tarball(&HttpPool::new(), &package, &url).unwrap();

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
        #[case] messages: &[&str],
    ) {
        let error = unpack_error(&tiny(""), Path::new("/cache/tiny"), &io::Error::from(kind));
        assert_eq!(chain(&error)[..2], *messages);
    }

    #[test]
    fn fetch_rejects_a_verified_tarball_without_a_manifest() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};

        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(tmp.path());
        let bytes = tarball(&[("package/index.js", None, b"export {}")]).unwrap();
        let sri = format!("sha512-{}", STANDARD.encode(Sha512::digest(&bytes)));
        let integrity = sri.parse().unwrap();
        let registry = sofi_testkit::serve_registry(move |base, path, _| match path {
            "/tiny" => (
                "200 OK",
                serde_json::json!({"versions": {"1.0.0": {"dist": {
                    "tarball": format!("{base}/tiny.tgz"), "integrity": sri
                }}}})
                .to_string()
                .into_bytes(),
            ),
            "/tiny.tgz" => ("200 OK", bytes.clone()),
            _ => ("404 Not Found", Vec::new()),
        })
        .unwrap();
        let package = fetch::Package { integrity, ..tiny(&format!("registry={registry}")) };
        let result = fetch(&HttpPool::new(), Some(&cache), &package, &PackumentMap::new());
        assert!(
            matches!(
                result,
                Err(fetch::Error::Download { source: RegistryError::Archive { .. }, .. })
            ),
            "{result:?}"
        );
        assert_eq!(in_cache(Some(&cache), &package.integrity), InCache::Absent);
        let dir = cache.package(&package.integrity);
        assert_eq!(std::fs::read_dir(dir.path().parent().unwrap()).unwrap().count(), 0);
    }

    #[test]
    fn bytes_that_are_not_gzip_are_an_unreadable_archive() {
        // given a cache and bytes that are no gzip
        let tmp = tempfile::tempdir().unwrap();
        let package = tiny("");
        let dir = Cache::new(tmp.path()).package(&package.integrity);

        // when they are unpacked into it
        let unpacks = |into: &Path| unpack(b"not a tarball", into, MAX_UNPACKED, MAX_ENTRIES);
        let error = dir.store(unpacks).unwrap_err();

        // then the failure is the archive's, not the cache's
        assert!(matches!(
            unpack_error(&package, dir.path(), &error),
            fetch::Error::Download { source: RegistryError::Archive { .. }, .. }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn check_copy_distinguishes_unchanged_modified_mode_changes_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("src.js");
        let to = dir.path().join("dst.js");
        let large: Vec<u8> = (0..40_000_usize).map(|i| u8::try_from(i % 251).unwrap()).collect();

        std::fs::write(&from, &large).unwrap();
        chmod(&from, 0o777).unwrap();
        let pair = CopyPair { from: from.clone(), to: to.clone() };

        assert_eq!(check_copy(&pair), Ok(CopyStatus::Copy { source_mode: Some(0o777) }));

        std::fs::write(&to, &large).unwrap();
        chmod(&to, 0o755).unwrap();
        assert_eq!(check_copy(&pair), Ok(CopyStatus::Unchanged));

        let mut modified = large.clone();
        *modified.last_mut().unwrap() ^= 0xff;
        std::fs::write(&to, &modified).unwrap();
        assert_eq!(check_copy(&pair), Ok(CopyStatus::Copy { source_mode: Some(0o777) }));

        std::fs::write(&to, &large).unwrap();
        chmod(&to, 0o644).unwrap();
        assert_eq!(check_copy(&pair), Ok(CopyStatus::Copy { source_mode: Some(0o777) }));

        std::fs::remove_file(&to).unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside.js"), &to).unwrap();
        assert_eq!(check_copy(&pair), Err(FileError::Symlink { link: to.clone() }));

        let symlink_src = dir.path().join("link-src.js");
        std::os::unix::fs::symlink(&from, &symlink_src).unwrap();
        assert_eq!(
            check_copy(&CopyPair { from: symlink_src.clone(), to }),
            Err(FileError::Symlink { link: symlink_src })
        );
    }
}
