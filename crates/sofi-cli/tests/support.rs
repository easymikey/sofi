// shared test helpers, and a tiny npm registry: the packuments and tarballs of
// `tests/fixtures/registry` (rebuilt with `SOFI_BLESS=1 cargo test -p sofi-cli --test it
// support::tests::regenerate_registry_fixtures`) over HTTP on a free local port, with an optional
// required bearer token.

use std::{
    io,
    ops::Deref,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::mpsc::{self, Receiver},
};

use data_encoding::BASE64;
use graviola::hashing::{Hash as _, Sha512};
use sofi_core::{integrity::Integrity, pin::Lockfile};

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
    Ok(format!("sha512-{}", BASE64.encode(Sha512::hash(&bytes).as_ref())))
}

/// The kit every npm test adds, as the registry fixtures name it.
pub(crate) const KIT: &str = "@acme/ui-kit";

/// Locates a package in the project cache using the integrity recorded in `sofi.lock`.
pub(crate) fn cached_dir(project: &Path, name: &str) -> TestResult<PathBuf> {
    let lock: Lockfile = toml::from_str(&std::fs::read_to_string(project.join("sofi.lock"))?)?;
    let pin = lock.pins.get(name).ok_or("the package is not pinned")?;
    Ok(project.join("cache/sofi/npm").join(pin.integrity.cache_path()))
}

struct RegistryRequest {
    path: String,
    authorization: Option<String>,
}

pub(crate) struct MiniRegistry {
    pub(crate) url: String,
    seen: Receiver<RegistryRequest>,
}

impl MiniRegistry {
    /// Serves until the test process ends; with a `token`, anything else gets
    /// 401.
    pub(crate) fn start(token: Option<&str>) -> io::Result<Self> {
        let (sender, seen) = mpsc::channel();
        let url = serve_registry(token.map(str::to_owned), sender)?;
        Ok(Self { url, seen })
    }

    /// Drains the recorded requests and returns their authorization headers.
    pub(crate) fn authorizations(&self) -> Vec<Option<String>> {
        self.seen.try_iter().map(|request| request.authorization).collect()
    }

    /// Drains the recorded requests and returns their paths.
    pub(crate) fn request_paths(&self) -> Vec<String> {
        self.seen.try_iter().map(|request| request.path).collect()
    }

    /// The registry's host and port.
    pub(crate) fn host(&self) -> &str {
        self.url.trim_start_matches("http://")
    }

    /// `sofi add` of `specs` with this registry as the default one, with
    /// `token` as `SOFI_REGISTRY_TOKEN` when there is one.
    pub(crate) fn add(&self, specs: &[&str], token: Option<&str>) -> io::Result<AddRun> {
        let config = format!("registry = {:?}\n", self.url);
        let env = token.map(|token| ("SOFI_REGISTRY_TOKEN", token));
        let vars: Vec<_> = env.into_iter().collect();
        add(&config, &vars, specs)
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

/// `sofi add` of each of `specs` in turn in a project whose `sofi.toml` says
/// `config` (absent when empty), with only `env` in its environment and the
/// cache in the project.
pub(crate) fn add(config: &str, env: &[(&str, &str)], specs: &[&str]) -> io::Result<AddRun> {
    let (project_dir, home_dir) = (tempfile::tempdir()?, tempfile::tempdir()?);
    if !config.is_empty() {
        std::fs::write(project_dir.path().join("sofi.toml"), config)?;
    }
    let output = specs
        .iter()
        .try_fold(None, |_, spec| {
            Command::new(env!("CARGO_BIN_EXE_sofi"))
                .current_dir(project_dir.path())
                .env_clear()
                .envs(env.iter().copied())
                .env("HOME", home_dir.path())
                .env("XDG_CACHE_HOME", project_dir.path().join("cache"))
                .args(["add", spec])
                .output()
                .map(Some)
        })?
        .ok_or(io::ErrorKind::InvalidInput)?;
    Ok(AddRun { output, project: project_dir })
}

fn serve_registry(
    token: Option<String>,
    sender: mpsc::Sender<RegistryRequest>,
) -> io::Result<String> {
    sofi_test_common::serve_registry(move |base, path, authorization| {
        // Record before replying, so a client that has its answer has been counted.
        drop(sender.send(RegistryRequest {
            path: path.to_owned(),
            authorization: authorization.map(str::to_owned),
        }));
        let bearer = authorization.and_then(|value| value.strip_prefix("Bearer "));
        let authorized = token.as_deref().is_none_or(|token| bearer == Some(token));
        answer(path, authorized, base)
    })
}

/// The status line and body for `path`: `/name` (a scoped name as
/// `@scope%2fname`) is a packument, `/tarballs/...` a tarball.
pub(crate) fn answer(path: &str, authorized: bool, base: &str) -> (&'static str, Vec<u8>) {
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
    authorized
        .then_some(found)
        .map(|found| found.map(|body| ("200 OK", body)).unwrap_or(("404 Not Found", Vec::new())))
        .unwrap_or(("401 Unauthorized", Vec::new()))
}

struct PackageSpec<'a> {
    name: &'a str,
    latest: &'a str,
    releases: &'a [(&'a str, &'a [(&'a str, &'a str)])],
    legacy_alias: Option<&'a str>,
}

const REGISTRY_PACKAGES: &[PackageSpec<'static>] = &[
    PackageSpec {
        name: "lit",
        latest: "3.3.1",
        releases: &[("2.8.0", &[]), ("3.0.0", &[]), ("3.1.0", &[]), ("3.3.1", &[])],
        legacy_alias: Some("v3.0.0"),
    },
    PackageSpec {
        name: "@acme/icons",
        latest: "1.2.0",
        releases: &[("1.0.0", &[]), ("1.2.0", &[]), ("2.0.0", &[])],
        legacy_alias: None,
    },
    PackageSpec {
        name: "@acme/ui-kit",
        latest: "1.1.0",
        releases: &[
            ("1.0.0", &[("@acme/icons", "^1.0.0"), ("lit", "^3.0.0")]),
            ("1.1.0", &[("@acme/icons", "^1.0.0"), ("lit", "^3.1.0")]),
        ],
        legacy_alias: None,
    },
    PackageSpec {
        name: "@acme/legacy",
        latest: "1.0.0",
        releases: &[("1.0.0", &[("lit", "^2.0.0")])],
        legacy_alias: None,
    },
    PackageSpec {
        name: "@types/acme-tiny",
        latest: "1.0.0",
        releases: &[("1.0.0", &[])],
        legacy_alias: None,
    },
];

fn deps_value(deps: &[(&str, &str)]) -> serde_json::Value {
    let map: serde_json::Map<String, serde_json::Value> = deps
        .iter()
        .map(|(pkg, range)| ((*pkg).to_owned(), serde_json::Value::String((*range).to_owned())))
        .collect();
    serde_json::Value::Object(map)
}

fn ui_kit_field(
    key: &str,
    value: &serde_json::Value,
    name: &str,
    version_and_deps: (&str, &[(&str, &str)]),
) -> serde_json::Value {
    match key {
        "name" => serde_json::Value::String(name.to_owned()),
        "version" => serde_json::Value::String(version_and_deps.0.to_owned()),
        "dependencies" => deps_value(version_and_deps.1),
        _ => value.clone(),
    }
}

fn ui_kit_package_json(
    repo: &Path,
    name: &str,
    version: &str,
    deps: &[(&str, &str)],
) -> io::Result<Vec<u8>> {
    let raw = std::fs::read_to_string(repo.join("tests/fixtures/ui-kit/package.json"))?;
    let value: serde_json::Value = serde_json::from_str(&raw).map_err(io::Error::other)?;
    let object = value.as_object().ok_or_else(|| io::Error::other("expected JSON object"))?;
    let updated: serde_json::Map<String, serde_json::Value> = object
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "private" | "devDependencies"))
        .map(|(key, val)| (key.clone(), ui_kit_field(key, val, name, (version, deps))))
        .collect();
    let json = serde_json::to_string_pretty(&serde_json::Value::Object(updated))
        .map_err(io::Error::other)?;
    Ok(format!("{json}\n").into_bytes())
}

fn collect_dist_entry(root: &Path, path: &Path, name: &str) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    if sofi_test_common::fixture::is_dir(path)? {
        return collect_dist_files(root, path, name);
    }
    let rel = Path::new("dist").join(path.strip_prefix(root).map_err(io::Error::other)?);
    let text = std::fs::read_to_string(path)?.replace("@sofi-fixtures/ui-kit", name);
    Ok(vec![(rel, text.into_bytes())])
}

fn collect_dist_files(root: &Path, dir: &Path, name: &str) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    sofi_test_common::fixture::entries(dir)?.into_iter().try_fold(Vec::new(), |acc, path| {
        let items = collect_dist_entry(root, &path, name)?;
        Ok(acc.into_iter().chain(items).collect())
    })
}

fn package_files(
    repo: &Path,
    name: &str,
    version: &str,
    deps: &[(&str, &str)],
) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
    if name == "@acme/ui-kit" {
        let pkg_json = ui_kit_package_json(repo, name, version, deps)?;
        let dist = repo.join("tests/fixtures/ui-kit/dist");
        let files = collect_dist_files(&dist, &dist, name)?;
        return Ok(std::iter::once((PathBuf::from("package.json"), pkg_json))
            .chain(files)
            .collect());
    }
    let (entry_key, entry_file, body) = if name.starts_with("@types/") {
        ("types", "index.d.ts", "export declare const tiny: number;\n")
    } else {
        ("main", "index.js", "export {};\n")
    };
    let pkg_json = serde_json::json!({
        "name": name,
        "version": version,
        entry_key: entry_file,
        "dependencies": deps_value(deps),
    });
    let json = serde_json::to_string_pretty(&pkg_json).map_err(io::Error::other)?;
    Ok(vec![
        (PathBuf::from("package.json"), format!("{json}\n").into_bytes()),
        (PathBuf::from(entry_file), body.as_bytes().to_vec()),
    ])
}

fn build_tgz(files: &[(PathBuf, Vec<u8>)]) -> io::Result<Vec<u8>> {
    let encoder = flate2::GzBuilder::new().mtime(0).write(Vec::new(), flate2::Compression::best());
    let mut archive = tar::Builder::new(encoder);
    for (rel, bytes) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(bytes.len()).map_err(io::Error::other)?);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(946_684_800);
        header.set_cksum();
        archive.append_data(&mut header, Path::new("package").join(rel), bytes.as_slice())?;
    }
    archive.into_inner()?.finish()
}

fn write_release(
    out: &Path,
    repo: &Path,
    name: &str,
    version_and_deps: (&str, &[(&str, &str)]),
) -> io::Result<(String, serde_json::Value)> {
    let (version, deps) = version_and_deps;
    let base = name.rsplit('/').next().unwrap_or(name);
    let files = package_files(repo, name, version, deps)?;
    let tgz = build_tgz(&files)?;
    let integrity = format!("sha512-{}", BASE64.encode(Sha512::hash(&tgz).as_ref()));
    let tgz_dir = out.join("tarballs").join(name);
    std::fs::create_dir_all(&tgz_dir)?;
    std::fs::write(tgz_dir.join(format!("{base}-{version}.tgz")), &tgz)?;
    let entry = serde_json::json!({
        "name": name,
        "version": version,
        "dependencies": deps_value(deps),
        "dist": {
            "tarball": format!("{{registry}}/tarballs/{name}/{base}-{version}.tgz"),
            "integrity": integrity,
        },
    });
    Ok((version.to_owned(), entry))
}

fn write_packument(out: &Path, repo: &Path, spec: &PackageSpec<'_>) -> io::Result<()> {
    let releases = spec
        .releases
        .iter()
        .map(|release| write_release(out, repo, spec.name, *release))
        .collect::<io::Result<Vec<_>>>()?;
    let legacy = spec.legacy_alias.into_iter().map(|alias| {
        let entry = serde_json::json!({
            "dist": {
                "tarball": "{registry}/unused",
                "shasum": "0000000000000000000000000000000000000000",
            },
        });
        (alias.to_owned(), entry)
    });
    let versions: serde_json::Map<String, serde_json::Value> =
        releases.into_iter().chain(legacy).collect();
    let packument = serde_json::json!({
        "name": spec.name,
        "dist-tags": { "latest": spec.latest },
        "versions": serde_json::Value::Object(versions),
    });
    let path = out.join("packuments").join(format!("{}.json", spec.name));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&packument).map_err(io::Error::other)?;
    std::fs::write(path, format!("{json}\n"))
}

pub(crate) fn generate_registry_fixtures(out: &Path) -> io::Result<()> {
    if out.exists() {
        std::fs::remove_dir_all(out)?;
    }
    std::fs::create_dir_all(out)?;
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for spec in REGISTRY_PACKAGES {
        write_packument(out, &repo, spec)?;
    }
    Ok(())
}

fn verify_release_fixture(out: &Path, packument: &serde_json::Value, version: &str) -> TestResult {
    let dist = packument
        .get("versions")
        .and_then(|versions| versions.get(version))
        .and_then(|entry| entry.get("dist"))
        .ok_or("missing version dist")?;
    let tarball_url =
        dist.get("tarball").and_then(serde_json::Value::as_str).ok_or("missing tarball URL")?;
    let rel = tarball_url.strip_prefix("{registry}/").ok_or("unexpected tarball URL")?;
    let bytes = std::fs::read(out.join(rel))?;
    let expected = format!("sha512-{}", BASE64.encode(Sha512::hash(&bytes).as_ref()));
    let actual = dist.get("integrity").and_then(serde_json::Value::as_str);
    (actual == Some(expected.as_str())).then_some(()).ok_or("integrity mismatch")?;
    Ok(())
}

fn verify_package_fixture(out: &Path, spec: &PackageSpec<'_>) -> TestResult {
    let packument_path = out.join("packuments").join(format!("{}.json", spec.name));
    let packument: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(packument_path)?)?;
    let latest = packument
        .get("dist-tags")
        .and_then(|tags| tags.get("latest"))
        .and_then(serde_json::Value::as_str);
    (latest == Some(spec.latest)).then_some(()).ok_or("latest dist-tag mismatch")?;
    for (version, _) in spec.releases {
        verify_release_fixture(out, &packument, version)?;
    }
    Ok(())
}

fn verify_generated_fixtures(out: &Path) -> TestResult {
    for spec in REGISTRY_PACKAGES {
        verify_package_fixture(out, spec)?;
    }
    Ok(())
}

fn run_fixture_regeneration_test() -> TestResult {
    let temp = tempfile::tempdir()?;
    let out = if std::env::var_os("SOFI_BLESS").is_some() {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/registry")
    } else {
        temp.path().to_path_buf()
    };
    generate_registry_fixtures(&out)?;
    verify_generated_fixtures(&out)
}

pub(crate) fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures").join(name)
}

pub(crate) fn copy_dir_all(src: &Path, dst: &Path) -> TestResult {
    std::fs::create_dir_all(dst)?;
    std::fs::read_dir(src)?.try_for_each(|entry| copy_entry(dst, &entry?))
}

fn copy_entry(dst: &Path, entry: &std::fs::DirEntry) -> TestResult {
    let target = dst.join(entry.file_name());
    if entry.file_type()?.is_dir() {
        return copy_dir_all(&entry.path(), &target);
    }
    let _: u64 = std::fs::copy(entry.path(), &target)?;
    Ok(())
}

pub(crate) fn setup_cached_lit(project: &Path) -> TestResult<String> {
    let integrity = tarball_integrity("lit/lit-3.3.1.tgz")?.parse::<Integrity>()?;
    let pkg = project.join("cache/sofi/npm").join(integrity.cache_path());
    std::fs::create_dir_all(&pkg)?;
    std::fs::write(
        pkg.join("package.json"),
        r#"{"name":"lit","version":"3.3.1","exports":{".":"./index.js"}}"#,
    )?;
    std::fs::write(pkg.join("index.js"), "export function html(s) { return s; }\n")?;
    Ok(integrity.to_string())
}

pub(crate) fn find_bundle_file(vendor_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(vendor_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| is_bundle_path(path))
}

fn is_bundle_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("bundle."))
        .and_then(|s| s.strip_suffix(".js"))
        .is_some()
}

#[cfg(test)]
mod tests {
    use crate::support::{answer, run_fixture_regeneration_test};

    #[test]
    fn scoped_packument_requires_encoded_slash() {
        assert_eq!(answer("/@acme%2fui-kit", true, "http://127.0.0.1:9").0, "200 OK");
        assert_eq!(answer("/@acme%2Fui-kit", true, "http://127.0.0.1:9").0, "200 OK");
        assert_eq!(answer("/@acme/ui-kit", true, "http://127.0.0.1:9").0, "404 Not Found");
    }

    #[test]
    fn regenerate_registry_fixtures() {
        run_fixture_regeneration_test().unwrap();
    }
}
