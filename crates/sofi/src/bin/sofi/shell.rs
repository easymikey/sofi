//! The side of the dependency commands that touches the world: files, the
//! environment, the network and the cache directory. It runs a command's
//! [`Program`], performing each request and printing what the core says.

use std::{
    ffi::{OsStr, OsString},
    io::{self, ErrorKind, Read, Write as _},
    path::{Component, Path, PathBuf},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest as _, Sha512};
use sofi_core::{Cache, PackageDir};

use crate::commands::diff;
use crate::dependencies::{
    config_file::Pin,
    init::{PromptFailure, Question},
    npmrc::{self, Routes, Tokens, token_key},
    program::{Cmd, Error, Failure, Installed, IoCause, Msg, NextOf, Package, Program, Uncompared},
    registry::{self, Packument},
    types::{Integrity, PackageName, RegistryUrl, TarballUrl},
};

/// The largest tarball taken from the registry, so one response cannot fill memory.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

/// The largest packument taken from a registry, so one response cannot fill memory.
const MAX_PACKUMENT: u64 = 64 * 1024 * 1024;

/// The abbreviated packument is enough, and far smaller; npm asks the same way.
const ACCEPT: &str = "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8";

/// What the shell needs besides the requests: the cache to fill, and who
/// answers the questions.
pub(crate) struct Shell<'a> {
    cache: Cache,
    prompt: &'a dyn Fn(&Question) -> Msg,
}

/// The prompt of the commands that ask nothing.
fn unanswered(_: &Question) -> Msg {
    Msg::Unanswered(PromptFailure::NoDefault)
}

impl<'a> Shell<'a> {
    pub(crate) fn new(cache: Cache) -> Self {
        Self { cache, prompt: &unanswered }
    }

    /// The shell that puts its questions to `prompt`.
    pub(crate) fn prompting(self, prompt: &'a dyn Fn(&Question) -> Msg) -> Self {
        Self { prompt, ..self }
    }
}

/// Runs `P` to its end: prints every line it says as it comes, performs
/// every request, then prints the lines of its outcome.
pub(crate) fn run<P: Program>(
    input: P::Input,
    shell: &Shell<'_>,
    out: &mut impl io::Write,
) -> Result<P::Done, P::Error> {
    drive::<P>(P::init(input), Tokens::default(), shell, out)
}

/// Runs `P` on from `next`, asking registries with `tokens`.
fn drive<P: Program>(
    next: NextOf<P>,
    tokens: Tokens,
    shell: &Shell<'_>,
    out: &mut impl io::Write,
) -> Result<P::Done, P::Error> {
    match next.step() {
        Ok((model, say, cmd)) => {
            print(out, &say);
            let (loaded, msg) = perform(shell, &tokens, cmd);
            drive::<P>(P::update(model, msg), loaded.unwrap_or(tokens), shell, out)
        }
        Err(done) => {
            let outcome = done?;
            outcome
                .writes
                .iter()
                .try_for_each(|write| write_file(&write.path, &write.text))
                .map_err(P::Error::from)?;
            print(out, &outcome.say);
            Ok(outcome.done)
        }
    }
}

fn print(out: &mut impl io::Write, lines: &[String]) {
    // A closed stream only loses the notes, not the run.
    drop(lines.iter().try_for_each(|line| writeln!(out, "{line}")));
}

/// One request: its answer, and the tokens to keep from now on when it
/// loaded new ones.
fn perform(shell: &Shell<'_>, tokens: &Tokens, cmd: Cmd) -> (Option<Tokens>, Msg) {
    match cmd {
        Cmd::Ask(question) => (None, (shell.prompt)(&question)),
        Cmd::Read(path) => (None, Msg::Read(read(&path))),
        Cmd::LoadNpmrc(dir) => match load_npmrc(&dir) {
            Ok((routes, loaded)) => (Some(loaded), Msg::Npmrc(Ok(routes))),
            Err(error) => (None, Msg::Npmrc(Err(error))),
        },
        Cmd::Packument { name, registry } => {
            (None, Msg::Packument(packument(tokens, &registry, &name)))
        }
        Cmd::Cached(package) => (None, Msg::Cached(cached_dir(shell, &package).is_some())),
        Cmd::ReadPackageJson(package) => (
            None,
            Msg::Read(
                cached_dir(shell, &package)
                    .map_or(Ok(None), |dir| read(&dir.path().join("package.json"))),
            ),
        ),
        Cmd::Install { package, tarball } => {
            (None, Msg::Installed(installed(shell, tokens, &package, &tarball)))
        }
        Cmd::FindLock(manifest) => (None, Msg::Lock(lock_of(&manifest))),
        Cmd::CompareElements { name, old, new } => {
            (None, Msg::Compared(compared(shell, &name, &old, &new)))
        }
    }
}

/// The lines `sofi diff` prints from the cached `name` at `old` to `new`, or
/// why they could not be compared.
fn compared(
    shell: &Shell<'_>,
    name: &PackageName,
    old: &Pin,
    new: &Pin,
) -> Result<Vec<String>, Vec<Uncompared>> {
    let before = manifest(&shell.cache, name, old).map_err(|why| vec![why])?;
    let after = manifest(&shell.cache, name, new).map_err(|why| vec![why])?;
    diff::changed_elements(&before, &after, &shell.cache)
        .map(|changes| changes.iter().map(diff::change_text).collect())
        .map_err(|errors| errors.into_iter().map(Uncompared::Elements).collect())
}

/// The custom-elements.json of the cached package `name` at `pin`, read only
/// when the cache holds it with the pin's integrity.
fn manifest(
    cache: &Cache,
    name: &PackageName,
    Pin { version, integrity }: &Pin,
) -> Result<PathBuf, Uncompared> {
    let (name, version) = (name.clone(), version.clone());
    let library = cache
        .package(name.as_str(), &version.to_string())
        .filter(|library| library.verified(integrity.as_str()))
        .ok_or_else(|| Uncompared::NotCached { name: name.clone(), version: version.clone() })?;
    let text = std::fs::read_to_string(library.path().join("package.json")).map_err(|source| {
        Uncompared::PackageJson { name: name.clone(), version: version.clone(), source }
    })?;
    crate::dependencies::package_field(Some(&text), &["customElements"])
        .and_then(|field| sofi_core::package_file(library.path(), &field))
        .ok_or(Uncompared::NoCustomElements { name, version })
}

/// The text of the file at `path`; none when it is missing.
fn read(path: &Path) -> Result<Option<String>, Failure> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::Read { path: path.to_owned(), cause: IoCause(error.kind()) }),
    }
}

/// Where the cache keeps `package`, when it is there with its pin's integrity.
fn cached_dir(shell: &Shell<'_>, package: &Package) -> Option<PackageDir> {
    let version = package.pin.version.to_string();
    shell
        .cache
        .package(package.name.as_str(), &version)
        .filter(|dir| dir.verified(package.pin.integrity.as_str()))
}

/// Puts `package` into the cache unless it is there with its pin's integrity,
/// from `tarball`, which must match that integrity whatever the registry says.
fn installed(
    shell: &Shell<'_>,
    tokens: &Tokens,
    package: &Package,
    tarball: &TarballUrl,
) -> Result<Installed, registry::Error> {
    let dir = shell
        .cache
        .package(package.name.as_str(), &package.pin.version.to_string())
        .ok_or(registry::Error::Uncacheable)?;
    if dir.verified(package.pin.integrity.as_str()) {
        return Ok(Installed::AlreadyCached);
    }
    let bytes = download(tokens, &package.name, tarball)?;
    let integrity = verified(&bytes, &package.pin.integrity)?;
    dir.install(&integrity, |into| unpack(&bytes, into))
        .map_err(|error| registry::Error::Unpack { cause: IoCause(error.kind()) })?;
    Ok(Installed::Downloaded)
}

/// Writes `text` to `path` through a temporary file beside it and a rename,
/// so an interrupted write leaves the old file whole; its permissions stay.
pub(crate) fn write_file(path: &Path, text: &str) -> Result<(), Failure> {
    // A symlinked file keeps its link: the file it points at is replaced.
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let temporary =
        PathBuf::from([target.as_os_str(), OsStr::new(".tmp")].into_iter().collect::<OsString>());
    let permissions = std::fs::metadata(&target).ok().map(|old| old.permissions());
    std::fs::File::create(&temporary)
        .and_then(|file| {
            // Set before the text goes in, so a token in `.npmrc` is never readable by others.
            permissions.map_or(Ok(()), |permissions| file.set_permissions(permissions))?;
            (&file).write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, &target))
        .map_err(|error| {
            drop(std::fs::remove_file(&temporary));
            Failure::Write { path: path.to_owned(), cause: IoCause(error.kind()) }
        })
}

/// The text of the `.npmrc` in `dir`; a missing file is an empty one.
fn npmrc_text(dir: &Path) -> Result<String, npmrc::Error> {
    let path = dir.join(".npmrc");
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(npmrc::Error::Unreadable { path, cause: IoCause(error.kind()) }),
    }
}

/// The routes and tokens of the `.npmrc` of the project in `dir` over those
/// of the one in the home directory.
fn load_npmrc(dir: &Path) -> Result<(Routes, Tokens), npmrc::Error> {
    let home_text = std::env::var_os("HOME")
        .map(|home| npmrc_text(Path::new(&home)))
        .transpose()?
        .unwrap_or_default();
    npmrc::parse(&home_text, &npmrc_text(dir)?, &|variable| std::env::var(variable).ok())
}

/// The packument of `name` asked of `registry`, with the token its URL gets.
fn packument(
    tokens: &Tokens,
    registry: &RegistryUrl,
    name: &PackageName,
) -> Result<Packument, registry::Error> {
    let url = registry.packument(name);
    let request = tokens
        .for_url(&url)
        .iter()
        .fold(ureq::get(&url).header("Accept", ACCEPT), |request, token| {
            request.header("Authorization", token.bearer())
        });
    let response = request
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .call()
        .map_err(|error| no_answer(registry.host(), error))?;
    let status = response.status().as_u16();
    let body = response
        .into_body()
        .with_config()
        .limit(MAX_PACKUMENT)
        .read_to_vec()
        .map_err(|error| no_answer(registry.host(), error));
    registry::answer(registry, name, status, body)
}

/// The cache `explicit` names, else the default root the library reads.
pub(crate) fn cache_dir(explicit: Option<&PathBuf>) -> Result<Cache, Error> {
    explicit.map(Cache::new).or_else(Cache::user).ok_or(Error::NoCache)
}

/// The nearest package-lock.json above (or in) the directory of `manifest`;
/// none when there is none.
pub(crate) fn lock_of(manifest: &Path) -> Result<Option<PathBuf>, Failure> {
    let dir = manifest.parent().unwrap_or_else(|| Path::new(""));
    let absolute =
        std::path::absolute(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })
            .map_err(|error| Failure::Locate {
                path: dir.to_owned(),
                cause: IoCause(error.kind()),
            })?;
    Ok(absolute
        .ancestors()
        .map(|ancestor| ancestor.join("package-lock.json"))
        .find(|lock| lock.is_file()))
}

/// The `sha512-<base64>` digest of `bytes` when it is one of those in
/// `integrity`; a weaker digest there is never compared.
fn verified(bytes: &[u8], integrity: &Integrity) -> Result<String, registry::Error> {
    let digest = format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes)));
    integrity
        .as_str()
        .split_whitespace()
        .any(|hash| hash == digest)
        .then_some(digest)
        .ok_or(registry::Error::Mismatch)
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
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| entry.unpack(&target).map(drop))
    } else {
        Ok(())
    }
}

/// A GET of the tarball at `url`, with the `.npmrc` token of its host.
fn request(tokens: &Tokens, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    tokens
        .for_url(url)
        .iter()
        .fold(ureq::get(url), |request, token| request.header("Authorization", token.bearer()))
}

/// Why a request got no answer, in ureq's words.
#[derive(Debug, thiserror::Error)]
#[error(transparent)]
pub(crate) struct Unanswered(Box<ureq::Error>);

/// The error of a request to `host` that `source` ended before any status
/// came.
fn no_answer(host: &str, source: ureq::Error) -> registry::Error {
    let host = host.to_owned();
    if matches!(source, ureq::Error::Timeout(_)) {
        registry::Error::Timeout { host }
    } else {
        registry::Error::Transport { host, source: Unanswered(Box::new(source)) }
    }
}

/// The tarball of `name` at `tarball`.
fn download(
    tokens: &Tokens,
    name: &PackageName,
    tarball: &TarballUrl,
) -> Result<Vec<u8>, registry::Error> {
    let host = registry::host(tarball.as_str());
    let response = request(tokens, tarball.as_str())
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .call()
        .map_err(|error| no_answer(host, error))?;
    let status = response.status().as_u16();
    tarball_in(name, host, status, || {
        response.into_body().with_config().limit(MAX_TARBALL).read_to_vec()
    })
}

/// The tarball of `name` in the answer of `host`: its HTTP `status` and its
/// `body`, read only on success; a 401 or 403 names the `.npmrc` token line.
fn tarball_in(
    name: &PackageName,
    host: &str,
    status: u16,
    body: impl FnOnce() -> Result<Vec<u8>, ureq::Error>,
) -> Result<Vec<u8>, registry::Error> {
    match status {
        200..=299 => body().map_err(|error| no_answer(host, error)),
        401 | 403 => Err(registry::Error::Refused {
            host: host.to_owned(),
            name: name.clone(),
            key: token_key(host),
        }),
        status => Err(registry::Error::Status { host: host.to_owned(), status }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dependencies::types::Version;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A package tarball whose `integrity` is the sha512 of its bytes.
    const TINY: &[u8] = include_bytes!("../../../tests/fixtures/tiny-1.0.0.tgz");
    const TINY_INTEGRITY: &str = "sha512-7ThNhg4gUCTAuGM7jg15U0fXNM8vaueI+ubaBtyoPbImJEEXborKjBM0skz1LLPeDia5py+conHqJf0m++lgZQ==";

    #[cfg(unix)]
    #[test]
    fn a_rewrite_replaces_the_file_whole_and_keeps_its_permissions() -> TestResult {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join(".npmrc");
        std::fs::write(&path, "//h/:_authToken=secret\n")?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        write_file(&path, "registry=https://h/\n")?;
        assert_eq!(std::fs::read_to_string(&path)?, "registry=https://h/\n");
        assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    /// `error` and each error of its `source()` chain, as the user reads them.
    fn chain(error: &dyn std::error::Error) -> Vec<String> {
        std::iter::successors(Some(error), |error| error.source())
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn a_file_that_cannot_be_read_names_its_path_then_the_kind_alone() -> TestResult {
        let dir = tempfile::tempdir()?;
        let error = Error::from(read(dir.path()).err().ok_or("a directory was read")?);
        assert_eq!(
            chain(&error),
            [format!("cannot read {}", dir.path().display()), "is a directory".to_owned()]
        );
        Ok(())
    }

    #[test]
    fn a_package_json_that_cannot_be_read_keeps_one_line() -> TestResult {
        let dir = tempfile::tempdir()?;
        let problem =
            crate::dependencies::add::package_json_text(read(dir.path()), dir.path().to_owned())
                .err()
                .ok_or("a directory was read")?;
        assert_eq!(
            chain(&problem),
            [format!("cannot read {}", dir.path().display()), "is a directory".to_owned()]
        );
        Ok(())
    }

    #[test]
    fn an_npmrc_that_cannot_be_read_names_its_path_then_the_kind_alone() -> TestResult {
        let dir = tempfile::tempdir()?;
        std::fs::create_dir(dir.path().join(".npmrc"))?;
        let error = npmrc_text(dir.path()).err().ok_or("a directory was read")?;
        assert_eq!(
            chain(&error),
            [
                format!("cannot read {}", dir.path().join(".npmrc").display()),
                "is a directory".to_owned()
            ]
        );
        Ok(())
    }

    fn tokens_of(npmrc: &str) -> Result<Tokens, npmrc::Error> {
        npmrc::parse("", npmrc, &|_| None).map(|(_, tokens)| tokens)
    }

    /// The `Authorization` header a tarball request at `url` carries.
    fn authorization(tokens: &Tokens, url: &str) -> Option<String> {
        request(tokens, url)
            .headers_ref()
            .and_then(|headers| headers.get("Authorization"))
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    }

    #[test]
    fn a_tarball_on_a_private_registry_is_fetched_with_its_npmrc_token() -> TestResult {
        let tokens = tokens_of("//npm.acme.dev/:_authToken=s3cret\n")?;
        assert_eq!(
            authorization(&tokens, "https://npm.acme.dev/lit/-/lit-3.3.1.tgz"),
            Some("Bearer s3cret".to_owned())
        );
        assert_eq!(authorization(&tokens, "https://registry.npmjs.org/lit/-/lit-3.3.1.tgz"), None);
        Ok(())
    }

    #[test]
    fn a_refused_tarball_says_which_npmrc_line_is_missing() -> TestResult {
        let refused =
            tarball_in(&PackageName::try_from("lit")?, "npm.acme.dev", 403, || Ok(Vec::new()))
                .err()
                .ok_or("no error")?;
        assert_eq!(
            lines(&refused),
            [
                "error: the registry npm.acme.dev refused to send lit without a token",
                "  help: add the line //npm.acme.dev/:_authToken=${NPM_TOKEN} to .npmrc",
            ]
        );
        Ok(())
    }

    fn lit(integrity: &str) -> Result<Package, Box<dyn std::error::Error>> {
        let pin =
            Pin { version: Version::parse("3.3.1")?, integrity: Integrity::try_from(integrity)? };
        Ok(Package { name: PackageName::try_from("lit")?, pin })
    }

    fn lines(error: &registry::Error) -> Vec<String> {
        crate::render::render(error, crate::commands::generate::report::Format::Text)
    }

    #[test]
    fn a_request_without_an_answer_says_why() {
        let reset = ureq::Error::Io(io::Error::from(ErrorKind::ConnectionReset));
        assert_eq!(
            lines(&no_answer("registry.npmjs.org", reset)),
            [
                "error: the request to registry.npmjs.org failed",
                "  cause: io: connection reset",
                "  help: check the network and run again",
            ]
        );
        let timeout = ureq::Error::Timeout(ureq::Timeout::Global);
        assert_eq!(
            lines(&no_answer("npm.acme.dev", timeout)),
            [
                "error: the registry npm.acme.dev did not answer in time",
                "  help: check the network and run again",
            ]
        );
    }

    #[test]
    fn a_tarball_matches_only_its_own_sha512_digest() -> TestResult {
        let text =
            |result: Result<String, registry::Error>| result.map_err(|error| error.to_string());
        let tiny = Ok(TINY_INTEGRITY.to_owned());
        let integrity = Integrity::try_from(TINY_INTEGRITY)?;
        assert_eq!(text(verified(TINY, &integrity)), tiny);
        assert_eq!(
            text(verified(TINY, &Integrity::try_from(format!("sha1-x {TINY_INTEGRITY}"))?)),
            tiny
        );
        assert_eq!(
            text(verified(b"tampered", &integrity)),
            Err("the tarball does not match its pinned integrity".to_owned())
        );
        Ok(())
    }

    #[test]
    fn a_tarball_unpacks_without_its_package_directory() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let tiny = Cache::new(tmp.path()).package("tiny", "1.0.0").ok_or("not a plain name")?;
        tiny.install(TINY_INTEGRITY, |into| unpack(TINY, into))?;
        let dir = tiny.path();
        assert_eq!(
            std::fs::read_to_string(dir.join("index.d.ts"))?,
            "export type Tiny = \"a\" | \"b\";\n"
        );
        assert!(dir.join("package.json").is_file());
        assert!(tiny.verified(TINY_INTEGRITY));
        // Nothing but the package is left in its parent.
        assert_eq!(std::fs::read_dir(tmp.path().join("npm"))?.count(), 1);
        Ok(())
    }

    #[test]
    fn a_cached_package_with_another_integrity_is_fetched_again() -> TestResult {
        // given lit in the cache, installed by a lock with another integrity,
        // and a tarball URL nothing listens on
        let cache = tempfile::tempdir()?;
        let shell = Shell::new(Cache::new(cache.path()));
        let lit = lit("sha512-real")?;
        let tarball = TarballUrl::try_from("http://127.0.0.1:1/lit.tgz")?;
        let dir = shell.cache.package("lit", "3.3.1").ok_or("not a plain name")?;
        dir.install("sha512-evil", |_| Ok(()))?;
        let tokens = Tokens::default();

        // then it is downloaded again, until it holds the lock's integrity
        assert_eq!(installed(&shell, &tokens, &lit, &tarball).ok(), None);
        assert_eq!(cached_dir(&shell, &lit), None);
        dir.install("sha512-real", |_| Ok(()))?;
        assert_eq!(installed(&shell, &tokens, &lit, &tarball).ok(), Some(Installed::AlreadyCached));
        assert_eq!(cached_dir(&shell, &lit), Some(dir));
        Ok(())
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
        header.set_entry_type(link.map_or(tar::EntryType::Regular, |_| tar::EntryType::Symlink));
        link.map_or(Ok(()), |target| header.set_link_name(target))?;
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
    fn no_tarball_entry_lands_outside_the_package() -> TestResult {
        // given a tarball that climbs out with `..` and through a symlink
        let tmp = tempfile::tempdir()?;
        let outside = tmp.path().join("outside");
        std::fs::create_dir(&outside)?;
        let into = tmp.path().join("npm").join("evil@1.0.0");
        let bytes = tarball(&[
            ("package/../../x.js", None, b"evil"),
            ("package/link", Some(&outside), b""),
            ("package/link/passwd", None, b"evil"),
            ("package/ok.js", None, b"fine"),
        ])?;

        // when it is unpacked
        unpack(&bytes, &into)?;

        // then only the plain file lands, and only inside the package
        assert!(!tmp.path().join("x.js").exists());
        assert_eq!(std::fs::read_dir(&outside)?.count(), 0);
        assert!(!std::fs::symlink_metadata(into.join("link"))?.file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(into.join("ok.js"))?, "fine");
        Ok(())
    }
}
