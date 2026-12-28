mod declarations;
mod property_diff;

use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use crate::support::{TestResult, stdout};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures").join(name)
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

fn generate(args: &[&OsStr]) -> io::Result<Output> {
    bin().arg("gen").args(args).arg("--cache").arg(fixture("cache")).output()
}

/// Whether the string at JSON `pointer` in `object` is `expected`.
fn has(object: &serde_json::Value, pointer: &str, expected: &str) -> bool {
    object.pointer(pointer).and_then(serde_json::Value::as_str) == Some(expected)
}

/// The JSON records written to stdout.
fn stdout_records(output: &Output) -> TestResult<Vec<serde_json::Value>> {
    Ok(stdout(output).lines().map(serde_json::from_str).collect::<Result<_, _>>()?)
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

/// `sofi gen --config {dir}/sofi.toml` with `[dependencies]` `entries` and
/// the extra `args`.
fn gen_config(dir: &Path, entries: &str, args: &[&OsStr]) -> io::Result<Output> {
    std::fs::write(dir.join("sofi.toml"), format!("[dependencies]\n{entries}"))?;
    bin()
        .args(["gen", "--config"])
        .arg(dir.join("sofi.toml"))
        .args(args)
        .arg("--cache")
        .arg(fixture("cache"))
        .output()
}

const KIT_ONLY: &str = "[dependencies]\nkit = { version = \"^1\", output = \"kit.rs\" }\n\n[pins]\nkit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";

const KIT_IN_METADATA: &str = "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\nkit = { version = \"^1\", output = \"kit.rs\" }\n\n[package.metadata.sofi.pins]\nkit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";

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

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::ffi::OsStrExt as _;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    use std::{
        ffi::OsStr,
        io,
        path::Path,
        process::{Command, Output},
    };

    use clap::Parser as _;

    use crate::{
        cli::{
            KIT_IN_METADATA, KIT_ONLY, bin, class, copy_dir, diff, fetch_in, fixture, gen_config,
            generate, has, library, stdout_records,
        },
        support::{stderr, stdout},
    };
    /// The stdout of `sofi` run with `args`.
    fn help(args: &[&str]) -> String {
        String::from_utf8(bin().args(args).output().unwrap().stdout).unwrap()
    }

    #[cfg(unix)]
    #[rstest::rstest]
    #[case::next_manifest(&["gen", "--manifest", "first.json", ""], &["second input.json", "./--config", "--output"], &["--config", "--manifest", "first.json"])]
    #[case::alias_and_prefix(&["-q", "generate", "--manifest", "first.json", "sec"], &["second input.json"], &["--output", "first.json"])]
    #[case::escaped_space(&["gen", "--manifest", "first.json", "second\\ i"], &["second input.json"], &["first.json"])]
    #[case::flag_prefix(&["gen", "--manifest", "first.json", "--"], &["--output", "--strip-prefix", "--loader"], &["--config", "--manifest", "second input.json"])]
    #[case::first_manifest(&["gen", "--manifest", ""], &["second input.json"], &["--output"])]
    #[case::after_backend(&["gen", "--manifest", "first.json", "--backend", ""], &["maud"], &["second input.json"])]
    #[case::config_manifest_prefix(&["gen", "--config", "sofi.toml", "--man"], &[], &["--manifest"])]
    #[case::config_flags(&["gen", "--config", "sofi.toml", "-"], &["--check", "--print-features", "--vscode-data", "--css-data", "--format"], &["-o", "--output", "--types", "--only", "--except", "--rename", "--strip-prefix", "--loader", "--layout", "--backend", "--config", "--manifest"])]
    #[case::config_alias(&["-q", "generate", "--config=sofi.toml", "--"], &["--check"], &["--config", "--manifest", "--output"])]
    #[case::config_format(&["gen", "--config", "sofi.toml", "--format", ""], &["json", "text"], &["--manifest"])]
    #[case::another_command(&["fetch", "--"], &["--config", "--manifest"], &["--output"])]
    fn bash_completes_manifest_paths_and_flags(
        #[case] words: &[&str],
        #[case] offered: &[&str],
        #[case] omitted: &[&str],
    ) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("first.json"), "").unwrap();
        std::fs::write(dir.path().join("--config"), "").unwrap();
        std::fs::write(dir.path().join("second input.json"), "").unwrap();
        std::fs::write(dir.path().join("completion"), help(&["completions", "bash"])).unwrap();
        let output = Command::new("bash")
            .current_dir(dir.path())
            .args([
                "--noprofile",
                "--norc",
                "-c",
                r#"
                source ./completion || exit 1
                callback=$(complete -p sofi | sed -n 's/.* -F \([^ ]*\).*/\1/p')
                COMP_WORDS=(sofi "$@")
                COMP_CWORD=$#
                "$callback" sofi "${COMP_WORDS[COMP_CWORD]}" "${COMP_WORDS[COMP_CWORD-1]}" || exit 1
                printf '%s\n' "${COMPREPLY[@]}"
            "#,
                "bash",
            ])
            .args(words)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let replies = stdout(&output);
        assert!(
            offered.iter().all(|word| replies.lines().any(|reply| reply == *word)),
            "{replies}"
        );
        assert!(
            omitted.iter().all(|word| replies.lines().all(|reply| reply != *word)),
            "{replies}"
        );
    }

    /// `sofi gen` of `input` fails with `head input`, a cause and the code's help.
    fn assert_fails_with(out: &Path, input: &Path, head: &str, code: &str) {
        let output = generate(&[
            OsStr::new("--manifest"),
            input.as_os_str(),
            OsStr::new("-o"),
            out.as_os_str(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let text = stderr(&output);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert_eq!(lines.first(), Some(&format!("  × {head} {}", input.display()).as_str()));
        assert!(lines.get(1).is_some_and(|line| line.starts_with("  ╰─▶ ")), "{text}");
        let help = sofi_core::diagnostics::lookup(code).unwrap().help;
        assert_eq!(lines[2], format!("  help: {help}"));
        assert_eq!(lines[3], format!("        Run `sofi explain {code}` for details."));
    }

    /// The JSON diagnostics `sofi gen` of `manifest` prints for `backend`, writing into `dir`.
    fn diagnostics_by(manifest: &Path, dir: &Path, backend: &str) -> Vec<serde_json::Value> {
        let out = dir.join(format!("{backend}.rs"));
        let output = generate(&[
            OsStr::new("--manifest"),
            manifest.as_os_str(),
            OsStr::new("-o"),
            out.as_os_str(),
            OsStr::new("--backend"),
            backend.as_ref(),
            OsStr::new("--format"),
            OsStr::new("json"),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        stdout_records(&output).unwrap()
    }

    /// `sofi gen` of the button manifest into `out` for `backend`, and the file it wrote.
    fn generated_by(out: &Path, backend: &str, flags: &[&str]) -> String {
        let file = out.join(format!("{backend}.rs"));
        let output = bin()
            .args(["gen", "--manifest"])
            .arg(fixture("button.json"))
            .arg("-o")
            .arg(&file)
            .args(["--backend", backend])
            .args(flags)
            .arg("--cache")
            .arg(fixture("cache"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        std::fs::read_to_string(file).unwrap()
    }

    /// The shoelace bindings generated with one selection option.
    fn generated_with(out: &Path, flag: &str, values: &[&str]) -> String {
        let file = out.join(format!("{}.rs", flag.trim_start_matches('-')));
        let output = bin()
            .args(["gen", "--manifest"])
            .arg(fixture("shoelace-2.20.1.json"))
            .arg("-o")
            .arg(&file)
            .arg(flag)
            .args(values)
            .arg("--cache")
            .arg(fixture("cache"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        std::fs::read_to_string(file).unwrap()
    }

    #[test]
    fn several_manifests_write_one_file_each() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let output = generate(&[
            OsStr::new("--manifest"),
            fixture("button.json").as_os_str(),
            fixture("named.json").as_os_str(),
            OsStr::new("-o"),
            out.as_os_str(),
        ])
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(out.join("button.rs").is_file() && out.join("named.rs").is_file());
    }

    #[test]
    fn file_output_with_several_manifests_fails_with_its_cause() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("x.rs");
        let output = generate(&[
            OsStr::new("--manifest"),
            fixture("button.json").as_os_str(),
            fixture("named.json").as_os_str(),
            OsStr::new("-o"),
            target.as_os_str(),
        ])
        .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            stderr(&output).lines().collect::<Vec<_>>(),
            [
                "  × cannot generate from the flags given".to_owned(),
                format!(
                    "  ╰─▶   × the output {} is one file but 2 manifests are given",
                    target.display()
                ),
                "        help: Use a directory output or pass only one manifest.".to_owned(),
                "              Run `sofi explain SOFI0952` for details.".to_owned(),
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
        assert_fails_with(out, &bad, "cannot parse the manifest", "SOFI0506");
        assert_fails_with(out, &out.join("missing.json"), "cannot read", "SOFI0500");
    }

    #[test]
    fn check_reports_drift_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("button.rs");
        let button = fixture("button.json");
        let base = ["--manifest".as_ref(), button.as_os_str(), "-o".as_ref(), file.as_os_str()];
        let run = |extra: &[&OsStr]| generate(&[base.as_slice(), extra].concat());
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
                "  × cannot place {:?}\n  ╰─▶ {} exists and was not written by sofi; move it or pick another path\n  help: Keep the existing file and choose a different output path.\n        Run `sofi explain SOFI0518` for details.\n",
                "button.rs",
                file.display()
            )
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "// mine\n");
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
        let discovered = generate(&[
            "--manifest".as_ref(),
            manifest.as_os_str(),
            "-o".as_ref(),
            dir.as_os_str(),
            "-q".as_ref(),
        ])
        .unwrap();
        assert!(discovered.status.success(), "{}", stderr(&discovered));
        let explicit = dir.join("explicit.rs");
        let explicit_types = generate(&[
            "--manifest".as_ref(),
            manifest.as_os_str(),
            "-o".as_ref(),
            explicit.as_os_str(),
            "--types".as_ref(),
            fixture("lion/dist-types").as_os_str(),
            "-q".as_ref(),
        ])
        .unwrap();
        assert!(explicit_types.status.success(), "{}", stderr(&explicit_types));
        assert_eq!(
            std::fs::read_to_string(dir.join("ui.rs")).unwrap(),
            std::fs::read_to_string(explicit).unwrap()
        );
    }

    #[test]
    fn fetch_reads_the_npmrc_beside_the_config() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        std::fs::create_dir(&app).unwrap();
        std::fs::write(
            app.join("sofi.toml"),
            format!(
                "[dependencies]\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{}\" }}\n",
                crate::support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap()
            ),
        )
        .unwrap();
        std::fs::write(app.join(".npmrc"), "registry=http://127.0.0.1:1/\n").unwrap();

        let output = bin()
            .args(["fetch", "--config", "app/sofi.toml", "--cache"])
            .arg(tmp.path().join("cache"))
            .env("HOME", tmp.path())
            .current_dir(tmp.path())
            .output()
            .unwrap();

        assert!(stderr(&output).contains("127.0.0.1:1"), "{}", stderr(&output));
    }

    #[test]
    fn fetch_without_a_cache_directory_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            format!(
                "[dependencies]\n[pins]\nlit = {{ version = \"3.3.1\", integrity = \"{}\" }}\n",
                crate::support::tarball_integrity("lit/lit-3.3.1.tgz").unwrap()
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

    #[rstest::rstest]
    #[case::empty_pins(Some("[dependencies]\n"), 0, "", "")]
    #[case::missing_config(None, 2, "", "sofi.toml does not exist")]
    fn fetch_edge_configs_produce_expected_output(
        #[case] config: Option<&str>,
        #[case] code: i32,
        #[case] out_text: &str,
        #[case] err_substr: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        if let Some(text) = config {
            std::fs::write(tmp.path().join("sofi.toml"), text).unwrap();
        }
        let output = fetch_in(tmp.path()).unwrap();
        assert_eq!(output.status.code(), Some(code), "{}", stderr(&output));
        assert_eq!(stdout(&output), out_text);
        assert!(stderr(&output).contains(err_substr), "{}", stderr(&output));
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
        let stderr = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains("cannot use the entry kit of sofi.toml"), "{stderr}");
        assert!(stderr.contains("names other, not kit"), "{stderr}");
    }

    #[test]
    fn warnings_one_line_each_even_when_quiet() {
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
        let loud = generate(&[
            "--manifest".as_ref(),
            manifest.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
        ])
        .unwrap();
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
        let json = generate(&[
            "--manifest".as_ref(),
            manifest.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        assert_eq!(json.status.code(), Some(0));
        assert_eq!(stderr(&json), "");
        let objects = stdout_records(&json).unwrap();
        assert_eq!(objects.len(), 2, "{objects:?}");
        assert!(objects.iter().any(|object| has(object, "/kind", "warn")
            && has(object, "/code", "SOFI0602")
            && has(object, "/help", "Keep one declaration per tag in the manifest.")
            && has(object, "/diagnostic/kind", "duplicate_tag")
            && has(object, "/diagnostic/tag", "x-a")));
        let manifest_path = manifest.to_str().ok_or("manifest path is not UTF-8").unwrap();
        assert!(objects.iter().any(|object| has(
            object,
            "/diagnostic/kind",
            "invalid_package_json"
        ) && has(object, "/manifest", manifest_path)
            && has(object, "/code", "SOFI0601")
            && has(object, "/help", "Fix the reported package.json and rerun generation.")));
        let quiet = generate(&[
            "--manifest".as_ref(),
            manifest.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--quiet".as_ref(),
        ])
        .unwrap();
        assert!(quiet.status.success());
        assert_eq!(stderr(&quiet), stderr(&loud));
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
        assert!(dioxus.iter().all(|object| !has(object, "/kind", "warn")), "{dioxus:?}");
    }

    #[cfg(unix)]
    #[test]
    fn standalone_jobs_share_one_formatter_and_only_fall_back_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            concat!(
                "[dependencies]\n",
                "a = { path = 'a', output = 'out/a', layout = 'modules', backend = 'leptos' }\n",
                "b = { path = 'b', output = 'out/b.rs', backend = 'dioxus' }\n",
            ),
        )
        .unwrap();
        let formatter = dir.join("rustfmt");
        std::fs::write(&formatter, "#!/bin/sh\necho called >> calls\nexit 1\n").unwrap();
        std::fs::set_permissions(&formatter, std::fs::Permissions::from_mode(0o700)).unwrap();
        let run =
            || bin().current_dir(dir).env("PATH", dir).args(["gen", "--cache", "cache"]).output();
        let failed = run().unwrap();
        assert_eq!(failed.status.code(), Some(2), "{}", stderr(&failed));
        assert!(stderr(&failed).contains("cannot format generated Rust"));
        assert!(!dir.join("out").exists());
        assert_eq!(std::fs::read_to_string(dir.join("calls")).unwrap(), "called\n");

        std::fs::remove_file(formatter).unwrap();
        let fallback = run().unwrap();
        assert!(fallback.status.success(), "{}", stderr(&fallback));
        let leptos = std::fs::read_to_string(dir.join("out/a/mod.rs")).unwrap();
        let dioxus = std::fs::read_to_string(dir.join("out/b.rs")).unwrap();
        assert!(leptos.contains("view!") && dioxus.contains("rsx!"));
        assert!(
            [leptos, dioxus]
                .iter()
                .all(|code| !code.contains("__sofi_body_") && !code.contains("rustfmt::skip"))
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
        let output = generate(&["--config".as_ref(), dir.join("sofi.toml").as_os_str()]).unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(dir.join("out/a.rs").is_file());
        assert!(std::fs::read_to_string(dir.join("out/b.rs")).unwrap().contains("maud::Render"));
    }

    #[rstest::rstest]
    #[case::single_file("out/mod.rs", "out/mod.rs")]
    #[case::file_per_manifest("out", "out/_mod.rs")]
    fn file_layout_leaves_adjacent_generated_files_alone(
        #[case] target: &str,
        #[case] generated: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "mod", &fixture("button.json")).unwrap();
        let run = |manifest: &Path, destination: &str, extra: &[&str]| {
            bin()
                .current_dir(dir)
                .args(["gen", "--manifest"])
                .arg(manifest)
                .args(["-o", destination])
                .args(extra)
                .output()
        };
        let manifest = Path::new("mod/custom-elements.json");
        let initial = run(manifest, target, &[]).unwrap();
        assert!(initial.status.success(), "{}", stderr(&initial));
        let neighbor = dir.join("out/neighbor.rs");
        let first = run(&fixture("named.json"), "out/neighbor.rs", &[]).unwrap();
        assert!(first.status.success(), "{}", stderr(&first));
        let expected = std::fs::read(&neighbor).unwrap();
        for extra in [&["--check"][..], &[]] {
            let output = run(manifest, target, extra).unwrap();
            assert!(output.status.success(), "{}", stderr(&output));
            assert_eq!(std::fs::read(&neighbor).unwrap(), expected);
            assert!(dir.join(generated).is_file());
        }
    }

    #[rstest::rstest]
    fn split_layout_checks_then_removes_a_stale_module(
        #[values("modules", "features")] layout: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let run = |extra: &[&str]| {
            bin()
                .current_dir(dir)
                .args(["gen", "--manifest"])
                .arg(fixture("dependent.json"))
                .args(["-o", "out", "--layout", layout])
                .args(extra)
                .output()
        };
        let first = run(&[]).unwrap();
        assert!(first.status.success(), "{}", stderr(&first));
        let stale = dir.join("out/xa.rs");
        let index = dir.join("out/mod.rs");
        let manual = dir.join("out/manual.rs");
        std::fs::write(&manual, "// handwritten").unwrap();
        let (old_module, old_index) =
            (std::fs::read(&stale).unwrap(), std::fs::read(&index).unwrap());
        let check = run(&["--except", "x-a", "--check"]).unwrap();
        assert_eq!(check.status.code(), Some(1), "{}", stderr(&check));
        assert_eq!(std::fs::read(&stale).unwrap(), old_module);
        assert_eq!(std::fs::read(&index).unwrap(), old_index);
        let write = run(&["--except", "x-a"]).unwrap();
        assert!(write.status.success(), "{}", stderr(&write));
        assert!(!stale.exists());
        assert_ne!(std::fs::read(&index).unwrap(), old_index);
        assert_eq!(std::fs::read_to_string(manual).unwrap(), "// handwritten");
        assert!(run(&["--except", "x-a", "--check"]).unwrap().status.success());
    }

    #[cfg(unix)]
    #[test]
    fn entries_whose_outputs_alias_through_a_directory_link_fail_before_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        std::fs::create_dir(dir.join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.join("alias")).unwrap();
        let output = gen_config(
            dir,
            "a = { path = 'a', output = 'real/out.rs' }\nb = { path = 'b', output = 'alias/out.rs' }",
            &[],
        ).unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("the entries a and b both write"));
        assert!(!dir.join("real/out.rs").exists());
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
        assert_eq!(text.matches("SOFI0517").count(), 1, "{text}");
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

    #[rstest::rstest]
    #[case::leading_dot("src/ui.rs", "file", "./src/ui.rs")]
    #[case::parent("src/ui.rs", "file", "out/../src/ui.rs")]
    #[case::case("src/ui.rs", "file", "src/UI.rs")]
    #[case::directory_in_other_spelling("src/kit", "modules", "./src/Kit/extra.rs")]
    fn differently_spelled_outputs_overlap(
        #[case] first: &str,
        #[case] layout: &str,
        #[case] second: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        let output = gen_config(
            dir,
            &format!(
                "a = {{ path = \"a\", output = \"{first}\", layout = \"{layout}\" }}\nb = {{ path = \"b\", output = \"{second}\" }}\n"
            ),
            &[],
        )
        .unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("the entries a and b both write"), "{}", stderr(&output));
    }

    #[rstest::rstest]
    #[case::file_alias("--vscode-data", "unused/../UI.rs", "ui.rs", "file")]
    #[case::root_as_file("--css-data", "src", "src/ui.rs", "file")]
    #[case::module("--css-data", "src/gen/mod.rs", "src/gen", "modules")]
    #[case::features("--vscode-data", "src/./gen/button.rs", "src/gen", "features")]
    #[case::file_per_manifest("--css-data", "modules/a.rs", "modules", "file")]
    fn editor_collision_preserves_every_output(
        #[case] flag: &str,
        #[case] editor: &str,
        #[case] target: &str,
        #[case] layout: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        library(dir, "b", &fixture("named.json")).unwrap();
        std::fs::create_dir_all(dir.join("src/gen")).unwrap();
        let module = dir.join("src/gen/mod.rs");
        let saved = "// Generated by sofi from earlier. Do not edit.\n";
        std::fs::write(&module, saved).unwrap();
        let editor = dir.join(editor);
        let explicit = bin()
            .current_dir(dir)
            .args(["gen", "--manifest", "a/custom-elements.json", "-o", target])
            .args(["--layout", layout, flag])
            .arg(&editor)
            .output()
            .unwrap();
        assert_eq!(explicit.status.code(), Some(2), "{}", stderr(&explicit));
        assert!(stderr(&explicit).contains("overlaps --output"), "{}", stderr(&explicit));
        let config = gen_config(
            dir,
            &format!("a = {{ path = 'a', output = '{target}', layout = '{layout}' }}\nb = {{ path = 'b', output = 'other.rs' }}"),
            &[flag.as_ref(), editor.as_os_str()],
        ).unwrap();
        assert_eq!(config.status.code(), Some(2), "{}", stderr(&config));
        assert!(stderr(&config).contains("overlaps a"), "{}", stderr(&config));
        assert!(stderr(&explicit).contains("SOFI0956") && stderr(&config).contains("SOFI0956"));
        assert_eq!(std::fs::read_to_string(module).unwrap(), saved);
        let untouched = ["other.rs", "ui.rs", "modules", "src/ui.rs", "src/gen/button.rs"];
        assert!(untouched.iter().all(|name| !dir.join(name).exists()));
    }

    #[rstest::rstest]
    fn editor_collision_between_flags_preserves_rust(
        #[values(&["--config", "sofi.toml"][..], &["--manifest", "a/custom-elements.json", "-o", "out.rs"][..])]
        mode: &[&str],
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "a", &fixture("button.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\na = { path = 'a', output = 'out.rs' }",
        )
        .unwrap();
        let editor = dir.join("data.json");
        std::fs::write(&editor, "saved").unwrap();
        let output = bin()
            .current_dir(dir)
            .arg("gen")
            .args(mode)
            .args(["--vscode-data", "data.json", "--css-data"])
            .arg(dir.join("unused/../DATA.json"))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(stderr(&output).contains("overlaps --vscode-data"), "{}", stderr(&output));
        assert_eq!(std::fs::read_to_string(editor).unwrap(), "saved");
        assert!(!dir.join("out.rs").exists());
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
        assert!(text.find("--only").unwrap() < text.find("--backend").unwrap(), "{text}");
        assert_eq!(text.matches("SOFI0957").count(), 2, "{text}");
        let output =
            gen_config(dir, entries, &["-o".as_ref(), dir.join("x.rs").as_os_str()]).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("--output"), "{}", stderr(&output));
        assert!(!dir.join("a.rs").exists());
    }

    #[test]
    fn editor_custom_data_for_vscode() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let (html, css) = (out.join("html.json"), out.join("css.json"));
        let output = generate(&[
            "--manifest".as_ref(),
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
        let output = generate(&[
            "--manifest".as_ref(),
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
    fn diff_classifies_changes_and_fails_on_major() {
        let old = fixture("diff-old.json");
        let new = fixture("diff-new.json");
        let diff = |extra: &[&str]| bin().arg("diff").args([&old, &new]).args(extra).output();
        let output = diff(&[]).unwrap();
        assert_eq!(output.status.code(), Some(1));
        let text = stdout(&output);
        let expected = [
            "major <x-button> attribute `label` removed",
            "major <x-button> attribute `size` type `f64` → `String`",
            "major <x-button> attribute `variant` variant \"danger\" removed",
            "minor <x-button> attribute `variant` variant \"neutral\" added",
            "minor <x-button> attribute `pill` added",
            "major <x-button> slot `prefix` removed",
            "minor <x-button> slot `suffix` added",
            "minor <x-new> element added",
            "major <x-old> element removed",
        ];
        let missing: Vec<&str> =
            expected.into_iter().filter(|line| !text.lines().any(|l| l == *line)).collect();
        assert_eq!(missing, Vec::<&str>::new(), "missing lines in:\n{text}");
        let additive = diff(&["--only", "x-new", "--format", "json"]).unwrap();
        assert!(additive.status.success());
        assert_eq!(
            stdout(&additive).trim(),
            r#"{"kind":"change","magnitude":"minor","tag":"x-new","change":"element added"}"#
        );
        let typo = diff(&["--only", "typo-*"]).unwrap();
        assert_eq!(typo.status.code(), Some(2));
        assert!(stderr(&typo).contains("--only"), "{}", stderr(&typo));
    }

    #[rstest::rstest]
    #[case::diff(&["diff", "empty.json", "empty.json"], "SOFI0511")]
    #[case::lint(&["lint", "--manifest", "empty.json", "lint/page.html"], "SOFI0510")]
    fn empty_manifests_are_empty_selections_only_for_diff(
        #[case] args: &[&str],
        #[case] code: &str,
    ) {
        let output =
            bin().current_dir(fixture("")).args(args).args(["--format", "json"]).output().unwrap();
        assert_eq!(json_error(&output)["code"], code);
    }

    #[test]
    fn diff_names_the_manifest_it_cannot_read_and_why() {
        let output = bin()
            .arg("diff")
            .args([fixture("diff-old.json"), fixture("missing.json")])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let stderr = stderr(&output);
        assert!(stderr.contains("missing.json"), "{stderr}");
        let why = std::fs::read(fixture("missing.json")).err().map(|error| error.to_string());
        assert!(why.is_some_and(|why| stderr.contains(&why)), "{stderr}");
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
    fn lint_prints_errors_and_fails() {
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

    #[cfg(unix)]
    #[test]
    fn a_missing_file_to_lint_is_said_as_the_os_says_it() {
        let output = bin()
            .arg("lint")
            .arg("--manifest")
            .arg(fixture("button.json"))
            .arg("missing.html")
            .output()
            .unwrap();
        assert_eq!(
            stderr(&output),
            "  × cannot read missing.html\n  ╰─▶ No such file or directory (os error 2)\n  help: Check that the path names a readable file and that you can enter its parent directories.\n        Run `sofi explain SOFI0100` for details.\n"
        );
    }

    #[test]
    fn lint_json_identifies_markup_findings() {
        let page = fixture("lint/page.html");
        let output = bin()
            .arg("lint")
            .arg("--manifest")
            .arg(fixture("button.json"))
            .args(["--format", "json"])
            .arg(&page)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(stderr(&output), "");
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
                "code": "SOFI0701",
                "help": "Check the tag spelling, selected manifests and rename rules.",
            })
        );
    }

    #[test]
    fn lint_uses_libraries_from_sofi_toml_and_custom_config() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "sl-ui", &fixture("button.json")).unwrap();
        library(dir, "kit-ui", &fixture("sync-kit/dist/custom-elements.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\n\
             sl-ui = { path = \"sl-ui\", output = \"src/sl.rs\" }\n\
             kit-ui = { path = \"kit-ui\", rename = [\"x-*=acme-*\"] }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("clean.html"),
            "<sl-button></sl-button><acme-button></acme-button>\n",
        )
        .unwrap();
        std::fs::write(dir.join("bad.html"), "<sl-buton></sl-buton>\n<acme-buton></acme-buton>\n")
            .unwrap();

        let clean = bin().args(["lint", "clean.html"]).current_dir(dir).output().unwrap();
        assert_eq!(clean.status.code(), Some(0), "{}", stderr(&clean));
        assert_eq!(stdout(&clean), "");

        let bad = bin().args(["lint", "bad.html"]).current_dir(dir).output().unwrap();
        assert_eq!(bad.status.code(), Some(1), "{}", stderr(&bad));
        let bad_out = stdout(&bad);
        assert!(
            bad_out.contains("bad.html:1: unknown element <sl-buton> (did you mean <sl-button>?)"),
            "{bad_out}"
        );
        assert!(
            bad_out
                .contains("bad.html:2: unknown element <acme-buton> (did you mean <acme-button>?)"),
            "{bad_out}"
        );

        // `--config <path>` loads libraries relative to that config file.
        let custom = bin()
            .arg("lint")
            .arg("--config")
            .arg(dir.join("sofi.toml"))
            .arg(dir.join("clean.html"))
            .output()
            .unwrap();
        assert_eq!(custom.status.code(), Some(0), "{}", stderr(&custom));

        // `--manifest` overrides `sofi.toml` and conflicts with explicit `--config`.
        let override_out = bin()
            .arg("lint")
            .arg("--manifest")
            .arg(fixture("button.json"))
            .arg(dir.join("bad.html"))
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(override_out.status.code(), Some(1));
        assert!(stdout(&override_out).contains("<sl-buton>"), "{}", stdout(&override_out));
        assert!(!stdout(&override_out).contains("<acme-buton>"), "{}", stdout(&override_out));

        let conflict = bin()
            .args(["lint", "--manifest", "a.json", "--config", "sofi.toml", "clean.html"])
            .current_dir(dir)
            .output()
            .unwrap();
        assert_eq!(conflict.status.code(), Some(2));
        assert!(stderr(&conflict).contains("cannot be used with"), "{}", stderr(&conflict));
    }

    #[test]
    fn split_keeps_files_sofi_did_not_generate() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let button = fixture("button.json");
        let base = [
            "--manifest".as_ref(),
            button.as_os_str(),
            "-o".as_ref(),
            out.as_os_str(),
            "--layout".as_ref(),
            "modules".as_ref(),
        ];
        let run = |extra: &[&OsStr]| generate(&[base.as_slice(), extra].concat());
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
        let output = generate(&[
            "--manifest".as_ref(),
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            "--rename".as_ref(),
            "sl-button=ui-button".as_ref(),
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
    fn strip_prefix_preserves_tags_and_reports_unavailable_names() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("kit.rs");
        let default = generated_with(tmp.path(), "--only", &["sl-button"]);
        assert!(default.contains("pub struct SlButton("));
        let shortened = bin()
            .args(["gen", "--manifest"])
            .arg(fixture("shoelace-2.20.1.json"))
            .args(["--only", "sl-button", "sl-option", "--strip-prefix", "sl-", "-o"])
            .arg(&file)
            .arg("--cache")
            .arg(fixture("cache"))
            .output()
            .unwrap();
        assert!(shortened.status.success(), "{}", stderr(&shortened));
        assert!(
            stderr(&shortened)
                .contains(r#"cannot shorten <sl-option> to "Option", keeping SlOption"#),
            "{}",
            stderr(&shortened)
        );
        let code = std::fs::read_to_string(file).unwrap();
        assert!(code.contains("pub struct Button("));
        assert!(code.contains("pub struct SlOption("));
        assert!(code.contains(r#"self.0.write_to(f, "<sl-button", "</sl-button>")"#));
    }

    #[test]
    fn a_rename_onto_another_tag_fails_naming_both_and_the_rule() {
        let tmp = tempfile::tempdir().unwrap();
        let output = generate(&[
            "--manifest".as_ref(),
            fixture("dependent.json").as_os_str(),
            "-o".as_ref(),
            tmp.path().join("x.rs").as_os_str(),
            "--rename".as_ref(),
            "x-a=x-b".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(
            stderr(&output)
                .contains("<x-a> and <x-b> both become <x-b> by the rename \"x-a\" = \"x-b\""),
            "{}",
            stderr(&output)
        );
    }

    #[test]
    fn bad_flags_are_reported_together() {
        let tmp = tempfile::tempdir().unwrap();
        let output = generate(&[
            "--manifest".as_ref(),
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
        assert!(text.find("SOFI0952").unwrap() < text.find("SOFI0530").unwrap(), "{text}");
        let heads = text.lines().filter(|line| *line == "  × cannot generate from the flags given");
        let causes = text.lines().filter(|line| line.starts_with("  ╰─▶ "));
        assert_eq!((heads.count(), causes.count(), text.lines().count()), (2, 2, 10), "{text}");
    }

    #[test]
    fn config_keys_mirror_the_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "shoelace", &fixture("shoelace-2.20.1.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\nshoelace = { path = \"shoelace\", output = \"out\", layout = \"modules\", only = [\"sl-*\"], except = [\"sl-icon\"], rename = [\"sl-*=acme-*\"], strip-prefix = \"sl-\" }\n",
        ).unwrap();
        let output =
            generate(&["--config".as_ref(), dir.join("sofi.toml").as_os_str(), "-q".as_ref()])
                .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(dir.join("out/mod.rs").is_file());
        let button = std::fs::read_to_string(dir.join("out/button.rs")).unwrap();
        assert!(
            button.contains("pub struct Button(") && button.contains("acme-button"),
            "{button}"
        );
        assert!(!dir.join("out/icon.rs").exists());
        let checked =
            generate(&["--config".as_ref(), dir.join("sofi.toml").as_os_str(), "--check".as_ref()])
                .unwrap();
        assert!(checked.status.success(), "{}", stderr(&checked));
    }

    #[rstest::rstest]
    #[case::text_flags(false, false, "[features]", false)]
    #[case::text_config(true, false, "sl-button", false)]
    #[case::json_flags(false, true, "sl-button", true)]
    fn print_features_reports_feature_table_across_modes(
        #[case] from_config: bool,
        #[case] json: bool,
        #[case] expected_text: &str,
        #[case] check_json_objects: bool,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let output = if from_config {
            library(tmp.path(), "kit", &fixture("button.json")).unwrap();
            gen_config(
                tmp.path(),
                r#"kit = { path = "kit", output = "out", layout = "features" }"#,
                &["--print-features".as_ref()],
            )
        } else {
            let elements = tmp.path().join("elements");
            let format = if json { "json" } else { "text" };
            generate(&[
                OsStr::new("--manifest"),
                fixture("button.json").as_os_str(),
                OsStr::new("-o"),
                elements.as_os_str(),
                OsStr::new("--layout"),
                OsStr::new("features"),
                OsStr::new("--print-features"),
                OsStr::new("--format"),
                OsStr::new(format),
            ])
        }
        .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let text = stdout(&output);
        assert!(text.contains(expected_text), "{text}");
        if check_json_objects {
            let objects = stdout_records(&output).unwrap();
            let table = serde_json::json!({"kind": "features", "features": {"sl-button": []}});
            assert!(objects.contains(&table), "{objects:?}");
            assert!(objects.iter().any(|object| has(object, "/kind", "write")));
        }
    }

    #[test]
    fn json_lines_of_a_run_are_the_files_written_on_stdout() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("button.rs");
        let output = generate(&[
            "--manifest".as_ref(),
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(stderr(&output), "");
        let objects = stdout_records(&output).unwrap();
        assert_eq!(objects.iter().filter(|object| has(object, "/kind", "write")).count(), 1);
        assert!(file.exists());
    }

    #[test]
    fn check_json_lines_are_the_effects() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("button.rs");
        let output = generate(&[
            "--manifest".as_ref(),
            fixture("button.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            "--check".as_ref(),
            "--format".as_ref(),
            "json".as_ref(),
        ])
        .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let objects = stdout_records(&output).unwrap();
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
        let output = generate(&["--config".as_ref(), config.as_os_str()]).unwrap();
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
                "        help: Use a directory output for the modules and features layouts."
                    .to_owned(),
                "              Run `sofi explain SOFI0530` for details.".to_owned(),
                String::new(),
                format!("  × cannot use the entry c of {}", config.display()),
                format!("  ╰─▶   × {} names a, not c", dir.join("a/package.json").display()),
                "        help: Match the dependency key to the name in the intended package.json."
                    .to_owned(),
                "              Run `sofi explain SOFI0527` for details.".to_owned(),
                String::new(),
            ],
            "{text}"
        );
    }

    #[test]
    fn explain_works_without_a_valid_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sofi.toml"), "[broken").unwrap();
        let output =
            bin().current_dir(dir.path()).args(["-q", "explain", "SOFI0001"]).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stderr(&output), "");
        let text = stdout(&output);
        let entry = sofi_core::diagnostics::lookup("SOFI0001").unwrap();
        let parts = [
            entry.code,
            entry.title,
            entry.explanation,
            entry.help,
            entry.incorrect,
            entry.correct,
        ];
        assert!(parts.iter().chain(entry.related).all(|part| text.contains(part)), "{text}");
    }

    #[rstest::rstest]
    #[case::unknown("SOFI9999")]
    #[case::case_sensitive("sofi0001")]
    #[case::sensitive("https://user:secret@example.com")]
    fn explain_rejects_unknown_codes_without_echoing_input(#[case] code: &str) {
        let output = bin().args(["explain", code]).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let text = stderr(&output);
        assert!(text.contains("SOFI0002") && text.contains("sofi explain --list"), "{text}");
        assert!(!text.contains(code));
    }

    #[rstest::rstest]
    #[case::missing(&["explain"])]
    #[case::conflict(&["explain", "--list", "SOFI0001"])]
    #[case::global(&["-v", "explain", "--list", "-q"])]
    fn explain_syntax_errors_keep_clap_usage(#[case] args: &[&str]) {
        let output = bin().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = stderr(&output);
        assert!(text.contains("SOFI0001") && text.contains("Usage: sofi explain"), "{text}");
    }

    #[test]
    fn explain_lists_the_catalog_in_order() {
        let output = bin().args(["explain", "--list", "--verbose"]).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stderr(&output), "");
        let expected =
            sofi_core::diagnostics::entries().map(|e| format!("{}  {}", e.code, e.title));
        assert!(stdout(&output).lines().eq(expected));

        let json = bin().args(["explain", "--list", "--format", "json"]).output().unwrap();
        assert_eq!(json.status.code(), Some(0));
        assert!(
            stdout_records(&json).unwrap().into_iter().eq(sofi_core::diagnostics::entries()
                .map(|entry| serde_json::json!({"code": entry.code, "title": entry.title})))
        );
    }

    #[test]
    fn explain_prints_a_single_json_article() {
        let entry = sofi_core::diagnostics::lookup("SOFI0001").unwrap();
        let output = bin().args(["explain", "--format", "json", entry.code]).output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(stderr(&output), "");
        assert_eq!(
            stdout_records(&output).unwrap(),
            [serde_json::json!({
                "code": entry.code, "title": entry.title, "help": entry.help,
                "explanation": entry.explanation, "incorrect": entry.incorrect,
                "correct": entry.correct, "related": entry.related,
            })]
        );
    }

    #[test]
    fn explain_reports_unknown_codes_as_json_on_stderr() {
        let output = bin().args(["explain", "--format", "json", "bad"]).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert!(has(&error, "/code", "SOFI0002") && has(&error, "/kind", "error"));
        assert!(error["help"].as_str().unwrap().contains("sofi explain --list"));
    }

    #[rstest::rstest]
    #[case::root(&["help"], "explain")]
    #[case::help(&["help", "explain"], "--list")]
    #[case::version(&["--version"], env!("CARGO_PKG_VERSION"))]
    #[case::completions(&["completions", "bash"], "explain")]
    #[case::manual(&["man", "explain"], ".TH sofi-explain 1")]
    fn explain_keeps_help_and_tooling_in_sync(#[case] args: &[&str], #[case] marker: &str) {
        let output = bin().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(stderr(&output), "");
        assert!(stdout(&output).contains(marker));
    }

    #[test]
    fn explain_hint_preserves_registry_redaction() {
        let output = bin()
            .args(["add", "@acme/kit", "--registry", "https://user:secret@registry.example"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let text = stderr(&output);
        assert!(text.contains("--registry <URL>") && text.contains("SOFI0259"));
        assert!(
            text.contains("Usage: sofi add") && text.contains("put a token in .npmrc"),
            "{text}"
        );
        assert!(!text.contains("secret"));
    }

    #[rstest::rstest]
    #[case::extra(&["explain", "SOFI0001", "https://user:secret@example.com"])]
    #[case::invalid_format(&["explain", "--list", "--format", "https://user:secret@example.com"])]
    #[case::query(&["explain", "--list", "--format", "https://example.com/?token=secret"])]
    #[case::relative(&["explain", "--list", "--format", "//user:secret@example.com"])]
    #[case::opaque(&["explain", "--list", "--format", "ci:secret@example.com"])]
    #[case::suggestion(&["explain", "--https://user:secret@example.com"])]
    #[case::manual(&["man", "https://user:secret@example.com"])]
    fn explain_syntax_errors_hide_url_credentials(#[case] args: &[&str]) {
        let output = bin().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = stderr(&output);
        assert!(text.contains("SOFI0001") && !text.contains("secret"), "{text}");
    }

    #[test]
    fn explain_execution_hint_starts_on_a_new_line() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let output = bin().args(["man", "--dir"]).arg(file.path()).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let text = stderr(&output);
        assert!(text.contains("\nRun `sofi explain SOFI0003`"), "{text}");
    }

    #[test]
    fn explain_execution_errors_hide_url_credentials() {
        let output = bin().args(["new", "https://user:secret@example.com"]).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = stderr(&output);
        assert!(text.contains("SOFI0958") && !text.contains("secret"), "{text}");
    }

    fn listed_commands(top: &str) -> Vec<&str> {
        top.lines()
            .skip_while(|line| *line != "Commands:")
            .skip(1)
            .take_while(|line| !line.is_empty())
            .filter_map(|line| line.split_whitespace().next())
            .collect()
    }

    #[rstest::rstest]
    #[case::short("-h")]
    #[case::long("--help")]
    fn root_help_lists_only_the_main_commands(#[case] flag: &str) {
        let top = help(&[flag]);
        assert!(top.contains("`sofi help`"), "{top}");
        let main = ["new", "init", "add", "remove", "update", "sync", "build", "lint"];
        assert_eq!(listed_commands(&top), main);
    }

    #[test]
    fn help_screens_list_the_commands_and_show_examples() {
        let top = help(&["help"]);
        let listed = listed_commands(&top);
        assert!(
            sofi_cli::cli::binary_command()
                .get_subcommands()
                .all(|command| listed.contains(&command.get_name())),
            "{top}"
        );
        let headings = ["Commands:", "Options:", "Examples:", "Documentation:"];
        assert!(headings.iter().all(|heading| top.contains(heading)), "{top}");
        let generate = help(&["gen", "--help"]);
        assert!(generate.contains("$ sofi gen --manifest custom-elements.json"), "{generate}");
        assert!(generate.contains("`version`"), "{generate}");
        assert!(generate.contains("`?` one character"), "{generate}");
    }

    const SYNTAX_HINT: &str = "Run `sofi explain SOFI0001` for more information.\n";

    #[rstest::rstest]
    #[case::quiet(&["-q", "gen", "--quiet"], "--quiet")]
    #[case::verbose(&["-v", "gen", "-v"], "--verbose")]
    #[case::generate_alias(&["--verbose", "generate", "-v"], "--verbose")]
    #[case::before_help(&["-q", "gen", "-q", "--help"], "--quiet")]
    #[case::missing_required_name(&["-v", "remove", "-v"], "--verbose")]
    fn repeated_global_flags_fail_before_io(#[case] args: &[&str], #[case] flag: &str) {
        let args = args.iter().copied().chain(["--config", "missing.toml"]);
        let error = sofi_cli::Cli::try_parse_from(core::iter::once("sofi").chain(args.clone()))
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
        let output = bin().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let text = stderr(&output);
        assert_eq!(text, format!("{error}{SYNTAX_HINT}"));
        assert!(text.contains(&format!("'{flag}' cannot be used multiple times")), "{text}");
    }

    #[rstest::rstest]
    #[case::quiet_first(&["-q", "remove", "-v"], "'--quiet' cannot be used with '--verbose'")]
    #[case::verbose_first(&["-v", "remove", "-q"], "'--verbose' cannot be used with '--quiet'")]
    fn mixed_global_flags_fail_before_required_arguments(
        #[case] args: &[&str],
        #[case] text: &str,
    ) {
        let error =
            sofi_cli::Cli::try_parse_from(core::iter::once("sofi").chain(args.iter().copied()))
                .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
        let output = bin().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stderr(&output), format!("{error}{SYNTAX_HINT}"));
        assert!(error.to_string().contains(text));
    }

    #[rstest::rstest]
    #[case::before(&["--quiet", "generate"])]
    #[case::after(&["gen", "-q"])]
    fn a_global_flag_leaves_option_values_intact(#[case] args: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let output = bin()
            .args(args)
            .arg("--manifest")
            .arg(fixture("button.json"))
            .arg("--output=--quiet")
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        assert!(tmp.path().join("--quiet/button.rs").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_global_flag_preserves_non_utf8_arguments() {
        let value = OsStr::from_bytes(b"ui-\xff");
        let path =
            [OsStr::new("sofi"), "-q".as_ref(), "fetch".as_ref(), "--manifest".as_ref(), value];
        assert!(sofi_cli::Cli::try_parse_from(path).unwrap().quiet);
        let args = [OsStr::new("-q"), "man".as_ref(), value];
        let error = sofi_cli::Cli::try_parse_from(core::iter::once(OsStr::new("sofi")).chain(args))
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidUtf8);
        let output = bin().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stderr(&output), format!("{error}{SYNTAX_HINT}"));
    }

    #[test]
    fn a_global_flag_after_the_delimiter_is_a_positional_value() {
        let output = bin().args(["-q", "man", "--", "-q"]).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("no command `-q`"), "{}", stderr(&output));
    }

    #[rstest::rstest]
    #[case::manifests(&["--manifest", "a.json", "--manifest", "b.json"])]
    #[case::only(&["--only", "x-a", "--only", "x-b"])]
    #[case::except(&["--except", "x-a", "--except", "x-b"])]
    #[case::rename(&["--rename", "x-a=y-a", "--rename", "x-b=y-b"])]
    #[case::strip_prefix(&["--strip-prefix", "sl-", "--strip-prefix", "wa-"])]
    #[case::loader(&["--loader", "bundle", "--loader", "import-map"])]
    #[case::output_alias(&["--output", "a.rs", "-o", "b.rs"])]
    fn a_generation_option_can_be_given_once(#[case] flags: &[&str]) {
        let output = bin().arg("gen").args(flags).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("cannot be used multiple times"), "{}", stderr(&output));
    }

    #[rstest::rstest]
    #[case::explicit_default_config(&["--config", "sofi.toml", "--manifest", "missing", "-o", "out"])]
    #[case::config_after_manifest(&["--manifest", "missing", "-o", "out", "--config", "missing.toml"])]
    #[case::check_html_data(&["--check", "--vscode-data", "editor.json"])]
    #[case::check_css_data(&["--css-data", "editor.json", "--check"])]
    fn incompatible_generation_options_fail_before_io(#[case] flags: &[&str]) {
        let output = bin().arg("gen").args(flags).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(stderr(&output).contains("cannot be used with"), "{}", stderr(&output));
    }

    #[rstest::rstest]
    #[case::rename(&["gen", "--rename", "https://user:private-marker@example.com"], "SOFI0618")]
    #[case::glob(&["gen", "--only", "https://host/?private-marker"], "SOFI0616")]
    #[case::range(&["add", "kit@not-a-range"], "SOFI0251")]
    #[case::registry(&["add", "kit", "--registry", "https://example.com/?token=private-marker"], "SOFI0258")]
    #[case::name(&["init", "@invalid"], "SOFI0250")]
    fn typed_argument_errors_keep_safe_explain_codes(#[case] args: &[&str], #[case] code: &str) {
        let output = bin().args(args).output().unwrap();
        let text = stderr(&output);
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        assert!(!text.contains("private-marker"), "{text}");
        assert_eq!(text.matches(code).count(), 1, "{text}");
        assert!(!text.contains("SOFI0001"), "{text}");
    }

    #[test]
    fn typed_build_reports_keep_the_code_and_redact_toml() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("sofi.toml"),
            "[dependencies]\nui = { backend = 'private-marker' }",
        )
        .unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--nocapture", "build_report_in_project"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        let text = stderr(&output);
        assert!(output.status.success(), "{text}");
        assert!(!text.contains("private-marker"), "{text}");
        assert!(text.contains("SOFI0200"), "{text}");
    }

    #[test]
    #[ignore = "invoked in a temporary project by typed_build_reports_keep_the_code_and_redact_toml"]
    fn build_report_in_project() {
        let report = sofi_cli::build().unwrap_err();
        io::Write::write_all(&mut io::stderr(), format!("{report:?}").as_bytes()).unwrap();
    }

    #[test]
    fn typed_generation_errors_keep_each_leaf_and_its_context() {
        let output = bin()
            .args([
                "gen",
                "--manifest",
                "a.json",
                "b.json",
                "-o",
                "x.rs",
                "--layout",
                "modules",
                "--format",
                "json",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let records: Vec<serde_json::Value> =
            stderr(&output).lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(
            records.iter().map(|record| &record["code"]).collect::<Vec<_>>(),
            ["SOFI0952", "SOFI0530"]
        );
        assert!(
            records
                .iter()
                .all(|record| record["message"] == "cannot generate from the flags given"
                    && record["causes"].as_array().unwrap().len() == 1
                    && record["help"].is_string())
        );
    }

    #[rstest::rstest]
    #[case::diff_glob(
        &["diff", "a.json", "b.json", "--only", "X-Button"],
        "error: invalid value 'X-Button' for '--only <GLOBS>': the glob has an upper-case letter, did you mean \"x-button\"?\n\nFor more information, try '--help'.\n",
        "SOFI0617"
    )]
    #[case::gen_glob(
        &["gen", "--manifest", "missing.json", "--except", "x-*,X Y"],
        "error: invalid value 'X Y' for '--except <GLOBS>...': the glob has 'X', which a custom element name cannot have\n\nFor more information, try '--help'.\n",
        "SOFI0616"
    )]
    #[case::rename_pattern(
        &["gen", "--manifest", "button.json", "-o", "x.rs", "--rename", "sl-*=a-*-*"],
        "error: invalid value 'sl-*=a-*-*' for '--rename <FROM=TO>...': a pattern has more than one `*`\n\nFor more information, try '--help'.\n",
        "SOFI0619"
    )]
    #[case::lint_rename_without_to(
        &["lint", "--manifest", "button.json", "--rename", "foo", "page.html"],
        "error: invalid value 'foo' for '--rename <FROM=TO>': foo is not FROM=TO\n\nFor more information, try '--help'.\n",
        "SOFI0618"
    )]
    #[case::removed_watch_flag(
        &["gen", "--watch"],
        "error: unexpected argument '--watch' found\n\n  tip: a similar argument exists: '--cache'\n\nUsage: sofi gen [OPTIONS]\n\nFor more information, try '--help'.\n",
        "SOFI0001"
    )]
    #[case::positional_manifest(
        &["gen", "a.json", "-o", "x.rs"],
        "error: unexpected argument 'a.json' found\n\nUsage: sofi gen [OPTIONS]\n\nFor more information, try '--help'.\n",
        "SOFI0001"
    )]
    #[case::backend_core(
        &["gen", "--manifest", "button.json", "-o", "x.rs", "--backend", "core"],
        "error: invalid value 'core' for '--backend <BACKEND>'\n  [possible values: html, maud, dioxus, leptos]\n\nFor more information, try '--help'.\n",
        "SOFI0001"
    )]
    #[case::backend_react(
        &["gen", "--manifest", "button.json", "-o", "x.rs", "--backend", "react"],
        "error: invalid value 'react' for '--backend <BACKEND>'\n  [possible values: html, maud, dioxus, leptos]\n\nFor more information, try '--help'.\n",
        "SOFI0001"
    )]
    fn invalid_arguments_preserve_clap_messages(
        #[case] args: &[&str],
        #[case] expected: &str,
        #[case] code: &str,
    ) {
        let output = bin().args(args).output().unwrap();
        assert_eq!(
            (output.status.code(), stderr(&output)),
            (Some(2), format!("{expected}Run `sofi explain {code}` for more information.\n"))
        );
    }

    #[rstest::rstest]
    #[case::print_features_without_the_layout(
        &["gen", "--manifest", "missing.json", "-o", "x.rs", "--print-features"],
        "  × cannot generate from the flags given\n  ╰─▶   × print-features needs the features layout, not file\n        help: Use the features layout for every job or omit --print-features.\n              Run `sofi explain SOFI0529` for details.\n\n"
    )]
    fn a_bad_command_line_is_rejected_before_any_file_is_read(
        #[case] args: &[&str],
        #[case] expected: &str,
    ) {
        let output = bin().args(args).output().unwrap();
        assert_eq!((output.status.code(), stderr(&output)), (Some(2), expected.to_owned()));
    }

    #[rstest::rstest]
    #[case::no_dependencies(
        "[pins]\n",
        "  × {config} has no [dependencies] table\n  help: Run sofi add <package> to add a library.\n        Run `sofi explain SOFI0202` for details.\n"
    )]
    #[case::no_source(
        "[dependencies]\n\"@acme/ui\" = { output = \"ui.rs\" }\n",
        "  × {config}: the entry @acme/ui cannot be used\n  ╰─▶   × it has neither path nor version\n        help: Set path to a library directory or version to an npm range.\n              Run `sofi explain SOFI0211` for details.\n\n"
    )]
    #[case::unknown_key(
        "[dependencies]\nx = { path = \"x\", output = \"x\", colour = 1 }\n",
        "  × cannot read {config}\n  ╰─▶ TOML parse error at line 2, column 33\n  help: Check the reported location for invalid TOML, unknown keys or a value of the wrong type.\n        Run `sofi explain SOFI0200` for details.\n"
    )]
    #[case::backend_core(
        "[dependencies]\nx = { path = \"x\", output = \"x.rs\", backend = \"core\" }\n",
        "  × cannot read {config}\n  ╰─▶ TOML parse error at line 2, column 46\n  help: Check the reported location for invalid TOML, unknown keys or a value of the wrong type.\n        Run `sofi explain SOFI0200` for details.\n"
    )]
    fn a_bad_config_says_what_is_wrong(#[case] text: &str, #[case] expected: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("sofi.toml");
        std::fs::write(&config, text).unwrap();
        let output = generate(&["--config".as_ref(), config.as_os_str()]).unwrap();
        assert_eq!(
            (output.status.code(), stderr(&output)),
            (Some(2), expected.replace("{config}", &config.display().to_string()))
        );
    }

    #[rstest::rstest]
    #[case::standalone("sofi.toml", "[dependencies]")]
    #[case::metadata("Cargo.toml", "[package.metadata.sofi.dependencies]")]
    fn config_errors_show_coordinates_without_the_offending_line(
        #[case] file: &str,
        #[case] table: &str,
        #[values("text", "json")] format: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let text = format!("{table}\n# private\nkit = {{ bogus = 'private-marker' }}\n");
        std::fs::write(tmp.path().join(file), text).unwrap();
        let output = bin()
            .args(["gen", "--config", file, "--format", format])
            .env("NO_COLOR", "")
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let error = stderr(&output);
        assert!(error.contains(file), "{error}");
        assert!(!error.contains("private") && !error.contains("bogus"));
        assert!(error.contains("TOML parse error at line 3, column 9"), "{error}");
        assert!(error.contains("SOFI0200"));
        assert!(error.contains(sofi_core::diagnostics::lookup("SOFI0200").unwrap().help));
        assert!(!error.contains('\x1b'));
    }

    /// Reads one compact error record from stderr and checks the output streams.
    fn json_error(output: &Output) -> serde_json::Value {
        let line = stderr(output);
        let object: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(stdout(output), "");
        assert_eq!(line, format!("{object}\n"));
        assert_eq!(output.status.code(), Some(2));
        assert!(has(&object, "/kind", "error"), "{object}");
        assert!(has(&object, "/severity", "error"), "{object}");
        object
    }

    #[rstest::rstest]
    #[case::generate(&["gen", "--manifest", "button.json", "-o", "out.rs"], "SOFI0501")]
    #[case::compare(&["diff", "button.json", "button.json"], "SOFI0521")]
    #[case::lint(&["lint", "--manifest", "button.json", "page.html"], "SOFI0521")]
    fn generator_pin_errors_do_not_echo_toml_through_nested_causes(
        #[case] args: &[&str],
        #[case] code: &str,
        #[values("text", "json")] format: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::copy(fixture("button.json"), dir.join("button.json")).unwrap();
        std::fs::write(dir.join("page.html"), "<sl-button></sl-button>").unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[pins]\nkit = {version='private-marker', integrity='x'}\n",
        )
        .unwrap();
        let output = bin()
            .current_dir(dir)
            .env("CARGO_MANIFEST_DIR", dir)
            .args(args)
            .args(["--format", format])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let error = stderr(&output);
        assert!(!error.contains("private-marker"));
        assert!(error.contains("sofi.toml") && error.contains("line 2, column 16"), "{error}");
        let help = sofi_core::diagnostics::lookup(code).unwrap().help;
        if format == "json" {
            let object = json_error(&output);
            assert_eq!(object["code"], code);
            assert_eq!(object["help"], help);
        } else {
            assert!(error.contains(&format!("sofi explain {code}")) && error.contains(help));
        }
    }

    #[rstest::rstest]
    #[case::asset("[dependencies]\nkit = { assets = ['//user:private-marker@site'] }", "SOFI0200")]
    #[case::rename("[dependencies]\nkit = { rename = ['//user:private-marker@site'] }", "SOFI0200")]
    #[case::scheme_relative("registry = '//user:private-marker@site'", "SOFI0255")]
    #[case::range("[dependencies]\nkit = 'https://user:private-marker@site'", "SOFI0251")]
    #[case::name("[dependencies]\n'https://user:private-marker@site' = '^1'", "SOFI0250")]
    #[case::base(
        "[dependencies]\n[vendor]\ndir = 'public'\nurl-prefix = 'https://user:private-marker@site:bad'",
        "SOFI0241"
    )]
    #[case::scope(
        "[registries.corp]\nurl = 'https://site'\nscopes = ['https://user:private-marker@site']",
        "SOFI0216"
    )]
    #[case::registry_name(
        "[registries.'https://user:private-marker@site']\nurl = 'https://site'\nscopes = ['bad']",
        "SOFI0216"
    )]
    #[case::scan(
        "[dependencies]\n[vendor]\ndir = 'public'\nscan = ['//user:private-marker@site']",
        "SOFI0210"
    )]
    #[case::bundle(
        "[dependencies]\nkit = {version='^1', loader='bundle', bundle='https://user:private-marker@site'}",
        "SOFI0205"
    )]
    fn invalid_config_urls_do_not_expose_credentials(#[case] text: &str, #[case] code: &str) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sofi.toml"), text).unwrap();
        for format in ["text", "json"] {
            let output =
                bin().current_dir(dir.path()).args(["gen", "--format", format]).output().unwrap();
            assert_eq!(output.status.code(), Some(2));
            assert_eq!(stdout(&output), "");
            let error = stderr(&output);
            assert!(!error.contains("private-marker"));
            assert!(error.contains(code), "{error}");
        }
    }

    #[rstest::rstest]
    #[case::generate(&["gen", "--manifest", "missing.json", "-o", "out", "--format", "json"], "cannot read missing.json", "SOFI0500")]
    #[case::diff(
        &["diff", "missing.json", "new.json", "--format", "json"],
        "cannot generate from missing.json: cannot read missing.json: No such file or directory (os error 2)",
        "SOFI0521"
    )]
    #[case::lint(
        &["lint", "--manifest", "button.json", "--format", "json", "missing.html"],
        "cannot read missing.html",
        "SOFI0100"
    )]
    fn json_errors_are_one_object_each(
        #[case] args: &[&str],
        #[case] message: &str,
        #[case] code: &str,
    ) {
        let output = bin().args(args).output().unwrap();
        let object = json_error(&output);
        assert!(has(&object, "/message", message), "{object}");
        assert_eq!(object["code"], code);
        assert_eq!(object["help"], sofi_core::diagnostics::lookup(code).unwrap().help);
    }

    #[rstest::rstest]
    #[case::why("why", "SOFI0907")]
    #[case::remove("remove", "SOFI0907")]
    #[case::update("update", "SOFI0911")]
    fn package_errors_redact_misplaced_registry_urls(
        #[case] command: &str,
        #[case] code: &str,
        #[values("text", "json")] format: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("sofi.toml"), "[dependencies]\n").unwrap();
        let url = "https://user:private-marker@example.com/?token=private-marker";
        let output = bin()
            .current_dir(tmp.path())
            .args([command, url, "--format", format])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(stdout(&output), "");
        let text = stderr(&output);
        assert!(!text.contains("private-marker"));
        assert!(text.contains("https://example.com"));
        if format == "json" {
            assert_eq!(json_error(&output)["code"], code);
        } else {
            assert!(text.contains(&format!("Run `sofi explain {code}` for details.")));
        }
    }

    #[test]
    fn remove_redacts_invalid_dependency_keys_in_dynamic_help() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("sofi.toml"),
            "[dependencies]\n'https://u:private-marker@example.com/' = '1'\nkit = '1'",
        )
        .unwrap();
        let output = bin()
            .current_dir(tmp.path())
            .args(["remove", "missing", "--format", "json"])
            .output()
            .unwrap();
        let record = json_error(&output);
        assert_eq!(record["code"], "SOFI0909");
        assert_eq!(record["help"], "the entries are https://example.com/, kit");
        assert!(!stderr(&output).contains("private-marker"));
    }

    #[test]
    fn why_json_error_includes_help_from_its_cause() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        library(dir, "my-ui", &fixture("button.json")).unwrap();
        std::fs::write(
            dir.join("sofi.toml"),
            "[dependencies]\nmy-ui = { path = \"my-ui\", output = \"ui.rs\" }\n",
        )
        .unwrap();
        let output =
            bin().args(["why", "missing", "--format", "json"]).current_dir(dir).output().unwrap();
        assert_eq!(
            json_error(&output),
            serde_json::json!({
                "message": "cannot say why the package is there",
                "code": "SOFI0910",
                "severity": "error",
                "causes": ["nothing in [dependencies] of sofi.toml needs missing"],
                "labels": [],
                "related": [],
                "kind": "error",
                "help": "the entries are my-ui",
            })
        );
    }

    #[rstest::rstest]
    #[case::fetch(&["fetch", "--cache", "unused"])]
    #[case::remove(&["remove", "@acme/ui"])]
    fn a_config_that_is_a_folder_prints_why_it_cannot_be_read(#[case] args: &[&str]) {
        let tmp = tempfile::tempdir().unwrap();
        let output = bin()
            .args(args)
            .arg("--config")
            .arg(tmp.path())
            .current_dir(tmp.path())
            .output()
            .unwrap();
        assert_eq!(
            (output.status.code(), stdout(&output), stderr(&output)),
            (
                Some(2),
                String::new(),
                format!(
                    "  × cannot use the files of the project\n  ├─▶   × cannot read {}\n  │     help: Check that the path names a readable file and that you can enter its parent directories.\n  │           Run `sofi explain SOFI0100` for details.\n\n  ╰─▶ Is a directory (os error 21)\n",
                    tmp.path().display()
                )
            )
        );
    }

    #[rstest::rstest]
    #[case::only_name("--only", &["sl-button"], "sl-button", "sl-dialog")]
    #[case::only_glob("--only", &["sl-button,sl-icon-*"], "sl-icon-button", "sl-dialog")]
    #[case::only_values("--only", &["sl-button", "sl-icon-*"], "sl-icon-button", "sl-dialog")]
    #[case::except("--except", &["sl-button"], "sl-dialog", "pub struct SlButton ")]
    #[case::except_values("--except", &["sl-dialog", "sl-button"], "sl-icon", "pub struct SlButton ")]
    fn tags_filter_elements(
        #[case] flag: &str,
        #[case] values: &[&str],
        #[case] kept: &str,
        #[case] dropped: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let code = generated_with(tmp.path(), flag, values);
        assert_eq!((code.contains(kept), code.contains(dropped)), (true, false));
    }

    #[rstest::rstest]
    #[case::default(&[], true)]
    #[case::import_map(&["--loader", "import-map"], true)]
    #[case::bundle(&["--loader", "bundle"], false)]
    fn loader_selects_script_helpers(#[case] flags: &[&str], #[case] has_helpers: bool) {
        let tmp = tempfile::tempdir().unwrap();
        let code = generated_by(tmp.path(), "maud", flags);
        assert!(code.contains("impl maud::Render for SlButton"));
        let helpers = ["pub const IMPORT_MAP", "pub fn script_tags(", "pub fn import_map_markup("];
        assert!(helpers.iter().all(|item| code.contains(item) == has_helpers));
    }

    #[rstest::rstest]
    #[case::maud_renders("maud", "impl maud::Render for SlButton")]
    #[case::dioxus_module("dioxus", "pub mod components")]
    #[case::dioxus_component("dioxus", "pub fn SlButton(")]
    #[case::leptos_module("leptos", "pub mod components")]
    #[case::leptos_component("leptos", "pub fn SlButton(")]
    fn a_backend_adds_its_code(#[case] backend: &str, #[case] added: &str) {
        let tmp = tempfile::tempdir().unwrap();
        assert!(generated_by(tmp.path(), backend, &[]).contains(added));
    }

    #[rstest::rstest]
    #[case::maud("maud")]
    #[case::components("pub mod components")]
    fn the_html_backend_adds_nothing_else(#[case] absent: &str) {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!generated_by(tmp.path(), "html", &[]).contains(absent));
    }

    #[rstest::rstest]
    #[case::told(&[], "wrote ")]
    #[case::quiet(&["-q"], "")]
    fn removing_the_last_entry_drops_its_pins_and_tells_the_write_unless_quiet(
        #[case] flags: &[&str],
        #[case] stderr_prefix: &str,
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
        assert!(stderr(&output).starts_with(stderr_prefix), "{}", stderr(&output));
        assert!(!std::fs::read_to_string(&config).unwrap().contains("kit"));
    }

    #[rstest::rstest]
    #[case::sofi_toml("sofi.toml", KIT_ONLY, "nope is not in [dependencies] of ")]
    #[case::cargo_toml(
        "Cargo.toml",
        KIT_IN_METADATA,
        "nope is not in [package.metadata.sofi.dependencies] of "
    )]
    fn removing_a_name_that_is_not_there_names_the_table_and_lists_the_entries(
        #[case] file: &str,
        #[case] text: &str,
        #[case] head: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join(file);
        std::fs::write(&config, text).unwrap();
        let output = bin()
            .args(["remove", "nope", "--config"])
            .arg(&config)
            .current_dir(tmp.path())
            .output()
            .unwrap();
        let stderr = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(stderr.contains(&format!("{head}{}", config.display())), "{stderr}");
        assert!(stderr.contains("the entries are kit"), "{stderr}");
        assert_eq!(std::fs::read_to_string(&config).unwrap(), text);
    }

    #[test]
    fn a_generator_flag_without_manifests_points_to_the_entries_of_the_config() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("Cargo.toml"), KIT_IN_METADATA).unwrap();
        let output =
            bin().args(["gen", "--backend", "maud"]).current_dir(tmp.path()).output().unwrap();
        let stderr = stderr(&output);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.contains("set it per entry of the config file, or name the manifests"),
            "{stderr}"
        );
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
                "warning: cannot prune the pins: {path}: the entry kit cannot be used\nhelp: fix the entry, then run sofi update (sofi explain SOFI0213)\ni.rs is no longer generated; delete it if unused\n",
                path = config.display()
            )
        );
    }

    #[test]
    fn meta_serde_and_tokens_flags_generate_expected_items() {
        let tmp = tempfile::tempdir().unwrap();
        let css = tmp.path().join("tokens.css");
        std::fs::write(&css, ":root { --sl-accent: #123456; }\n").unwrap();
        let out = tmp.path().join("out.rs");
        let output = bin()
            .args(["gen", "--manifest"])
            .arg(fixture("shoelace-2.20.1.json"))
            .args(["--only", "sl-button", "--meta", "--serde", "--tokens"])
            .arg(&css)
            .arg("-o")
            .arg(&out)
            .arg("--cache")
            .arg(fixture("cache"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
        let code = std::fs::read_to_string(&out).unwrap();
        assert!(code.contains("pub const PROPERTIES:"), "{code}");
        assert!(code.contains("impl ::serde::Serialize for SlButtonVariant"), "{code}");
        assert!(code.contains("pub const SL_ACCENT: &str = \"var(--sl-accent)\";"), "{code}");
    }
}
