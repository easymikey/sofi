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

use crate::{
    commands::add,
    dependencies::{
        npmrc::{self, Npmrc, Tokens, token_key},
        program::{Cmd, Error, Failure, Installed, Msg, NextOf, Package, Program},
        registry::{self, Registry},
        resolve::{Packuments, Search},
        types::{PackageName, TarballUrl},
    },
};

/// The largest tarball taken from the registry.
const MAX_TARBALL: u64 = 256 * 1024 * 1024;

/// What the shell needs besides the requests: the cache to fill.
#[derive(Debug)]
pub(crate) struct Shell {
    cache: PathBuf,
}

impl Shell {
    pub(crate) fn new(cache: PathBuf) -> Self {
        Self { cache }
    }
}

/// Runs `P` to its end: prints every line it says as it comes, performs
/// every request, then prints the lines of its outcome.
pub(crate) fn run<P: Program>(
    input: P::Input,
    shell: &Shell,
    out: &mut impl io::Write,
) -> Result<P::Done, P::Error> {
    drive::<P>(P::init(input), Tokens::default(), shell, out)
}

/// Runs `P` on from `next`, asking registries with `tokens`.
fn drive<P: Program>(
    next: NextOf<P>,
    tokens: Tokens,
    shell: &Shell,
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
fn perform(shell: &Shell, tokens: &Tokens, cmd: Cmd) -> (Option<Tokens>, Msg) {
    match cmd {
        Cmd::Read(path) => (None, Msg::Read(read(&path))),
        Cmd::LoadNpmrc(dir) => match load_npmrc(&dir) {
            Ok(npmrc) => (Some(npmrc.tokens), Msg::Npmrc(Ok(npmrc.routes))),
            Err(error) => (None, Msg::Npmrc(Err(error))),
        },
        Cmd::Packument { name, registry } => {
            let token = tokens.for_url(&registry.packument(&name));
            (None, Msg::Packument(Registry::new(&registry, token).packument(&name)))
        }
        Cmd::Cached(package) => (None, Msg::Cached(cached_dir(shell, &package).is_some())),
        Cmd::Install { package, tarball } => {
            (None, Msg::Installed(installed(shell, tokens, &package, &tarball)))
        }
        Cmd::FindLock(manifest) => (None, Msg::Lock(lock_of(&manifest))),
    }
}

/// The text of the file at `path`; none when it is missing.
fn read(path: &Path) -> Result<Option<String>, Failure> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure { path: path.to_owned(), message: error.to_string() }),
    }
}

/// Where the cache keeps `package`, when it is there with its pin's integrity.
fn cached_dir(shell: &Shell, package: &Package) -> Option<PathBuf> {
    sofi_core::package_dir(&shell.cache, package.name.as_str(), &package.pin.version)
        .filter(|dir| sofi_core::is_verified(dir, &package.pin.integrity))
}

/// Puts `package` into the cache unless it is there with its pin's integrity,
/// from `tarball`, which must match that integrity whatever the registry says.
fn installed(
    shell: &Shell,
    tokens: &Tokens,
    package: &Package,
    tarball: &TarballUrl,
) -> Result<Installed, String> {
    let dir = sofi_core::package_dir(&shell.cache, package.name.as_str(), &package.pin.version)
        .ok_or("the name or version is not a plain path")?;
    if sofi_core::is_verified(&dir, &package.pin.integrity) {
        return Ok(Installed::AlreadyCached);
    }
    let bytes = download(tokens, &package.name, tarball)?;
    let integrity = verified(&bytes, &package.pin.integrity)?;
    // What is there came from another lock or an older sofi: the verified tarball replaces it.
    drop(std::fs::remove_dir_all(&dir));
    install(&bytes, &integrity, &dir).map_err(|error| error.to_string())?;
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
            Failure { path: path.to_owned(), message: error.to_string() }
        })
}

/// The `.npmrc` of the project in `dir` over the one in the home directory.
pub(crate) fn load_npmrc(dir: &Path) -> Result<Npmrc, npmrc::Error> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Npmrc::load(dir, home.as_deref(), &|variable| std::env::var(variable).ok())
}

/// The cache `explicit` names, else the default root the library reads.
pub(crate) fn cache_dir(explicit: Option<&PathBuf>) -> Result<PathBuf, Error> {
    explicit.cloned().or_else(sofi_core::cache_root).ok_or(Error::NoCache)
}

/// The nearest package-lock.json above (or in) the directory of `manifest`;
/// none when there is none.
pub(crate) fn lock_of(manifest: &Path) -> Result<Option<PathBuf>, Failure> {
    let dir = manifest.parent().unwrap_or_else(|| Path::new(""));
    let absolute =
        std::path::absolute(if dir.as_os_str().is_empty() { Path::new(".") } else { dir })
            .map_err(|error| Failure { path: dir.to_owned(), message: error.to_string() })?;
    Ok(absolute
        .ancestors()
        .map(|ancestor| ancestor.join("package-lock.json"))
        .find(|lock| lock.is_file()))
}

/// The `sha512-<base64>` digest of `bytes` when it is one of those in
/// `integrity`, else why not.
fn verified(bytes: &[u8], integrity: &str) -> Result<String, &'static str> {
    let digest = format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes)));
    let sha512: Vec<&str> =
        integrity.split_whitespace().filter(|hash| hash.starts_with("sha512-")).collect();
    // A weaker digest would weaken the check, so it is not read at all.
    if sha512.is_empty() {
        Err("only sha512 integrity is supported")
    } else if sha512.contains(&digest.as_str()) {
        Ok(digest)
    } else {
        Err("the tarball does not match its integrity hash")
    }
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

/// Unpacks `bytes`, verified against the digest `integrity`, into a sibling
/// of `dir` that records the digest, then renames it to `dir`: a package is
/// there whole with its digest, or not at all.
fn install(bytes: &[u8], integrity: &str, dir: &Path) -> io::Result<()> {
    let staging = dir.with_file_name(format!(".partial-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&staging));
    unpack(bytes, &staging)
        .and_then(|()| std::fs::write(staging.join(sofi_core::INTEGRITY_FILE), integrity))
        .and_then(|()| std::fs::rename(&staging, dir))
        .or_else(|error| {
            drop(std::fs::remove_dir_all(&staging));
            // Another `sofi fetch` may have installed it first.
            sofi_core::is_verified(dir, integrity).then_some(()).ok_or(error)
        })
}

/// A GET of the tarball at `url`, with the `.npmrc` token of its host.
fn request(tokens: &Tokens, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
    tokens
        .for_url(url)
        .iter()
        .fold(ureq::get(url), |request, token| request.header("Authorization", token.bearer()))
}

/// What a refused (401 or 403) tarball of `name` says, with the `.npmrc` line
/// to add.
fn refusal(name: &PackageName, tarball: &TarballUrl) -> String {
    let host = registry::host(tarball.as_str());
    let refused = registry::Error::Refused {
        host: host.to_owned(),
        name: name.to_string(),
        key: token_key(host),
    };
    format!("{refused}; {}", refused.help().unwrap_or_default())
}

/// What a failed request for the tarball of `name` says.
fn failure(name: &PackageName, tarball: &TarballUrl, error: &ureq::Error) -> String {
    if matches!(error, ureq::Error::StatusCode(401 | 403)) {
        refusal(name, tarball)
    } else {
        error.to_string()
    }
}

/// The tarball of `name` at `tarball`.
fn download(tokens: &Tokens, name: &PackageName, tarball: &TarballUrl) -> Result<Vec<u8>, String> {
    request(tokens, tarball.as_str())
        .config()
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .call()
        .map_err(|error| failure(name, tarball, &error))?
        .into_body()
        .with_config()
        .limit(MAX_TARBALL)
        .read_to_vec()
        .map_err(|error| error.to_string())
}

/// Runs `search` until it is done, reading each packument it needs from the
/// registry `npmrc` routes it to.
// shortcut: drives the resolver until the commands run as programs; goes
// when the shell runs their commands.
pub(crate) fn settle<T>(
    npmrc: &Npmrc,
    search: &impl Fn(&Packuments) -> Search<T>,
) -> Result<T, add::Error> {
    settle_with(npmrc, search, Packuments::default())
}

fn settle_with<T>(
    npmrc: &Npmrc,
    search: &impl Fn(&Packuments) -> Search<T>,
    known: Packuments,
) -> Result<T, add::Error> {
    match search(&known) {
        Search::Need(name) => {
            let packument = npmrc.packument(name.as_str())?;
            settle_with(npmrc, search, known.with(name, packument))
        }
        Search::Done(result) => Ok(result?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dependencies::config_file::Pin;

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
        write_file(&path, "registry=https://h/\n").map_err(|failure| failure.message)?;
        assert_eq!(std::fs::read_to_string(&path)?, "registry=https://h/\n");
        assert_eq!(std::fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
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
        let tarball = TarballUrl::parse("https://npm.acme.dev/lit/-/lit-3.3.1.tgz")?;
        assert_eq!(
            refusal(&PackageName::parse("lit")?, &tarball),
            "npm.acme.dev needs a token for lit; add this line to .npmrc: //npm.acme.dev/:_authToken=${NPM_TOKEN}"
        );
        Ok(())
    }

    fn lit(integrity: &str) -> Result<Package, String> {
        let pin = Pin { version: "3.3.1".to_owned(), integrity: integrity.to_owned() };
        Ok(Package { name: PackageName::parse("lit")?, pin })
    }

    #[test]
    fn a_tarball_matches_only_its_own_sha512_digest() {
        let tiny = Ok(TINY_INTEGRITY.to_owned());
        assert_eq!(verified(TINY, TINY_INTEGRITY), tiny);
        assert_eq!(verified(TINY, &format!("sha1-x {TINY_INTEGRITY}")), tiny);
        assert_eq!(
            verified(b"tampered", TINY_INTEGRITY),
            Err("the tarball does not match its integrity hash")
        );
        assert_eq!(verified(TINY, "sha1-x"), Err("only sha512 integrity is supported"));
    }

    #[test]
    fn a_tarball_unpacks_without_its_package_directory() -> TestResult {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("npm").join("tiny@1.0.0");
        install(TINY, TINY_INTEGRITY, &dir)?;
        assert_eq!(
            std::fs::read_to_string(dir.join("index.d.ts"))?,
            "export type Tiny = \"a\" | \"b\";\n"
        );
        assert!(dir.join("package.json").is_file());
        assert!(sofi_core::is_verified(&dir, TINY_INTEGRITY));
        // Nothing but the package is left in its parent.
        assert_eq!(std::fs::read_dir(tmp.path().join("npm"))?.count(), 1);
        Ok(())
    }

    #[test]
    fn a_cached_package_with_another_integrity_is_fetched_again() -> TestResult {
        // given lit in the cache, installed by a lock with another integrity,
        // and a tarball URL nothing listens on
        let cache = tempfile::tempdir()?;
        let shell = Shell::new(cache.path().to_owned());
        let lit = lit("sha512-real")?;
        let tarball = TarballUrl::parse("http://127.0.0.1:1/lit.tgz")?;
        let dir = cache.path().join("npm").join("lit@3.3.1");
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(sofi_core::INTEGRITY_FILE), "sha512-evil")?;
        let tokens = Tokens::default();

        // then it is downloaded again, until it holds the lock's integrity
        assert_eq!(installed(&shell, &tokens, &lit, &tarball).ok(), None);
        assert_eq!(cached_dir(&shell, &lit), None);
        std::fs::write(dir.join(sofi_core::INTEGRITY_FILE), "sha512-real")?;
        assert_eq!(installed(&shell, &tokens, &lit, &tarball), Ok(Installed::AlreadyCached));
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
