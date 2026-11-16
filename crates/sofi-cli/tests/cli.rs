//! `sofi gen` end to end on the built binary.

mod support;

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sofi/tests/fixtures").join(name)
}

/// Copies the directory tree `from` to `to`.
fn copy_dir(from: &Path, to: &Path) -> TestResult {
    std::fs::create_dir_all(to)?;
    let entries = std::fs::read_dir(from)?.collect::<io::Result<Vec<_>>>()?;
    let (dirs, files): (Vec<_>, Vec<_>) = entries.iter().partition(|entry| entry.path().is_dir());
    files
        .iter()
        .try_for_each(|file| std::fs::copy(file.path(), to.join(file.file_name())).map(drop))?;
    dirs.iter().try_for_each(|dir| copy_dir(&dir.path(), &to.join(dir.file_name())))
}

/// A library `name` in `dir` whose `customElements` is a copy of `manifest`.
fn library(dir: &Path, name: &str, manifest: &Path) -> TestResult {
    std::fs::create_dir_all(dir.join(name))?;
    std::fs::write(
        dir.join(name).join("package.json"),
        format!(r#"{{ "name": "{name}", "customElements": "custom-elements.json" }}"#),
    )?;
    std::fs::copy(manifest, dir.join(name).join("custom-elements.json"))?;
    Ok(())
}

/// The built `sofi` binary, to give arguments to.
fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
}

fn sofi(args: &[&OsStr]) -> io::Result<Output> {
    bin().arg("gen").args(args).arg("--cache").arg(fixture("cache")).output()
}

/// `sofi fetch --manifest {manifest}` with the cache at `cache`.
fn fetch(manifest: &Path, cache: &Path) -> io::Result<Output> {
    bin().args(["fetch", "--manifest"]).arg(manifest).arg("--cache").arg(cache).output()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
}

/// Whether the string at JSON `pointer` in `object` is `expected`.
fn has(object: &serde_json::Value, pointer: &str, expected: &str) -> bool {
    object.pointer(pointer).and_then(serde_json::Value::as_str) == Some(expected)
}

/// The stderr of `output`, one JSON object per line.
fn json_lines(output: &Output) -> TestResult<Vec<serde_json::Value>> {
    Ok(stderr(output).lines().map(serde_json::from_str).collect::<Result<_, _>>()?)
}

/// `sofi fetch` run in `dir`, whose `sofi.toml` it reads, with the cache beside it.
fn fetch_in(dir: &Path) -> io::Result<Output> {
    bin()
        .args(["fetch", "--cache"])
        .arg(dir.join("cache"))
        .env("HOME", dir)
        .current_dir(dir)
        .output()
}

/// `sofi fetch` of a manifest beside a lock with the text `lock`.
fn fetch_with_lock(lock: &str) -> TestResult<Output> {
    let tmp = tempfile::tempdir()?;
    let manifest = tmp.path().join("custom-elements.json");
    std::fs::copy(fixture("button.json"), &manifest)?;
    std::fs::write(tmp.path().join("package-lock.json"), lock)?;
    Ok(fetch(&manifest, &tmp.path().join("cache"))?)
}

/// The base URL of a loopback server that answers its first request with
/// `body`, and the thread that does.
fn serve_once(body: Vec<u8>) -> TestResult<(String, std::thread::JoinHandle<io::Result<()>>)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}", listener.local_addr()?);
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept()?;
        io::BufRead::lines(io::BufReader::new(&stream))
            .take_while(|line| line.as_ref().is_ok_and(|line| !line.is_empty()))
            .for_each(drop);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        io::Write::write_all(&mut &stream, head.as_bytes())?;
        io::Write::write_all(&mut &stream, &body)
    });
    Ok((url, server))
}

/// `sofi fetch` of a library whose lock names a lit tarball at `url` with `integrity`.
fn fetch_lit_by_lock(url: &str, integrity: &str) -> TestResult<(tempfile::TempDir, Output)> {
    let tmp = tempfile::tempdir()?;
    let manifest = tmp.path().join("custom-elements.json");
    std::fs::copy(fixture("button.json"), &manifest)?;
    std::fs::write(
        tmp.path().join("package-lock.json"),
        format!(
            r#"{{"packages": {{"node_modules/lit": {{"version": "3.3.1",
            "resolved": "{url}/lit-3.3.1.tgz", "integrity": "{integrity}"}}}}}}"#
        ),
    )?;
    let output = fetch(&manifest, &tmp.path().join("cache"))?;
    Ok((tmp, output))
}

fn utf8_name(entry: &std::fs::DirEntry) -> TestResult<String> {
    Ok(entry.file_name().into_string().map_err(|name| format!("not UTF-8: {}", name.display()))?)
}

/// The files under `dir`, relative and sorted.
fn listed(dir: &Path) -> TestResult<Vec<String>> {
    let entries = std::fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    let (dirs, files): (Vec<_>, Vec<_>) = entries.iter().partition(|entry| entry.path().is_dir());
    let inner = dirs
        .iter()
        .map(|entry| {
            let name = utf8_name(entry)?;
            Ok(listed(&entry.path())?
                .into_iter()
                .map(|file| format!("{name}/{file}"))
                .collect::<Vec<_>>())
        })
        .collect::<TestResult<Vec<_>>>()?
        .concat();
    let names = files.iter().map(|entry| utf8_name(entry)).collect::<TestResult<Vec<_>>>()?;
    Ok(names
        .into_iter()
        .chain(inner)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect())
}

/// `sofi gen --config {dir}/sofi.toml` with `[dependencies]` `entries` and
/// the extra `args`.
fn gen_config(dir: &Path, entries: &str, args: &[&OsStr]) -> io::Result<Output> {
    std::fs::write(dir.join("sofi.toml"), format!("[dependencies]\n{entries}"))?;
    sofi(&[&["--config".as_ref(), dir.join("sofi.toml").as_os_str()], args].concat())
}

/// The exit code and the `message` of the one JSON object `sofi` prints on
/// stderr for `args`.
fn json_error(args: &[&OsStr]) -> TestResult<(Option<i32>, String)> {
    let output = bin().args(args).output()?;
    let object: serde_json::Value = serde_json::from_str(stderr(&output).trim())?;
    let kind = object.pointer("/severity").and_then(serde_json::Value::as_str);
    let message = object.pointer("/message").and_then(serde_json::Value::as_str);
    let message = (kind == Some("error"))
        .then_some(message)
        .flatten()
        .ok_or_else(|| format!("not an error object: {object}"))?;
    Ok((output.status.code(), message.to_owned()))
}

const KIT_ONLY: &str = "[dependencies]\nkit = { version = \"^1\", output = \"kit.rs\" }\n\n[pins]\nkit = { version = \"1.0.0\", integrity = \"sha512-k\" }\n";

/// The manifest declaration of a custom element class `name` with the tag `x-a`.
fn class(name: &str) -> String {
    format!(r#"{{ "kind": "class", "name": "{name}", "customElement": true, "tagName": "x-a" }}"#)
}

/// `sofi diff` of the two diff fixtures with `extra` arguments.
fn diff(extra: &[&OsStr]) -> io::Result<Output> {
    bin()
        .arg("diff")
        .args([fixture("diff-old.json"), fixture("diff-new.json")])
        .args(extra)
        .output()
}

/// `sofi vendor` into `out` of the manifest of the library `lib`, its cache in `out`.
fn vendor(out: &Path, lib: &Path) -> io::Result<Output> {
    bin()
        .arg("vendor")
        .arg(out.join("out"))
        .arg("--manifest")
        .arg(lib.join("dist/custom-elements.json"))
        .arg("--cache")
        .arg(out.join("cache"))
        .output()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stdout of `sofi` run with `args`.
    fn help(args: &[&str]) -> String {
        String::from_utf8(bin().args(args).output().unwrap().stdout).unwrap()
    }

    /// `sofi gen` of `input` into `out` fails with the two lines `head input` and a cause.
    fn assert_fails_with(out: &Path, input: &Path, head: &str) {
        let output = sofi(&[input.as_os_str(), "-o".as_ref(), out.as_os_str()]).unwrap();
        assert!(!output.status.success());
        let text = stderr(&output);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert_eq!(lines.first(), Some(&format!("  × {head} {}", input.display()).as_str()));
        assert!(lines.get(1).is_some_and(|line| line.starts_with("  ╰─▶ ")), "{text}");
    }

    /// The JSON diagnostics `sofi gen` of `manifest` prints for `backend`, writing into `dir`.
    fn diagnostics_by(manifest: &Path, dir: &Path, backend: &str) -> Vec<serde_json::Value> {
        let output = sofi(&[
            manifest.as_os_str(),
            "-o".as_ref(),
            dir.join(format!("{backend}.rs")).as_os_str(),
            "--backend".as_ref(),
            backend.as_ref(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        json_lines(&output).unwrap()
    }

    /// `sofi gen` of the button manifest into `out` for `backend`, and the file it wrote.
    fn generated_by(out: &Path, backend: &str) -> String {
        let file = out.join(format!("{backend}.rs"));
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            "--backend".as_ref(),
            backend.as_ref(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        std::fs::read_to_string(file).unwrap()
    }

    /// `sofi gen` of the shoelace manifest into `out` with `flag value`, and the file it wrote.
    fn generated_with(out: &Path, flag: &str, value: &str) -> String {
        let file = out.join(format!("{}.rs", flag.trim_start_matches('-')));
        let output = sofi(&[
            fixture("shoelace-2.20.1.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            flag.as_ref(),
            value.as_ref(),
            "-q".as_ref(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(output.stderr, b"");
        std::fs::read_to_string(file).unwrap()
    }

    #[test]
    fn several_manifests_write_one_file_each() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            fixture("named.json").as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(out.join("button.rs").is_file());
        assert!(out.join("named.rs").is_file());
    }

    #[test]
    fn file_output_with_several_manifests_fails_with_its_cause() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            fixture("named.json").as_os_str(),
            "-o".as_ref(),
            out.join("x.rs").as_os_str(),
        ])
        .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            stderr(&output).lines().collect::<Vec<_>>(),
            [
                "  × cannot generate from the flags given".to_owned(),
                format!(
                    "  ╰─▶   × the output {} is one file but 2 manifests are given",
                    out.join("x.rs").display()
                ),
                String::new(),
            ]
        );
    }

    #[test]
    fn bad_input_fails_with_its_cause() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let bad = out.join("bad.json");
        std::fs::write(&bad, "{ not json").unwrap();
        assert_fails_with(out, &bad, "cannot parse the manifest");
        assert_fails_with(out, &out.join("missing.json"), "cannot read");
    }

    #[test]
    fn check_reports_drift_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("button.rs");
        let button = fixture("button.json");
        let base = [button.as_os_str(), "-o".as_ref(), file.as_os_str()];
        let run = |extra: &[&OsStr]| sofi(&[base.as_slice(), extra].concat());
        let check = [OsStr::new("--check")];
        let missing = run(&check).unwrap();
        assert!(!missing.status.success());
        assert!(!file.exists());
        assert!(run(&[]).unwrap().status.success());
        let clean = run(&check).unwrap();
        assert!(clean.status.success(), "{}", stderr(&clean));
        let edited = "// Generated by sofi from x. Do not edit.\n// edited\n";
        std::fs::write(&file, edited).unwrap();
        let dirty = run(&check).unwrap();
        assert_eq!(dirty.status.code(), Some(1));
        assert!(stderr(&dirty).contains("button.rs"));
        assert!(stderr(&dirty).contains("-// edited"), "{}", stderr(&dirty));
        assert!(stderr(&dirty).contains("+// Generated by sofi"));
        assert!(stderr(&dirty).lines().count() <= 41);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), edited);
        std::fs::write(&file, "// mine\n").unwrap();
        let foreign = run(&[]).unwrap();
        assert_eq!(foreign.status.code(), Some(2));
        assert_eq!(
            stderr(&foreign),
            format!(
                "  × cannot place {:?}\n  ╰─▶ {} exists and was not written by sofi; move it or pick another path\n",
                "button.rs",
                file.display()
            )
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "// mine\n");
    }

    #[test]
    fn tags_filter_elements() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let only = generated_with(out, "--only", "sl-button,sl-icon-*");
        assert!(only.contains("sl-button"));
        assert!(only.contains("sl-icon-button"));
        assert!(!only.contains("sl-dialog"));
        let without = generated_with(out, "--except", "sl-button");
        assert!(without.contains("sl-dialog"));
        assert!(!without.contains("pub struct SlButton "));
    }

    #[test]
    fn package_json_types_finds_dts_root() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let manifest = dir.join("custom-elements.json");
        std::fs::copy(fixture("lion-0.26.0.json"), &manifest).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{ "name": "@lion/ui", "types": "dist-types/index.d.ts" }"#,
        )
        .unwrap();
        copy_dir(&fixture("lion/dist-types"), &dir.join("dist-types")).unwrap();
        std::fs::copy(fixture("lion/package-lock.json"), dir.join("package-lock.json")).unwrap();
        let discovered =
            sofi(&[manifest.as_os_str(), "-o".as_ref(), dir.as_os_str(), "-q".as_ref()]).unwrap();
        assert!(discovered.status.success(), "{}", stderr(&discovered));
        let explicit = dir.join("explicit.rs");
        let given = sofi(&[
            manifest.as_os_str(),
            "-o".as_ref(),
            explicit.as_os_str(),
            "--types".as_ref(),
            fixture("lion/dist-types").as_os_str(),
            "-q".as_ref(),
        ])
        .unwrap();
        assert!(given.status.success(), "{}", stderr(&given));
        assert_eq!(
            std::fs::read_to_string(dir.join("ui.rs")).unwrap(),
            std::fs::read_to_string(explicit).unwrap()
        );
    }

    #[test]
    fn fetch_without_a_lock_file_says_to_run_npm_install() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = tmp.path().join("custom-elements.json");
        std::fs::copy(fixture("button.json"), &manifest).unwrap();
        let output = fetch(&manifest, &tmp.path().join("cache")).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(
            stderr(&output).contains("has no package-lock.json; run npm install there once"),
            "{}",
            stderr(&output)
        );
    }

    #[test]
    fn fetch_leaves_a_package_that_is_cached_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = tmp.path().join("custom-elements.json");
        std::fs::copy(fixture("button.json"), &manifest).unwrap();
        let integrity = support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap();
        std::fs::write(
            tmp.path().join("package-lock.json"),
            format!(
                r#"{{"lockfileVersion": 3, "packages": {{"": {{}}, "node_modules/lit": {{
                "version": "3.3.1", "resolved": "https://registry.npmjs.org/lit/-/lit-3.3.1.tgz",
                "integrity": "{integrity}"}}}}}}"#
            ),
        )
        .unwrap();
        let cache = tmp.path().join("cache");
        std::fs::create_dir_all(cache.join("npm/lit@3.3.1")).unwrap();
        std::fs::write(cache.join("npm/lit@3.3.1/.sofi-integrity"), &integrity).unwrap();
        let output = fetch(&manifest, &cache).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stdout(&output).contains("0 fetched, 1 already cached"), "{}", stdout(&output));
    }

    #[test]
    fn fetch_reads_the_npmrc_beside_the_config() {
        // given a config in app/ whose .npmrc names a registry nothing listens on
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        std::fs::create_dir(&app).unwrap();
        std::fs::write(
            app.join("sofi.toml"),
            format!(
                "[dependencies]\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{}\" }}\n",
                support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap()
            ),
        )
        .unwrap();
        std::fs::write(app.join(".npmrc"), "registry=http://127.0.0.1:1/\n").unwrap();

        // when sofi fetch runs from the directory above
        let output = bin()
            .args(["fetch", "--config", "app/sofi.toml", "--cache"])
            .arg(tmp.path().join("cache"))
            .env("HOME", tmp.path())
            .current_dir(tmp.path())
            .output()
            .unwrap();

        // then it asks that registry
        assert!(stderr(&output).contains("127.0.0.1:1"), "{}", stderr(&output));
    }

    #[test]
    fn fetch_without_a_cache_directory_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            format!(
                "[dependencies]\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{}\" }}\n",
                support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap()
            ),
        )
        .unwrap();
        let output = bin()
            .arg("fetch")
            .env_remove("HOME")
            .env_remove("XDG_CACHE_HOME")
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("there is no cache directory"), "{}", stderr(&output));
        assert!(stderr(&output).contains("set XDG_CACHE_HOME or HOME"), "{}", stderr(&output));
    }

    #[test]
    fn fetch_without_pins_says_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("sofi.toml"), "[dependencies]\n").unwrap();
        let output = fetch_in(tmp.path()).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(stdout(&output), "");
    }

    #[test]
    fn fetch_without_a_config_file_says_it_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let output = fetch_in(tmp.path()).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("sofi.toml does not exist"), "{}", stderr(&output));
    }

    #[test]
    fn fetch_names_a_path_library_that_is_not_called_as_its_entry() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            "[dependencies]\nkit = { path = \"kit\", output = \"src/kit.rs\" }\n",
        )
        .unwrap();
        std::fs::create_dir(tmp.path().join("kit")).unwrap();
        std::fs::write(
            tmp.path().join("kit/package.json"),
            r#"{ "name": "other", "customElements": "c.json" }"#,
        )
        .unwrap();
        let output = fetch_in(tmp.path()).unwrap();
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains("cannot use the entry kit of sofi.toml"), "{said}");
        assert!(said.contains("names other, not kit"), "{said}");
    }

    #[test]
    fn fetch_refuses_a_lock_entry_without_a_sha512_digest() {
        let output = fetch_with_lock(
            r#"{"packages": {"node_modules/lit": {"version": "3.3.1",
                "resolved": "https://registry.npmjs.org/lit/-/lit-3.3.1.tgz", "integrity": "sha1-a"}}}"#,
        ).unwrap();
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains("cannot use the lock entry lit 3.3.1"), "{said}");
        assert!(said.contains("sha1-a has no sha512 digest"), "{said}");
    }

    #[test]
    fn fetch_refuses_a_lock_that_is_not_json() {
        let output = fetch_with_lock("not json").unwrap();
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains("cannot read the lock"), "{said}");
    }

    #[test]
    fn fetch_downloads_the_tarball_a_lock_entry_names() {
        let tarball = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/registry/tarballs/lit/lit-3.3.1.tgz"),
        )
        .unwrap();
        let (url, server) = serve_once(tarball).unwrap();
        let (tmp, output) =
            fetch_lit_by_lock(&url, &support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap())
                .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(stdout(&output).contains("fetched lit 3.3.1\n"), "{}", stdout(&output));
        assert!(stdout(&output).contains("1 fetched, 0 already cached"), "{}", stdout(&output));
        assert!(tmp.path().join("cache/npm/lit@3.3.1/package.json").is_file());
        server.join().expect("the server panicked").unwrap();
    }

    #[test]
    fn fetch_refuses_a_lock_tarball_that_does_not_match_its_digest() {
        let tarball = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/registry/tarballs/lit/lit-3.3.1.tgz"),
        )
        .unwrap();
        let (url, server) = serve_once(tarball).unwrap();
        let (tmp, output) = fetch_lit_by_lock(&url, "sha512-x").unwrap();
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains("cannot download lit 3.3.1"), "{said}");
        assert!(said.contains("the tarball does not match its pinned integrity"), "{said}");
        assert!(!tmp.path().join("cache/npm/lit@3.3.1").exists());
        server.join().expect("the server panicked").unwrap();
    }

    #[test]
    fn vendor_copies_the_files_the_import_map_reaches_once() {
        // given a library with a lock, built JavaScript and a cached dependency
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("lib");
        std::fs::create_dir_all(lib.join("dist/src")).unwrap();
        std::fs::copy(fixture("button.json"), lib.join("dist/custom-elements.json")).unwrap();
        std::fs::write(lib.join("package.json"), r#"{"name": "kit", "version": "1.0.0"}"#).unwrap();
        std::fs::write(lib.join("dist/src/a.js"), "export {}").unwrap();
        std::fs::write(lib.join("dist/src/a.d.ts"), "export {}").unwrap();
        std::fs::write(
            lib.join("package-lock.json"),
            r#"{"lockfileVersion": 3, "packages": {"": {}, "node_modules/lit": {
                "version": "3.3.1", "resolved": "https://registry.npmjs.org/lit/-/lit-3.3.1.tgz", "integrity": "sha512-x"}}}"#,
        ).unwrap();
        let package = tmp.path().join("cache/npm/lit@3.3.1");
        std::fs::create_dir_all(package.join("node_modules/inner")).unwrap();
        ["index.js", "index.js.map", "index.d.ts", "package.json", "node_modules/inner/x.js"]
            .iter()
            .try_for_each(|file| std::fs::write(package.join(file), "{}"))
            .unwrap();
        std::fs::write(package.join(".sofi-integrity"), "sha512-x").unwrap();

        // when vendor runs twice
        let first = vendor(tmp.path(), &lib).unwrap();
        let second = vendor(tmp.path(), &lib).unwrap();

        // then only runtime files are copied, and the second run writes nothing
        assert!(first.status.success(), "{}", stderr(&first));
        assert_eq!(
            listed(&tmp.path().join("out")).unwrap(),
            [
                "kit@1.0.0/dist/custom-elements.json",
                "kit@1.0.0/dist/src/a.js",
                "kit@1.0.0/package-lock.json",
                "kit@1.0.0/package.json",
                "lit@3.3.1/index.js",
                "lit@3.3.1/package.json",
            ]
        );
        assert!(stdout(&second).contains("0 files written"), "{}", stdout(&second));
    }

    #[test]
    fn vendor_refuses_a_locked_package_the_cache_holds_with_another_integrity() {
        // given a lock naming lit with one integrity and a cache holding another
        let tmp = tempfile::tempdir().unwrap();
        std::fs::copy(fixture("button.json"), tmp.path().join("custom-elements.json")).unwrap();
        std::fs::write(
            tmp.path().join("package-lock.json"),
            r#"{"lockfileVersion": 3, "packages": {"": {}, "node_modules/lit": {
                "version": "3.3.1", "resolved": "https://registry.npmjs.org/lit/-/lit-3.3.1.tgz", "integrity": "sha512-real"}}}"#,
        ).unwrap();
        let package = tmp.path().join("cache/npm/lit@3.3.1");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(package.join("index.js"), "export {}").unwrap();
        std::fs::write(package.join(".sofi-integrity"), "sha512-evil").unwrap();

        // when vendor runs
        let output = bin()
            .arg("vendor")
            .arg(tmp.path().join("out"))
            .arg("--manifest")
            .arg(tmp.path().join("custom-elements.json"))
            .arg("--cache")
            .arg(tmp.path().join("cache"))
            .output()
            .unwrap();

        // then it fails and says to fetch, writing nothing
        assert!(!output.status.success());
        assert!(
            stderr(&output).contains("  × lit 3.3.1 is not in the cache\n  help: run sofi fetch"),
            "{}",
            stderr(&output)
        );
        assert!(!tmp.path().join("out").exists());
    }

    /// The runtime packages of `fixtures/ui-kit` from the real registry.
    #[test]
    #[ignore = "network"]
    fn fetch_installs_the_locked_packages_of_ui_kit() {
        let tmp = tempfile::tempdir().unwrap();
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/ui-kit/dist/custom-elements.json");
        let output = fetch(&manifest, tmp.path()).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(tmp.path().join("npm/lit@3.3.1/package.json").is_file());
        assert!(!tmp.path().join("npm/typescript@5.9.2").exists());
        let again = fetch(&manifest, tmp.path()).unwrap();
        assert!(stdout(&again).contains("0 fetched"), "{}", stdout(&again));
    }

    #[test]
    fn backend_maud_adds_render_impls() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        assert!(generated_by(out, "maud").contains("impl maud::Render for SlButton"));
        assert!(!generated_by(out, "html").contains("maud"));
        let dioxus = generated_by(out, "dioxus");
        assert!(dioxus.contains("pub mod components"));
        assert!(dioxus.contains("pub fn SlButton("));
        assert!(!generated_by(out, "html").contains("pub mod components"));
        let bad = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            out.join("x.rs").as_os_str(),
            "--backend".as_ref(),
            "react".as_ref(),
        ])
        .unwrap();
        assert!(!bad.status.success());
    }

    #[test]
    fn backend_leptos_adds_components() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("leptos.rs");
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            "--backend".as_ref(),
            "leptos".as_ref(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let code = std::fs::read_to_string(file).unwrap();
        assert!(code.contains("pub mod components"));
        assert!(code.contains("pub fn SlButton("));
    }

    #[test]
    fn warnings_one_line_each_unless_quiet() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let manifest = dir.join("custom-elements.json");
        std::fs::write(
            &manifest,
            format!(
                r#"{{ "schemaVersion": "1.0.0", "modules": [{{ "kind": "javascript-module", "path": "x.js", "declarations": [{}, {}] }}] }}"#,
                class("XA"),
                class("XB")
            ),
        ).unwrap();
        std::fs::write(dir.join("package.json"), "{ broken").unwrap();
        let out = dir.join("out");
        let loud = sofi(&[manifest.as_os_str(), "-o".as_ref(), out.as_os_str()]).unwrap();
        assert!(loud.status.success(), "{}", stderr(&loud));
        let lines: Vec<String> = stderr(&loud).lines().map(str::to_owned).collect();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.iter().all(|line| line.starts_with("  ⚠ ")));
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("  ⚠ in ") && line.contains("duplicate tag <x-a>")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|line| line.contains("package.json")));
        let json = sofi(&[
            manifest.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        let objects = json_lines(&json).unwrap();
        assert_eq!(objects.len(), 2, "{objects:?}");
        assert!(objects.iter().any(|object| has(object, "/kind", "warn")
            && has(object, "/diagnostic/kind", "duplicate_tag")
            && has(object, "/diagnostic/tag", "x-a")));
        let manifest_path = manifest.to_str().ok_or("manifest path is not UTF-8").unwrap();
        assert!(objects.iter().any(|object| has(
            object,
            "/diagnostic/kind",
            "invalid_package_json"
        ) && has(object, "/manifest", manifest_path)));
        let quiet =
            sofi(&[manifest.as_os_str(), "-o".as_ref(), out.as_os_str(), "--quiet".as_ref()])
                .unwrap();
        assert!(quiet.status.success());
        assert!(quiet.stderr.is_empty(), "{}", stderr(&quiet));
    }

    #[test]
    fn json_markup_diagnostics_name_their_backend() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let manifest = dir.join("custom-elements.json");
        std::fs::write(
            &manifest,
            r#"{ "schemaVersion": "1.0.0", "modules": [{ "kind": "javascript-module", "path": "x.js", "declarations": [
                { "kind": "class", "name": "XA", "customElement": true, "tagName": "x-a", "attributes": [{ "name": "foo.bar" }] },
                { "kind": "class", "name": "XB", "customElement": true, "tagName": "x-0b2" }
            ] }] }"#,
        ).unwrap();
        let leptos = diagnostics_by(&manifest, dir, "leptos");
        assert!(
            leptos.iter().any(|object| has(object, "/kind", "warn")
                && has(object, "/diagnostic/kind", "unsupported")
                && has(object, "/diagnostic/backend", "leptos")
                && has(object, "/diagnostic/tag", "x-a")
                && has(object, "/diagnostic/what/name", "foo.bar")),
            "{leptos:?}"
        );
        let dioxus = diagnostics_by(&manifest, dir, "dioxus");
        assert!(
            dioxus.iter().any(|object| has(object, "/kind", "warn")
                && has(object, "/diagnostic/kind", "unsupported")
                && has(object, "/diagnostic/backend", "dioxus")
                && has(object, "/diagnostic/tag", "x-0b2")
                && has(object, "/diagnostic/what", "tag")),
            "{dioxus:?}"
        );
    }

    #[test]
    fn backend_core_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let flag = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            dir.join("x.rs").as_os_str(),
            "--backend".as_ref(),
            "core".as_ref(),
        ])
        .unwrap();
        assert!(!flag.status.success());
        let flag_text = stderr(&flag);
        assert!(
            flag_text.contains("invalid value 'core'") && flag_text.contains("html"),
            "{flag_text}"
        );
        let config = dir.join("sofi.toml");
        std::fs::write(
            &config,
            "[dependencies]\nx = { path = \"x\", output = \"x.rs\", backend = \"core\" }\n",
        )
        .unwrap();
        let toml = sofi(&["--config".as_ref(), config.as_os_str()]).unwrap();
        assert!(!toml.status.success());
        let toml_text = stderr(&toml);
        assert!(
            toml_text.contains("sofi.toml")
                && toml_text.contains("unknown variant `core`")
                && toml_text.contains("`html`"),
            "{toml_text}"
        );
    }

    #[test]
    fn gen_without_manifests_runs_every_config_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\na = { path = \"a\", output = \"out/a.rs\" }\nb = { path = \"b\", output = \"out/b.rs\", backend = \"maud\" }\n",
        ).unwrap();
        let output = sofi(&["--config".as_ref(), dir.join("sofi.toml").as_os_str()]).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(dir.join("out/a.rs").is_file());
        assert!(std::fs::read_to_string(dir.join("out/b.rs")).unwrap().contains("maud::Render"));
    }

    #[test]
    fn entries_with_overlapping_outputs_fail_naming_both() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        let same = gen_config(
            dir,
            "a = { path = \"a\", output = \"src/out.rs\" }\nb = { path = \"b\", output = \"src/./out.rs\" }\n",
            &[],
        ).unwrap();
        assert_eq!(same.status.code(), Some(2), "{}", stderr(&same));
        let text = stderr(&same);
        assert!(
            text.contains("the entries a and b both write") && text.contains("out.rs"),
            "{text}"
        );
        assert!(text.contains("  help: give each entry its own output"), "{text}");
        assert!(!dir.join("src/out.rs").exists());
        let inside = gen_config(
            dir,
            "a = { path = \"a\", output = \"src/kit\", layout = \"modules\" }\nb = { path = \"b\", output = \"src/kit/extra.rs\" }\n",
            &[],
        ).unwrap();
        assert_eq!(inside.status.code(), Some(2), "{}", stderr(&inside));
        assert!(!dir.join("src/kit").exists());
        let apart = gen_config(
            dir,
            "a = { path = \"a\", output = \"src\" }\nb = { path = \"b\", output = \"src/kit.rs\" }\n",
            &[],
        ).unwrap();
        assert!(apart.status.success(), "{}", stderr(&apart));
    }

    #[test]
    fn editor_data_holds_every_config_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        let (html, css) = (dir.join("editor/html.json"), dir.join("editor/css.json"));
        let output = gen_config(
            dir,
            "a = { path = \"a\", output = \"a.rs\" }\nb = { path = \"b\", output = \"b.rs\" }\n",
            &["--vscode-data".as_ref(), html.as_os_str(), "--css-data".as_ref(), css.as_os_str()],
        )
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let html = std::fs::read_to_string(html).unwrap();
        assert!(html.contains("\"sl-button\"") && html.contains("\"x-a\""), "{html}");
        assert!(css.is_file());
    }

    #[test]
    fn generation_flags_without_manifests_fail_naming_the_flag() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        let entries = "a = { path = \"a\", output = \"a.rs\" }\n";
        let flags = gen_config(
            dir,
            entries,
            &["--backend".as_ref(), "maud".as_ref(), "--only".as_ref(), "nothing-*".as_ref()],
        )
        .unwrap();
        assert_eq!(flags.status.code(), Some(2));
        let text = stderr(&flags);
        assert!(text.contains("--backend") && text.contains("--only"), "{text}");
        let output =
            gen_config(dir, entries, &["-o".as_ref(), dir.join("x.rs").as_os_str()]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("--output"), "{}", stderr(&output));
        assert!(!dir.join("a.rs").exists());
    }

    #[test]
    fn unknown_config_key_names_key_and_file() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("sofi.toml");
        std::fs::write(
            &config,
            "[dependencies]\nx = { path = \"x\", output = \"x\", colour = 1 }\n",
        )
        .unwrap();
        let output = sofi(&["--config".as_ref(), config.as_os_str()]).unwrap();
        assert!(!output.status.success());
        let text = stderr(&output);
        let first = format!("  × cannot read {}", config.display());
        assert_eq!(text.lines().next(), Some(first.as_str()), "{text}");
        assert_eq!(text.lines().filter(|line| line.starts_with("  × ")).count(), 1, "{text}");
        assert!(text.contains("colour"), "{text}");
    }

    #[test]
    fn editor_custom_data_for_vscode() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let (html, css) = (out.join("html.json"), out.join("css.json"));
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            out.join("button.rs").as_os_str(),
            "--vscode-data".as_ref(),
            html.as_os_str(),
            "--css-data".as_ref(),
            css.as_os_str(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(
            std::fs::read_to_string(html).unwrap(),
            include_str!("snapshots/button.html-data.json")
        );
        assert_eq!(
            std::fs::read_to_string(css).unwrap(),
            include_str!("snapshots/button.css-data.json")
        );
    }

    #[test]
    fn editor_custom_data_uses_renamed_tags() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let html = out.join("html.json");
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            out.join("button.rs").as_os_str(),
            "--rename".as_ref(),
            "sl-*=my-*".as_ref(),
            "--vscode-data".as_ref(),
            html.as_os_str(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let html = std::fs::read_to_string(html).unwrap();
        assert!(html.contains("\"name\": \"my-button\""), "{html}");
        assert!(!html.contains("sl-button"), "{html}");
    }

    #[test]
    fn diff_classifies_changes_and_fails_on_breaking() {
        let old = fixture("diff-old.json");
        let new = fixture("diff-new.json");
        let diff = |extra: &[&str]| bin().arg("diff").args([&old, &new]).args(extra).output();
        let output = diff(&[]).unwrap();
        assert_eq!(output.status.code(), Some(1));
        let text = stdout(&output);
        let expected = [
            "breaking <x-button> attribute `label` removed",
            "breaking <x-button> attribute `size` type `f64` → `String`",
            "breaking <x-button> attribute `variant` variant \"danger\" removed",
            "additive <x-button> attribute `variant` variant \"neutral\" added",
            "additive <x-button> attribute `pill` added",
            "breaking <x-button> slot `prefix` removed",
            "additive <x-button> slot `suffix` added",
            "additive <x-new> element added",
            "breaking <x-old> element removed",
        ];
        let missing: Vec<&str> =
            expected.into_iter().filter(|line| !text.lines().any(|l| l == *line)).collect();
        assert_eq!(missing, Vec::<&str>::new(), "missing lines in:\n{text}");
        let additive = diff(&["--only", "x-new", "--format", "json"]).unwrap();
        assert!(additive.status.success());
        assert_eq!(
            stdout(&additive).trim(),
            r#"{"kind":"change","impact":"additive","tag":"x-new","change":"element added"}"#
        );
        let typo = diff(&["--only", "typo-*"]).unwrap();
        assert_eq!(typo.status.code(), Some(2));
        assert!(stderr(&typo).contains("--only"), "{}", stderr(&typo));
    }

    #[test]
    fn diff_names_a_glob_that_cannot_match_and_why() {
        let output = bin()
            .arg("diff")
            .args([fixture("diff-old.json"), fixture("diff-new.json")])
            .args(["--only", "X-Button"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let said = stderr(&output);
        assert!(said.contains("tag glob \"X-Button\" cannot match a tag"), "{said}");
        assert!(said.contains("the glob has 'X'"), "{said}");
    }

    #[test]
    fn diff_names_the_manifest_it_cannot_read_and_why() {
        let output = bin()
            .arg("diff")
            .args([fixture("diff-old.json"), fixture("missing.json")])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let said = stderr(&output);
        assert!(said.contains("missing.json"), "{said}");
        let why = std::fs::read(fixture("missing.json")).err().map(|error| error.to_string());
        assert!(why.is_some_and(|why| said.contains(&why)), "{said}");
    }

    #[test]
    fn diff_with_a_types_directory_compares_the_same_elements() {
        let types = fixture("");
        let with = diff(&["--types".as_ref(), types.as_os_str()]).unwrap();
        let without = diff(&[]).unwrap();
        assert_eq!(with.status.code(), without.status.code());
        assert_eq!(stdout(&with), stdout(&without));
    }

    #[test]
    fn lint_prints_findings_and_fails() {
        let page = fixture("lint/page.html");
        let output = bin()
            .arg("lint")
            .arg("--manifest")
            .arg(fixture("button.json"))
            .arg(&page)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let text = stdout(&output);
        assert_eq!(text.lines().count(), 4, "{text}");
        assert!(
            text.contains(&format!(
                "{}:13: unknown element <sl-buton> (did you mean <sl-button>?)",
                page.display()
            )),
            "{text}"
        );
    }

    #[test]
    fn lint_json_lines_are_findings_with_a_kind() {
        let page = fixture("lint/page.html");
        let output = bin()
            .arg("lint")
            .arg("--manifest")
            .arg(fixture("button.json"))
            .args(["--format", "json"])
            .arg(&page)
            .output()
            .unwrap();
        let lines: Vec<serde_json::Value> =
            stdout(&output).lines().map(serde_json::from_str).collect::<Result<_, _>>().unwrap();
        let typo = lines
            .iter()
            .find(|line| line.pointer("/line") == Some(&serde_json::json!(13)))
            .ok_or("no finding on line 13")
            .unwrap();
        assert_eq!(
            typo,
            &serde_json::json!({
                "kind": "finding",
                "file": page.to_str().ok_or("page path is not UTF-8").unwrap(),
                "line": 13,
                "tag": "sl-buton",
                "message": "unknown element <sl-buton> (did you mean <sl-button>?)",
            })
        );
    }

    #[test]
    fn lint_rejects_a_rename_without_to() {
        let output = bin()
            .arg("lint")
            .arg("--manifest")
            .arg(fixture("button.json"))
            .args(["--rename", "foo"])
            .arg(fixture("lint/page.html"))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let message = stderr(&output);
        assert!(message.contains("foo") && message.contains("FROM=TO"), "{message}");
    }

    #[test]
    fn split_keeps_files_sofi_did_not_generate() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let button = fixture("button.json");
        let base = [
            button.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--layout".as_ref(),
            "modules".as_ref(),
        ];
        let run = |extra: &[&OsStr]| sofi(&[base.as_slice(), extra].concat());
        let check = [OsStr::new("--check")];
        assert!(run(&[]).unwrap().status.success());
        std::fs::write(out.join("keep.rs"), "fn main() {}\n").unwrap();
        std::fs::write(out.join("old.rs"), "// Generated by sofi from x. Do not edit.\n").unwrap();
        let checked = run(&check).unwrap();
        assert!(!checked.status.success());
        let text = stderr(&checked);
        assert!(text.contains("old.rs"), "{text}");
        assert!(!text.contains("keep.rs"), "{text}");
        let written = run(&[]).unwrap();
        assert!(written.status.success(), "{}", stderr(&written));
        assert!(stderr(&written).contains("keep.rs"));
        assert!(out.join("keep.rs").is_file());
        assert!(!out.join("old.rs").exists());
        let again = run(&check).unwrap();
        assert!(again.status.success(), "{}", stderr(&again));
    }

    #[test]
    fn rename_flag_renames_tags_and_rules_do_not_stack() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("button.rs");
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            "--rename".as_ref(),
            "sl-button=ui-button".as_ref(),
            "--rename".as_ref(),
            "sl-*=acme-*".as_ref(),
            "-q".as_ref(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let code = std::fs::read_to_string(file).unwrap();
        assert!(code.contains("ui-button"), "{code}");
        assert!(!code.contains("acme-button"), "{code}");
    }

    #[test]
    fn bad_flags_are_reported_together() {
        let tmp = tempfile::tempdir().unwrap();
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            fixture("named.json").as_os_str(),
            "-o".as_ref(),
            tmp.path().join("x.rs").as_os_str(),
            "--layout".as_ref(),
            "modules".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = stderr(&output);
        let heads = text.lines().filter(|line| *line == "  × cannot generate from the flags given");
        let causes = text.lines().filter(|line| line.starts_with("  ╰─▶ "));
        assert_eq!((heads.count(), causes.count(), text.lines().count()), (2, 2, 6), "{text}");
    }

    #[test]
    fn bad_glob_and_bad_rename_pattern_arrive_together() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            out.join("x.rs").as_os_str(),
            "--only".as_ref(),
            "X Y".as_ref(),
            "--rename".as_ref(),
            "sl-*=a-*-*".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = stderr(&output);
        assert_eq!(text.lines().filter(|line| line.starts_with("  × ")).count(), 2, "{text}");
        assert_eq!(text.lines().count(), 6, "{text}");
        assert!(!out.join("x.rs").exists());
    }

    #[test]
    fn config_keys_mirror_the_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "shoelace", &fixture("shoelace-2.20.1.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\nshoelace = { path = \"shoelace\", output = \"out\", layout = \"modules\", only = [\"sl-*\"], except = [\"sl-icon\"], rename = [\"sl-*=acme-*\"] }\n",
        ).unwrap();
        let output =
            sofi(&["--config".as_ref(), dir.join("sofi.toml").as_os_str(), "-q".as_ref()]).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(dir.join("out/mod.rs").is_file());
        let button = std::fs::read_to_string(dir.join("out/sl_button.rs")).unwrap();
        assert!(button.contains("acme-button"), "{button}");
        assert!(!dir.join("out/sl_icon.rs").exists());
        let checked =
            sofi(&["--config".as_ref(), dir.join("sofi.toml").as_os_str(), "--check".as_ref()])
                .unwrap();
        assert!(checked.status.success(), "{}", stderr(&checked));
    }

    #[test]
    fn print_features_prints_the_table_on_stdout() {
        let tmp = tempfile::tempdir().unwrap();
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            tmp.path().join("elements").as_os_str(),
            "--layout".as_ref(),
            "features".as_ref(),
            "--print-features".as_ref(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let text = stdout(&output);
        assert!(text.starts_with("[features]"), "{text}");
        assert!(text.contains("sl-button"), "{text}");
    }

    #[test]
    fn check_json_lines_are_the_effects() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("button.rs");
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            "--check".as_ref(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let objects = json_lines(&output).unwrap();
        assert_eq!(objects.len(), 2, "{objects:?}");
        let write = objects
            .iter()
            .find(|object| has(object, "/kind", "write"))
            .ok_or("no write effect in the output")
            .unwrap();
        assert_eq!(
            write.pointer("/path").and_then(serde_json::Value::as_str),
            Some(file.to_str().ok_or("file path is not UTF-8").unwrap())
        );
        assert!(
            write
                .pointer("/diff")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|diff| diff.contains("+// Generated by sofi"))
        );
    }

    #[test]
    fn json_errors_are_one_object_each() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let output = sofi(&[
            out.join("missing.json").as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(2), "a missing manifest is an error");
        let object: serde_json::Value = serde_json::from_str(stderr(&output).trim()).unwrap();
        assert_eq!(object.pointer("/severity").and_then(serde_json::Value::as_str), Some("error"));
        assert!(
            object
                .pointer("/message")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|message| message.contains("missing.json"))
        );
    }

    #[test]
    fn diff_errors_are_json_with_format_json() {
        let missing = fixture("missing.json");
        let (code, message) = json_error(&[
            "diff".as_ref(),
            fixture("diff-old.json").as_os_str(),
            missing.as_os_str(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        assert_eq!(code, Some(2));
        assert!(message.contains("missing.json"), "{message}");
    }

    #[test]
    fn lint_errors_are_json_with_format_json() {
        let (code, message) = json_error(&[
            "lint".as_ref(),
            "--manifest".as_ref(),
            fixture("button.json").as_os_str(),
            "--format".as_ref(),
            "json".as_ref(),
            fixture("lint/missing.html").as_os_str(),
        ])
        .unwrap();
        assert_eq!(code, Some(2));
        assert!(message.contains("missing.html"), "{message}");
    }

    #[test]
    fn config_problems_name_their_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\na = { path = \"a\", output = \"x.rs\", layout = \"modules\" }\n\
             b = { path = \"b\", output = \"y\" }\n\
             c = { path = \"a\", output = \"z.rs\" }\n",
        )
        .unwrap();
        let config = dir.join("sofi.toml");
        let output = sofi(&["--config".as_ref(), config.as_os_str()]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = stderr(&output);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                format!("  × cannot use the entry a of {}", config.display()),
                format!(
                    "  ╰─▶   × the layout modules writes a directory, not the file {}",
                    dir.join("x.rs").display()
                ),
                String::new(),
                format!("  × cannot use the entry c of {}", config.display()),
                format!("  ╰─▶   × {} names a, not c", dir.join("a/package.json").display()),
                String::new(),
            ],
            "{text}"
        );
    }

    #[test]
    fn print_features_needs_the_features_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let output = sofi(&[
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            tmp.path().join("x.rs").as_os_str(),
            "--print-features".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("print-features"), "{}", stderr(&output));
    }

    #[test]
    fn watch_is_an_unknown_argument() {
        // given a gen command
        // when it gets the removed --watch flag
        let output = sofi(&["--watch".as_ref()]).unwrap();
        // then clap rejects it with exit code 2
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("--watch"), "{}", stderr(&output));
    }

    #[test]
    fn a_config_without_dependencies_says_how_to_add_one() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("sofi.toml");
        std::fs::write(&config, "[pins]\n").unwrap();
        let output = sofi(&["--config".as_ref(), config.as_os_str()]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(
            stderr(&output),
            format!(
                "  × {} has no [dependencies] table\n  help: run sofi add <package> to add a library\n",
                config.display()
            )
        );
    }

    #[test]
    fn an_entry_without_a_source_says_what_to_set() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("sofi.toml");
        std::fs::write(&config, "[dependencies]\n\"@acme/ui\" = { output = \"ui.rs\" }\n").unwrap();
        let output = sofi(&["--config".as_ref(), config.as_os_str()]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("has neither path nor version"), "{}", stderr(&output));
    }

    #[test]
    fn help_screens_group_the_commands_and_show_examples() {
        let top = help(&["--help"]);
        let headings = ["GET A LIBRARY", "GENERATE", "SHIP", "CHECK", "LEARN MORE"];
        assert!(headings.iter().all(|heading| top.contains(heading)), "{top}");
        let generate = help(&["gen", "--help"]);
        assert!(generate.contains("$ sofi gen custom-elements.json"), "{generate}");
        assert!(generate.contains("`version`"), "{generate}");
        assert!(generate.contains("`?` one character"), "{generate}");
    }

    #[rstest::rstest]
    #[case::fetch(&["fetch", "--cache", "unused"])]
    fn a_config_that_is_a_folder_prints_why_it_cannot_be_read(#[case] args: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let output = bin()
            .args(args)
            .arg("--config")
            .arg(tmp.path())
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let said = stderr(&output);
        assert!(said.contains(&format!("cannot read {}", tmp.path().display())), "{said}");
        assert!(said.contains("is a directory"), "{said}");
    }

    #[test]
    fn removing_with_a_config_that_is_a_folder_says_why_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let output = bin()
            .args(["remove", "@acme/ui", "--config"])
            .arg(tmp.path())
            .current_dir(tmp.path())
            .output()
            .unwrap();
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains(&format!("cannot read {}", tmp.path().display())), "{said}");
        assert!(said.contains("is a directory"), "{said}");
        assert_eq!(stdout(&output), "");
    }

    #[rstest::rstest]
    #[case::told(&[], "wrote ")]
    #[case::quiet(&["-q"], "")]
    fn removing_the_last_entry_drops_its_pins_and_tells_the_write_unless_quiet(
        #[case] flags: &[&str],
        #[case] told: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("sofi.toml");
        std::fs::write(&config, KIT_ONLY).unwrap();
        let output = bin()
            .args(flags)
            .args(["remove", "kit", "--config"])
            .arg(&config)
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(
            stdout(&output),
            "- kit 1.0.0\nkit.rs is no longer generated; delete it if unused\n"
        );
        assert!(stderr(&output).starts_with(told), "{}", stderr(&output));
        assert!(!std::fs::read_to_string(&config).unwrap().contains("kit"));
    }

    #[test]
    fn removing_a_name_that_is_not_there_lists_the_entries_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("sofi.toml");
        std::fs::write(&config, KIT_ONLY).unwrap();
        let output = bin()
            .args(["remove", "nope", "--config"])
            .arg(&config)
            .current_dir(tmp.path())
            .output()
            .unwrap();
        let said = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{said}");
        assert!(said.contains("nope is not in [dependencies]"), "{said}");
        assert!(said.contains("the entries are kit"), "{said}");
        assert_eq!(std::fs::read_to_string(&config).unwrap(), KIT_ONLY);
    }

    #[test]
    fn removing_beside_a_broken_entry_warns_that_the_pins_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("sofi.toml");
        std::fs::write(
            &config,
            "[dependencies]\nkit = { path = \"p\", version = \"^1\", output = \"k.rs\" }\nicons = { version = \"^1.0.0\", output = \"i.rs\" }\n",
        ).unwrap();
        let output = bin()
            .args(["remove", "icons", "--config"])
            .arg(&config)
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(
            stdout(&output),
            format!(
                "warning: cannot prune the pins: {path}: the entry kit cannot be used\nhelp: fix the entry, then run sofi update\ni.rs is no longer generated; delete it if unused\n",
                path = config.display()
            )
        );
    }
}
