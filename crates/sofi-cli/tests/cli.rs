//! `sofi gen` end to end on the built binary.
#![expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../sofi-core/tests/fixtures")
        .join(name)
}

/// A fresh empty directory per test.
fn temp(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("sofi-cli-{}-{name}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sofi(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sofi"))
        .arg("gen")
        .args(args)
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn several_manifests_write_one_file_each() {
    let out = temp("multi");
    let output = sofi(&[
        fixture("button.json").as_os_str(),
        fixture("named.json").as_os_str(),
        "-o".as_ref(),
        out.as_os_str(),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(out.join("button.rs").is_file());
    assert!(out.join("named.rs").is_file());
}

#[test]
fn file_output_with_several_manifests_fails_in_one_line() {
    let out = temp("file-many");
    let output = sofi(&[
        fixture("button.json").as_os_str(),
        fixture("named.json").as_os_str(),
        "-o".as_ref(),
        out.join("x.rs").as_os_str(),
    ]);
    assert!(!output.status.success());
    assert_eq!(stderr(&output).lines().count(), 1);
}

#[test]
fn bad_input_fails_in_one_line() {
    let out = temp("bad");
    let bad = out.join("bad.json");
    std::fs::write(&bad, "{ not json").unwrap();
    for input in [bad, out.join("missing.json")] {
        let output = sofi(&[input.as_os_str(), "-o".as_ref(), out.as_os_str()]);
        assert!(!output.status.success());
        let text = stderr(&output);
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.starts_with("sofi: "), "{text}");
    }
}

#[test]
fn check_reports_drift_and_writes_nothing() {
    let out = temp("check");
    let file = out.join("button.rs");
    let args = |check: bool| {
        let mut args = vec![
            fixture("button.json").into_os_string(),
            "-o".into(),
            file.clone().into_os_string(),
        ];
        if check {
            args.push("--check".into());
        }
        args
    };
    let run = |check| {
        sofi(
            &args(check)
                .iter()
                .map(std::ffi::OsString::as_os_str)
                .collect::<Vec<_>>(),
        )
    };
    let missing = run(true);
    assert!(!missing.status.success());
    assert!(!file.exists());
    assert!(run(false).status.success());
    let clean = run(true);
    assert!(clean.status.success(), "{}", stderr(&clean));
    std::fs::write(&file, "// edited\n").unwrap();
    let dirty = run(true);
    assert!(!dirty.status.success());
    assert!(stderr(&dirty).contains("button.rs"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "// edited\n");
}

#[test]
fn tags_filter_elements() {
    let out = temp("tags");
    let gen_with = |flag: &str, value: &str| {
        let file = out.join(format!("{}.rs", flag.trim_start_matches('-')));
        let output = sofi(&[
            fixture("shoelace-2.20.1.json").as_os_str(),
            "-o".as_ref(),
            file.as_os_str(),
            flag.as_ref(),
            value.as_ref(),
            "-q".as_ref(),
        ]);
        assert!(output.status.success(), "{}", stderr(&output));
        assert_eq!(output.stderr, b"");
        std::fs::read_to_string(file).unwrap()
    };
    let only = gen_with("--tags", "sl-button,sl-icon-*");
    assert!(only.contains("sl-button"));
    assert!(only.contains("sl-icon-button"));
    assert!(!only.contains("sl-dialog"));
    let without = gen_with("--exclude-tags", "sl-button");
    assert!(without.contains("sl-dialog"));
    assert!(!without.contains("\"sl-button\""));
}

#[test]
fn package_json_types_finds_dts_root() {
    let dir = temp("lion");
    let manifest = dir.join("custom-elements.json");
    std::fs::copy(fixture("lion-0.26.0.json"), &manifest).unwrap();
    std::fs::write(
        dir.join("package.json"),
        r#"{ "name": "@lion/ui", "types": "dist-types/index.d.ts" }"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(fixture("lion/dist-types"), dir.join("dist-types"))
        .unwrap();
    let discovered = sofi(&[
        manifest.as_os_str(),
        "-o".as_ref(),
        dir.as_os_str(),
        "-q".as_ref(),
    ]);
    assert!(discovered.status.success(), "{}", stderr(&discovered));
    let explicit = dir.join("explicit.rs");
    let given = sofi(&[
        manifest.as_os_str(),
        "-o".as_ref(),
        explicit.as_os_str(),
        "--package".as_ref(),
        fixture("lion/dist-types").as_os_str(),
        "-q".as_ref(),
    ]);
    assert!(given.status.success(), "{}", stderr(&given));
    assert_eq!(
        std::fs::read_to_string(dir.join("ui.rs")).unwrap(),
        std::fs::read_to_string(explicit).unwrap()
    );
}
