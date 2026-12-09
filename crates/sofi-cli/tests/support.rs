// shared test helpers, and a tiny npm registry: the packuments and tarballs of
// `tests/fixtures/registry` (rebuilt by `crates/sofi-cli/tests/fixtures/registry-fixtures.sh`) over HTTP
// on a free local port, with an optional required bearer token.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    ops::Deref,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::mpsc::{self, Receiver, Sender},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha512};
use sofi_core::integrity::Integrity;

pub(crate) type TestResult<T = ()> = Result<T, Box<dyn core::error::Error>>;

pub(crate) fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

pub(crate) fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

/// The integrity `sofi` records for the registry fixture tarball at `tarball`
/// (relative to `tests/fixtures/registry/tarballs`), computed from its bytes.
pub(crate) fn tarball_integrity(tarball: &str) -> io::Result<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/registry/tarballs");
    let bytes = std::fs::read(path.join(tarball))?;
    Ok(format!("sha512-{}", STANDARD.encode(Sha512::digest(bytes))))
}

/// The kit every npm test adds, as the registry fixtures name it.
pub(crate) const KIT: &str = "@acme/ui-kit";

/// The icon package remove tests add next to the kit.
pub(crate) const ICONS: &str = "@acme/icons";

/// The directory the cache of `project` keeps the package `name` in: the one
/// the integrity pinned for `name` in its sofi.toml names.
pub(crate) fn cached_dir(
    project: &Path,
    name: &str,
) -> Result<PathBuf, Box<dyn core::error::Error>> {
    let table: toml_edit::DocumentMut =
        std::fs::read_to_string(project.join("sofi.toml"))?.parse()?;
    let integrity = table
        .get("pins")
        .and_then(|pins| pins.get(name))
        .and_then(|pin| pin.get("integrity"))
        .and_then(toml_edit::Item::as_str)
        .ok_or("the package is not pinned")?;
    Ok(project.join("cache/npm").join(integrity.parse::<Integrity>()?.cache_path()))
}

pub(crate) struct MiniRegistry {
    pub(crate) url: String,
    seen: Receiver<Option<String>>,
}

impl MiniRegistry {
    /// Serves until the test process ends; with a `token`, anything else gets
    /// 401.
    pub(crate) fn start(token: Option<&str>) -> io::Result<Self> {
        Self::with_advisories(token, ADVISORIES)
    }

    pub(crate) fn with_advisories(
        token: Option<&str>,
        advisories: &'static str,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}", listener.local_addr()?);
        let (base, token) = (url.clone(), token.map(str::to_owned));
        let (sender, seen) = mpsc::channel();
        let fixture = RegistryFixture { base, token, advisories };
        std::thread::spawn(move || serve_all(&listener, &fixture, &sender));
        Ok(Self { url, seen })
    }

    /// The `Authorization` header of each request so far (`None`: it had
    /// none).
    pub(crate) fn authorizations(&self) -> Vec<Option<String>> {
        self.seen.try_iter().collect()
    }

    /// The registry's host and port, as the errors name it.
    pub(crate) fn host(&self) -> &str {
        self.url.trim_start_matches("http://")
    }

    /// `sofi add` of `specs` with this registry as the default one, with
    /// `token` as its token when there is one.
    pub(crate) fn add(&self, specs: &[&str], token: Option<&str>) -> io::Result<AddRun> {
        let npmrc = format!(
            "registry={}\n{}",
            self.url,
            token
                .map(|token| format!("//{}/:_authToken={token}\n", self.host()))
                .unwrap_or_default()
        );
        add(&npmrc, "", &[], specs)
    }
}

/// What the last `sofi add` of a run printed, and the project it ran in.
pub(crate) struct AddRun {
    pub(crate) output: Output,
    pub(crate) project: tempfile::TempDir,
}

impl Deref for AddRun {
    type Target = Output;

    fn deref(&self) -> &Output {
        &self.output
    }
}

/// `sofi add` of each of `specs` in turn in a project whose `.npmrc` says
/// `project` and a home whose `.npmrc` says `home`, with only `env` in its
/// environment and the cache in the project.
pub(crate) fn add(
    project: &str,
    home: &str,
    env: &[(&str, &str)],
    specs: &[&str],
) -> io::Result<AddRun> {
    let (project_dir, home_dir) = (tempfile::tempdir()?, tempfile::tempdir()?);
    std::fs::write(project_dir.path().join(".npmrc"), project)?;
    std::fs::write(home_dir.path().join(".npmrc"), home)?;
    let output = specs
        .iter()
        .try_fold(None, |_, spec| {
            Command::new(env!("CARGO_BIN_EXE_sofi"))
                .current_dir(project_dir.path())
                .env_clear()
                .envs(env.iter().copied())
                .env("HOME", home_dir.path())
                .args(["add", spec, "--cache"])
                .arg(project_dir.path().join("cache"))
                .output()
                .map(Some)
        })?
        .ok_or(io::ErrorKind::InvalidInput)?;
    Ok(AddRun { output, project: project_dir })
}

struct RegistryFixture {
    base: String,
    token: Option<String>,
    advisories: &'static str,
}

/// Serves every connection to `listener` until the process ends.
fn serve_all(listener: &TcpListener, fixture: &RegistryFixture, seen: &Sender<Option<String>>) {
    listener.incoming().flatten().for_each(|stream| {
        // A client that hangs up early only loses its own answer.
        drop(serve(stream, fixture, seen));
    });
}

fn serve(
    mut stream: TcpStream,
    fixture: &RegistryFixture,
    seen: &Sender<Option<String>>,
) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let head: Vec<String> =
        reader.by_ref().lines().map_while(Result::ok).take_while(|line| !line.is_empty()).collect();
    // The body of a POST is read and dropped: closing on it would reset the client.
    let length = head
        .iter()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    io::copy(&mut reader.take(length), &mut io::sink())?;
    let path = head.first().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/");
    let authorization = head
        .iter()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .map(|(_, value)| value.trim().to_owned());
    // Told before the answer, so a client that has it has been counted.
    drop(seen.send(authorization.clone()));
    let authorized = fixture
        .token
        .as_deref()
        .is_none_or(|token| authorization == Some(format!("Bearer {token}")));
    let (status, body) = answer(path, authorized, &fixture.base, fixture.advisories);
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

/// The bulk advisory endpoint of npm, served by the test registry.
const BULK: &str = "-/npm/v1/security/advisories/bulk";

/// What it says: one advisory of `lit`, whatever release is asked for.
const ADVISORIES: &str = r#"{"lit":[{"id":1,"url":"https://github.com/advisories/GHSA-lit1","title":"prototype pollution","severity":"high"}]}"#;

/// The status line and body for `path`: `/name` (a scoped name as
/// `@scope%2fname`) is a packument, `/tarballs/...` a tarball.
fn answer(path: &str, authorized: bool, base: &str, advisories: &str) -> (&'static str, Vec<u8>) {
    let raw = path.trim_start_matches('/');
    let valid_scope = !raw.starts_with('@') || !raw.contains('/');
    let file = raw.replace("%2f", "/").replace("%2F", "/");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/registry");
    let packument = || {
        std::fs::read_to_string(root.join("packuments").join(format!("{file}.json")))
            .map(|text| text.replace("{registry}", base).into_bytes())
    };
    let found = (valid_scope && !file.contains(".."))
        .then_some(())
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        .and_then(|()| {
            file.strip_prefix("tarballs/")
                .map(|_| std::fs::read(root.join(&file)))
                .unwrap_or_else(packument)
        });
    let found = Some(&file)
        .filter(|file| *file == BULK)
        .map(|_| Ok(advisories.as_bytes().to_vec()))
        .unwrap_or(found);
    authorized
        .then_some(found)
        .map(|found| found.map(|body| ("200 OK", body)).unwrap_or(("404 Not Found", Vec::new())))
        .unwrap_or(("401 Unauthorized", Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::{ADVISORIES, answer};

    #[test]
    fn scoped_packument_requires_encoded_slash() {
        assert_eq!(answer("/@acme%2fui-kit", true, "http://127.0.0.1:9", ADVISORIES).0, "200 OK");
        assert_eq!(answer("/@acme%2Fui-kit", true, "http://127.0.0.1:9", ADVISORIES).0, "200 OK");
        assert_eq!(
            answer("/@acme/ui-kit", true, "http://127.0.0.1:9", ADVISORIES).0,
            "404 Not Found"
        );
    }
}
