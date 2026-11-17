//! build.rs author, core: plans of manifests written into a temporary
//! `OUT_DIR` or a directory, and announced to cargo.
//!
//! `OUT_DIR` is read from the environment, which a test cannot set safely, so
//! the build scripts below are `#[ignore]`d tests that the real tests run as
//! child processes with `OUT_DIR` set.
#![expect(clippy::disallowed_methods, reason = "tests check what the plan wrote on disk")]

#[cfg(test)]
mod tests {
    use std::{
        error::Error,
        path::{Path, PathBuf},
        process::Command,
        time::SystemTime,
    };

    use sofi::{Codegen, Effect, Errors, html::Elements};

    /// The texts of the causes of each error of `errors`, one per line.
    fn causes(errors: Errors) -> String {
        errors
            .into_iter()
            .filter_map(|error| error.source().map(ToString::to_string))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// What the child printed, and whether it succeeded.
    struct Ran {
        success: bool,
        /// The `cargo::` lines of stdout.
        cargo: Vec<String>,
        /// Everything either stream held.
        output: String,
    }

    /// Runs the ignored test `build_script` with `OUT_DIR` set to `out`.
    fn run(out: &Path, build_script: &str) -> Ran {
        let ran = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--nocapture", &format!("tests::{build_script}")])
            .env("OUT_DIR", out)
            .output()
            .unwrap();
        let stdout = String::from_utf8(ran.stdout).unwrap();
        Ran {
            success: ran.status.success(),
            cargo: stdout
                .lines()
                .filter_map(|line| line.split_once("cargo::"))
                .map(|(_, line)| format!("cargo::{line}"))
                .collect(),
            output: format!("{stdout}{}", String::from_utf8(ran.stderr).unwrap()),
        }
    }

    /// The serialized `name` field of an effect of `kind`.
    fn field(effect: &Effect, kind: &str, name: &str) -> Option<serde_json::Value> {
        serde_json::to_value(effect)
            .ok()
            .filter(|value| is_kind(value, kind))
            .and_then(|value| value.get(name).cloned())
    }

    fn is_kind(value: &serde_json::Value, kind: &str) -> bool {
        value.pointer("/kind").and_then(serde_json::Value::as_str) == Some(kind)
    }

    /// Set the mtime of `path` to the epoch.
    fn reset_mtime(path: &PathBuf) -> std::io::Result<()> {
        std::fs::File::options().write(true).open(path)?.set_modified(SystemTime::UNIX_EPOCH)
    }

    /// The paths of the `Write` effects.
    fn written(effects: &[Effect]) -> Vec<PathBuf> {
        effects
            .iter()
            .filter_map(|effect| field(effect, "write", "path"))
            .filter_map(|path| path.as_str().map(PathBuf::from))
            .collect()
    }

    /// `effects` without the warnings and the inputs.
    fn without_warnings(effects: Vec<Effect>) -> Vec<Effect> {
        effects
            .into_iter()
            .filter(|effect| !matches!(effect, Effect::Warn { .. } | Effect::Input { .. }))
            .collect()
    }

    /// Two shoelace elements in a module directory, placed at `shoelace`.
    fn shoelace() -> Codegen {
        Codegen::modules(
            "shoelace",
            Elements::new("tests/fixtures/shoelace-2.20.1.json").only(["sl-button", "sl-badge"]),
        )
    }

    #[test]
    #[ignore = "run by `two_libraries_in_one_crate` with OUT_DIR set"]
    fn two_libraries_script() {
        Codegen::from([
            Codegen::file("shoelace.rs", Elements::new("tests/fixtures/button.json")),
            Codegen::file("material.rs", Elements::new("tests/fixtures/css.json")),
        ])
        .run()
        .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `build_writes_elements_rs` with OUT_DIR set"]
    fn build_script() {
        Codegen::file(
            "elements.rs",
            Elements::new("tests/fixtures/named.json").types("tests/fixtures/named"),
        )
        .run()
        .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `a_failed_build_still_watches_the_manifest` with OUT_DIR set"]
    fn failing_build_script() {
        Codegen::file("elements.rs", Elements::new("tests/fixtures/missing.json").only(["X Y"]))
            .run()
            .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `a_rejected_plan_writes_nothing` with OUT_DIR set"]
    fn rejected_plan_script() {
        Codegen::from([
            Codegen::file("/abs.rs", Elements::new("tests/fixtures/button.json")),
            Codegen::file("a.rs", Elements::new("tests/fixtures/button.json")),
            Codegen::file("a.rs", Elements::new("tests/fixtures/missing.json")),
        ])
        .run()
        .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `a_crate_includes_the_modules_from_out_dir` with OUT_DIR set"]
    fn components_script() {
        Codegen::features(
            "elements",
            Elements::new("tests/fixtures/shoelace-2.20.1.json").only(["sl-button", "sl-badge"]),
        )
        .run()
        .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    fn two_libraries_in_one_crate() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let ran = run(out, "two_libraries_script");
        assert!(ran.success, "{}", ran.output);
        assert_eq!(
            ran.cargo,
            [
                "cargo::rerun-if-changed=tests/fixtures/button.json",
                "cargo::rerun-if-changed=tests/fixtures/css.json",
                "cargo::warning=tests/fixtures/button.json: <sl-button> form typed Unknown",
            ]
        );
        assert!(
            std::fs::read_to_string(out.join("shoelace.rs"))
                .unwrap()
                .contains("pub struct SlButton")
        );
        assert!(
            std::fs::read_to_string(out.join("material.rs")).unwrap().contains("pub struct XCss")
        );
    }

    #[test]
    fn build_writes_elements_rs() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let ran = run(out, "build_script");
        assert!(ran.success, "{}", ran.output);
        assert!(
            ran.cargo
                .iter()
                .any(|line| line == "cargo::rerun-if-changed=tests/fixtures/named.json"),
            "{:?}",
            ran.cargo
        );
        assert!(
        ran.cargo
            .iter()
            .any(|line| line.starts_with("cargo::rerun-if-changed=") && line.ends_with(".d.ts")),
        "{:?}",
        ran.cargo
    );
        assert!(std::fs::read_to_string(out.join("elements.rs")).unwrap().contains("pub struct"));
    }

    #[test]
    fn a_failed_build_still_watches_the_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let ran = run(out, "failing_build_script");
        assert!(!ran.success);
        assert_eq!(ran.cargo, ["cargo::rerun-if-changed=tests/fixtures/missing.json"]);
        assert!(ran.output.contains("cannot read"), "{}", ran.output);
        assert!(ran.output.contains("cannot generate from"), "{}", ran.output);
    }

    #[test]
    fn a_rejected_plan_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let ran = run(out, "rejected_plan_script");
        assert!(!ran.success);
        assert_eq!(
            ran.cargo,
            [
                "cargo::rerun-if-changed=tests/fixtures/button.json",
                "cargo::rerun-if-changed=tests/fixtures/missing.json",
            ]
        );
        let errors = [r#"cannot place "/abs.rs""#, r#"cannot place "a.rs""#, "cannot read"];
        assert!(errors.iter().all(|error| ran.output.contains(error)), "{}", ran.output);
        assert!(std::fs::read_dir(out).unwrap().next().is_none());
    }

    #[test]
    fn a_missing_out_dir_is_an_error() {
        let ran = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::build_script"])
            .env_remove("OUT_DIR")
            .output()
            .unwrap();
        assert!(!ran.status.success());
        assert!(String::from_utf8(ran.stdout).unwrap().contains("OUT_DIR is not set"));
    }

    #[test]
    fn every_bad_placement_is_reported_together() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let button = || Elements::new("tests/fixtures/button.json");
        let errors = Codegen::from([
            Codegen::file("/abs.rs", button()),
            Codegen::file("../up.rs", button()),
            Codegen::file("", button()),
            Codegen::modules("lib", button()),
            Codegen::file("lib/x.rs", button()),
        ])
        .write_to(root)
        .expect_err("the plan was accepted");
        let text = errors.to_string();
        assert_eq!(text.lines().count(), 5, "{text}");
        assert!(text.starts_with("4 errors:\n"), "{text}");
        let problems = ["is absolute", "has a `..` component", "is empty", "overlaps lib"];
        let causes = causes(errors);
        assert!(problems.iter().all(|problem| causes.contains(problem)), "{causes}");
        assert!(std::fs::read_dir(root).unwrap().next().is_none());
    }

    #[test]
    fn modules_are_written_checked_and_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("shoelace");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sl_old.rs"), "// Generated by sofi from old.json. Do not edit.\n")
            .unwrap();
        std::fs::write(dir.join("mine.rs"), "fn mine() {}\n").unwrap();
        let plan = shoelace();
        let effects = plan.write_to(root).unwrap();
        assert!(effects.contains(&Effect::Remove {
            path: dir.join("sl_old.rs"),
            old: "// Generated by sofi from old.json. Do not edit.\n".to_owned(),
        }));
        assert!(effects.contains(&Effect::Keep { path: dir.join("mine.rs") }));
        assert!(dir.join("mod.rs").is_file() && dir.join("sl_button.rs").is_file());
        assert!(!dir.join("sl_old.rs").exists());
        assert!(dir.join("mine.rs").exists());
        assert_eq!(
            without_warnings(plan.check(root).unwrap()),
            [Effect::Keep { path: dir.join("mine.rs") }]
        );
        std::fs::write(dir.join("sl_button.rs"), "// Generated by sofi, changed").unwrap();
        let drift = without_warnings(plan.check(root).unwrap());
        assert!(matches!(
            drift.as_slice(),
            [Effect::Write { old: Some(_), .. }, Effect::Keep { .. }]
        ));
        assert_eq!(
            drift.first().and_then(|effect| field(effect, "write", "old")),
            Some(serde_json::json!("// Generated by sofi, changed"))
        );
        assert_eq!(
            written(&drift).iter().map(|path| path.ends_with("sl_button.rs")).collect::<Vec<_>>(),
            [true]
        );
    }

    #[test]
    fn check_returns_what_write_to_would_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = shoelace();
        let due = plan.check(root).unwrap();
        assert!(!root.join("shoelace").exists());
        assert_eq!(plan.write_to(root).unwrap(), due);
        assert!(written(&due).iter().any(|path| path.ends_with("mod.rs")));
        assert!(!plan.check(root).unwrap().iter().any(Effect::changes_disk));
    }

    #[test]
    fn check_returns_the_files_to_write_under_a_root_that_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("missing");
        let manifest = "tests/fixtures/button.json";
        let effects = Codegen::file("out/button.rs", Elements::new(manifest)).check(&root).unwrap();
        let text = Elements::new(manifest).generate().unwrap().to_string();
        assert!(effects.contains(&Effect::Write {
            path: root.join("out/button.rs"),
            old: None,
            new: text,
        }));
        assert!(!root.exists());
    }

    #[test]
    fn unchanged_files_keep_their_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = shoelace();
        let first = plan.write_to(root).unwrap();
        let files = written(&first);
        assert_ne!(files.len(), 0, "the first run writes files");
        files.iter().map(reset_mtime).collect::<Result<Vec<()>, std::io::Error>>().unwrap();
        assert!(!plan.write_to(root).unwrap().iter().any(Effect::changes_disk));
        let mtimes = files
            .iter()
            .map(|path| std::fs::metadata(path).unwrap().modified().unwrap())
            .collect::<Vec<SystemTime>>();
        assert_eq!(mtimes, vec![SystemTime::UNIX_EPOCH; files.len()]);
    }

    #[test]
    fn a_file_placement_is_the_display_text() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let manifest = "tests/fixtures/button.json";
        let effects =
            Codegen::file("out/button.rs", Elements::new(manifest)).write_to(root).unwrap();
        let text = Elements::new(manifest).generate().unwrap().to_string();
        assert!(effects.contains(&Effect::Write {
            path: root.join("out/button.rs"),
            old: None,
            new: text,
        }));
    }

    #[test]
    fn features_list_each_element() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = Codegen::features(
            "shoelace",
            Elements::new("tests/fixtures/shoelace-2.20.1.json").only(["sl-button", "sl-badge"]),
        );
        let table = plan
            .check(root)
            .unwrap()
            .iter()
            .find_map(|effect| field(effect, "features", "table"))
            .expect("no feature table")
            .to_string();
        assert!(table.contains("\"sl-button\""), "{table}");
        assert!(table.contains("\"sl-badge\""), "{table}");
    }

    /// Whether `text` has an inner attribute or an inner doc comment, which an
    /// `include!`d file cannot hold.
    fn has_inner_attribute(text: &str) -> bool {
        text.lines().any(|line| line.starts_with("#![") || line.starts_with("//!"))
    }

    #[test]
    fn a_crate_includes_the_modules_from_out_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let ran = run(out, "components_script");
        assert!(ran.success, "{}", ran.output);
        let dir = out.join("elements");
        let link = r#"include!(concat!(env!("OUT_DIR"), "/elements/sl_button.rs"));"#;
        let mod_rs = std::fs::read_to_string(dir.join("mod.rs")).unwrap();
        assert!(mod_rs.contains(link), "{mod_rs}");
        assert!(!mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
        let inner = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect::<Vec<String>>()
            .iter()
            .any(|text| has_inner_attribute(text));
        assert!(!inner, "a split file holds an inner attribute");
        let lib = out.join("lib.rs");
        std::fs::write(
            &lib,
            "mod elements { include!(concat!(env!(\"OUT_DIR\"), \"/elements/mod.rs\")); }\n",
        )
        .unwrap();
        let compiled = Command::new("rustc")
            .args(["--edition", "2024", "--crate-type", "lib", "--emit=metadata"])
            .args(["--cfg", "feature=\"sl-button\"", "--cfg", "feature=\"sl-badge\""])
            .arg("--out-dir")
            .arg(out)
            .arg(&lib)
            .env("OUT_DIR", out)
            .output()
            .unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8(compiled.stderr)
                .unwrap_or_else(|error| format!("<not UTF-8: {error}>"))
        );
    }

    #[test]
    fn write_to_links_the_modules_with_mod_items() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        shoelace().write_to(root).unwrap();
        let mod_rs = std::fs::read_to_string(root.join("shoelace/mod.rs")).unwrap();
        assert!(mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
        assert!(!mod_rs.contains("include!"), "{mod_rs}");
    }

    #[test]
    fn a_hand_written_file_is_not_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("a.rs"), "// mine").unwrap();
        let plan = Codegen::file("a.rs", Elements::new("tests/fixtures/button.json"));
        let errors = plan.write_to(root).expect_err("write_to succeeded");
        let causes = causes(errors);
        assert!(causes.contains("was not written by sofi"), "{causes}");
        assert_eq!(plan.check(root).ok(), None);
        assert_eq!(std::fs::read_to_string(root.join("a.rs")).unwrap(), "// mine");
    }

    #[test]
    fn each_error_names_its_manifest() {
        let errors = Codegen::from([
            Codegen::file("a.rs", Elements::new("tests/fixtures/button.json").only(["X Y"])),
            Codegen::file("b.rs", Elements::new("tests/fixtures/css.json").only([""])),
        ])
        .check(tempfile::tempdir().unwrap().path())
        .expect_err("the plan should fail");
        let text = errors.to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert_eq!(lines.first(), Some(&"2 errors:"), "{text}");
        assert!(
            lines
                .get(1)
                .is_some_and(|line| line == &"  cannot generate from tests/fixtures/button.json"),
            "{text}"
        );
        assert!(
            lines
                .get(2)
                .is_some_and(|line| line == &"  cannot generate from tests/fixtures/css.json"),
            "{text}"
        );
    }

    #[test]
    fn placement_generation_and_hand_written_errors_come_together() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("hand.rs"), "// mine\n").unwrap();
        let errors = Codegen::from([
            Codegen::file("/abs.rs", Elements::new("tests/fixtures/button.json")),
            Codegen::file("glob.rs", Elements::new("tests/fixtures/button.json").only(["X Y"])),
            Codegen::file("hand.rs", Elements::new("tests/fixtures/css.json")),
        ])
        .check(root)
        .expect_err("the plan should fail");
        let text = errors.to_string();
        assert_eq!(text.lines().count(), 4, "{text}");
        assert!(text.starts_with("3 errors:\n"), "{text}");
        assert!(text.contains(r#"cannot place "/abs.rs""#), "{text}");
        assert!(text.contains("cannot generate from tests/fixtures/button.json"), "{text}");
        let causes = causes(errors);
        assert!(causes.contains("hand.rs exists and was not written by sofi"), "{causes}");
    }
}
