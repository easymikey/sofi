use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use sofi_core::integrity::Integrity;

use crate::support::TestResult;

/// The files under `dir`, relative and sorted.
fn listed(dir: &Path) -> io::Result<Vec<String>> {
    let entries = std::fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    let files = entries.iter().map(files_of).collect::<io::Result<Vec<Vec<String>>>>()?;
    Ok(files.into_iter().flatten().collect::<BTreeSet<_>>().into_iter().collect())
}

/// `entry` if it is a file, else the files under it, relative to its parent.
fn files_of(entry: &std::fs::DirEntry) -> io::Result<Vec<String>> {
    let name = entry.file_name().into_string().map_err(|name| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("non-UTF-8 file name: {}", name.display()),
        )
    })?;
    let path = entry.path();
    if path.is_dir() {
        Ok(listed(&path)?.into_iter().map(|file| format!("{name}/{file}")).collect())
    } else {
        Ok(vec![name])
    }
}

/// A library `kit` 1.0.0 in `lib/` of a temp dir, whose package.json says
/// `dependencies`; its manifest is in `dist/`.
fn library(dependencies: &str) -> TestResult<tempfile::TempDir> {
    let tmp = tempfile::tempdir()?;
    let lib = tmp.path().join("lib");
    std::fs::create_dir_all(lib.join("dist"))?;
    std::fs::write(
        lib.join("package.json"),
        format!(
            r#"{{"name": "kit", "version": "1.0.0", "customElements": "dist/custom-elements.json", "dependencies": {{{dependencies}}}}}"#
        ),
    )?;
    let button = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/button.json");
    std::fs::copy(button, lib.join("dist/custom-elements.json"))?;
    Ok(tmp)
}

fn manifest(tmp: &Path) -> PathBuf {
    tmp.join("lib/dist/custom-elements.json")
}

/// `sofi <command> <args>` with the cache and an empty home in `tmp`.
fn sofi(tmp: &Path, command: &str, args: &[&Path]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg(command)
        .args(args)
        .arg("--manifest")
        .arg(manifest(tmp))
        .arg("--cache")
        .arg(tmp.join("cache"))
        .env("HOME", tmp.join("home"))
        .output()
}

fn fetch(tmp: &Path) -> io::Result<Output> {
    sofi(tmp, "fetch", &[])
}

fn vendor(tmp: &Path) -> io::Result<Output> {
    sofi(tmp, "vendor", &[&tmp.join("out")])
}

fn vendor_from(tmp: &Path, lib: &Path, manifest: &Path, out: &Path) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .current_dir(lib)
        .env("HOME", tmp.join("home"))
        .arg("vendor")
        .arg(out)
        .arg("--manifest")
        .arg(manifest)
        .arg("--cache")
        .arg(tmp.join("cache"))
        .output()
}

fn contents(out: &Path, files: &[String]) -> io::Result<Vec<Vec<u8>>> {
    files.iter().map(|file| std::fs::read(out.join(file))).collect()
}

/// The cache holds the package with `integrity`, lit 3.3.1, and runtime files.
fn cache_lit(tmp: &Path, integrity: &str) -> TestResult {
    let package = tmp.join("cache/npm").join(integrity.parse::<Integrity>()?.cache_path());
    std::fs::create_dir_all(package.join("node_modules/inner"))?;
    ["index.js", "index.js.map", "index.d.ts", "package.json", "node_modules/inner/x.js"]
        .iter()
        .try_for_each(|file| std::fs::write(package.join(file), "{}"))?;
    Ok(())
}

fn alias_project(dir: &Path) -> TestResult {
    let integrity = "sha256-YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE=";
    let package = dir.join("cache/npm").join(integrity.parse::<Integrity>()?.cache_path());
    std::fs::create_dir_all(package.join("docs"))?;
    std::fs::write(
        package.join("package.json"),
        r#"{"name":"kit","version":"1.0.0","exports":{
        ".":"./start", "./entry":"./start", "./widgets/*":"./*.js", "./widgets/preview":null,
        "./manual":"./docs/demo.js", "./notes":"./.notes.json", "./extra":"./extra"}}"#,
    )?;
    for file in ["start", "button.js", "preview.js", "docs/demo.js", ".notes.json", "extra"] {
        std::fs::write(package.join(file), file)?;
    }
    std::fs::create_dir(dir.join("lib"))?;
    std::fs::write(
        dir.join("lib/package.json"),
        r#"{"name":"ui","version":"1.0.0","customElements":"custom-elements.json","dependencies":{"kit":"1"}}"#,
    )?;
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/button.json"),
        dir.join("lib/custom-elements.json"),
    )?;
    std::fs::write(
        dir.join("sofi.toml"),
        format!(
            "[dependencies]\nui = {{ path = 'lib', output = 'ui.rs', backend = 'maud' }}\nkit = '^1'\n[pins]\nkit = {{ version = '1.0.0', integrity = '{integrity}' }}\n"
        ),
    )?;
    Ok(())
}

fn run_with_cache(dir: &Path, args: &[&str]) -> io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .args(args)
        .args(["--cache", "cache"])
        .current_dir(dir)
        .env("HOME", dir.join("home"))
        .output()
}

#[cfg(test)]
fn assert_public_aliases(dir: &Path, map: &serde_json::Value) {
    for (alias, file) in
        [("kit", "start"), ("kit/entry", "start"), ("kit/widgets/button", "button.js")]
    {
        let url = map["imports"][alias].as_str().ok_or("missing alias").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(url.trim_start_matches('/'))).unwrap(), file);
    }
    assert!(map["imports"].get("kit/widgets/preview").is_none());
    assert!(dir.join("vendor/kit@1.0.0/preview.js").is_file());
    for (alias, file) in [("manual", "docs/demo.js"), ("notes", ".notes.json"), ("extra", "extra")]
    {
        assert!(map["imports"].get(format!("kit/{alias}")).is_none());
        assert!(!dir.join("vendor/kit@1.0.0").join(file).exists());
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use sofi_core::integrity::Integrity;

    use crate::{
        npm::manifest::{
            alias_project, assert_public_aliases, cache_lit, contents, fetch, library, listed,
            run_with_cache, vendor, vendor_from,
        },
        support::{MiniRegistry, stderr, stdout, tarball_integrity},
    };

    #[test]
    fn gen_and_vendor_agree_on_public_dependency_aliases() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        alias_project(dir).unwrap();
        let gen_run = run_with_cache(dir, &["gen"]).unwrap();
        assert!(gen_run.status.success(), "{}", stderr(&gen_run));
        let vendor_run = run_with_cache(dir, &["vendor", "vendor"]).unwrap();
        assert!(vendor_run.status.success(), "{}", stderr(&vendor_run));
        let code = std::fs::read_to_string(dir.join("ui.rs")).unwrap();
        let literal = code
            .lines()
            .find_map(|line| line.strip_prefix("pub const IMPORT_MAP: &str = "))
            .ok_or("missing import map")
            .unwrap();
        let json: String = serde_json::from_str(literal.trim_end_matches(';')).unwrap();
        let map: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_public_aliases(dir, &map);
    }

    #[test]
    fn fetch_resolves_the_package_json_through_the_registry_and_ignores_a_lock() {
        let registry = MiniRegistry::start(None).unwrap();
        let tmp = library(r#""lit": "^3.0.0""#).unwrap();
        std::fs::write(tmp.path().join("lib/package-lock.json"), "not json").unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            format!("registry = {:?}\n[dependencies]\nkit = {{ path = \"lib\" }}\n", registry.url),
        )
        .unwrap();

        let output = run_with_cache(tmp.path(), &["update"]).unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stdout(&output).contains("+ lit 3.3.1\n"), "{}", stdout(&output));
        let lit = tarball_integrity("lit/lit-3.3.1.tgz").unwrap().parse::<Integrity>().unwrap();
        assert!(tmp.path().join("cache/npm").join(lit.cache_path()).join("package.json").is_file());
    }

    #[test]
    fn fetch_leaves_a_package_that_is_cached_alone() {
        let registry = MiniRegistry::start(None).unwrap();
        let tmp = library("").unwrap();
        let integrity = tarball_integrity("lit/lit-3.3.1.tgz").unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            format!(
                "registry = {:?}\n[dependencies]\nlit = \"^3.0.0\"\n[pins]\nlit = {{ version = \"3.3.1\", integrity = {integrity:?} }}\n",
                registry.url
            ),
        )
        .unwrap();
        assert!(run_with_cache(tmp.path(), &["fetch"]).unwrap().status.success());

        let again = run_with_cache(tmp.path(), &["fetch"]).unwrap();

        assert!(again.status.success(), "{}", stderr(&again));
        assert!(stdout(&again).contains("0 fetched, 1 already cached"), "{}", stdout(&again));
    }

    #[test]
    fn fetch_manifest_with_no_dependencies_succeeds_without_network() {
        let tmp = library("").unwrap();
        let output = fetch(tmp.path()).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(
            stdout(&output).contains("package.json: 0 fetched, 0 already cached"),
            "{}",
            stdout(&output)
        );
    }

    #[test]
    fn fetch_without_a_package_json_names_the_file() {
        let tmp = library("").unwrap();
        std::fs::remove_file(tmp.path().join("lib/package.json")).unwrap();

        let output = fetch(tmp.path()).unwrap();

        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("package.json"), "{}", stderr(&output));
    }

    #[test]
    fn vendor_accepts_a_manifest_relative_to_the_working_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        std::fs::create_dir(&lib).unwrap();
        let manifest = Path::new("custom-elements.json");
        let absolute = lib.join(manifest);
        std::fs::write(&absolute, "{}").unwrap();
        std::fs::write(lib.join("package.json"), r#"{"name":"kit","version":"1.0.0"}"#).unwrap();
        std::fs::write(lib.join("index.js"), "export {}").unwrap();

        let first = tmp.path().join("absolute");
        let second = tmp.path().join("relative");
        let absolute_run = vendor_from(tmp.path(), &lib, &absolute, &first).unwrap();
        let relative_run = vendor_from(tmp.path(), &lib, manifest, &second).unwrap();
        assert!(absolute_run.status.success(), "{}", stderr(&absolute_run));
        assert!(relative_run.status.success(), "{}", stderr(&relative_run));

        let files = listed(&first).unwrap();
        assert_eq!(
            files,
            ["kit@1.0.0/custom-elements.json", "kit@1.0.0/index.js", "kit@1.0.0/package.json"]
        );
        assert_eq!(listed(&second).unwrap(), files);
        assert_eq!(contents(&first, &files).unwrap(), contents(&second, &files).unwrap());
    }

    #[test]
    fn vendor_copies_the_files_the_import_map_reaches_once() {
        let tmp = library(r#""lit": "^3.0.0""#).unwrap();
        let lib = tmp.path().join("lib");
        std::fs::create_dir_all(lib.join("dist/src")).unwrap();
        std::fs::write(lib.join("dist/src/a.js"), "export {}").unwrap();
        std::fs::write(lib.join("dist/src/a.d.ts"), "export {}").unwrap();
        let integrity = tarball_integrity("lit/lit-3.3.1.tgz").unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            format!(
                "[dependencies]\nkit = {{ path = \"lib\" }}\n[pins]\nlit = {{ version = \"3.3.1\", integrity = {integrity:?} }}\n"
            ),
        )
        .unwrap();
        cache_lit(tmp.path(), &integrity).unwrap();

        let first = run_with_cache(tmp.path(), &["vendor", "out"]).unwrap();
        let second = run_with_cache(tmp.path(), &["vendor", "out"]).unwrap();

        assert!(first.status.success(), "{}", stderr(&first));
        assert_eq!(
            listed(&tmp.path().join("out")).unwrap(),
            [
                "kit@1.0.0/dist/custom-elements.json",
                "kit@1.0.0/dist/src/a.js",
                "kit@1.0.0/package.json",
                "lit@3.3.1/index.js",
                "lit@3.3.1/package.json",
            ]
        );
        assert!(stdout(&second).contains("0 files written"), "{}", stdout(&second));
    }

    #[cfg(unix)]
    #[test]
    fn vendor_gives_a_copied_file_the_mode_of_its_source() {
        let tmp = library("").unwrap();
        let script = tmp.path().join("lib/dist/run.js");
        std::fs::write(&script, "export {}").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o750)).unwrap();

        let output = vendor(tmp.path()).unwrap();

        assert!(output.status.success(), "{}", stderr(&output));
        let copy = tmp.path().join("out/kit@1.0.0/dist/run.js");
        assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o7777, 0o750);
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o640)).unwrap();
        let changed = vendor(tmp.path()).unwrap();
        assert!(changed.status.success(), "{}", stderr(&changed));
        assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o7777, 0o640);
        let repeated = vendor(tmp.path()).unwrap();
        assert!(repeated.status.success(), "{}", stderr(&repeated));
        assert!(stdout(&repeated).contains("0 files written"));
    }

    #[test]
    fn vendor_refuses_a_package_the_cache_holds_with_another_integrity() {
        let tmp = library(r#""lit": "^3.0.0""#).unwrap();
        let integrity = tarball_integrity("lit/lit-3.3.1.tgz").unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            format!(
                "[dependencies]\nkit = {{ path = \"lib\" }}\n[pins]\nlit = {{ version = \"3.3.1\", integrity = {integrity:?} }}\n"
            ),
        )
        .unwrap();
        cache_lit(tmp.path(), "sha512-ZXZpbAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==").unwrap();

        let output = run_with_cache(tmp.path(), &["vendor", "out"]).unwrap();

        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("  × lit@3.3.1 is not in the cache\n  help: run sofi fetch"),
            "{}",
            stderr(&output)
        );
        assert!(!tmp.path().join("out").exists());
    }
}
