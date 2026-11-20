#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        error::Error,
        path::{Path, PathBuf},
        process::Command,
        time::SystemTime,
    };

    use sofi::{Codegen, Errors, Reconciled, html::Elements, reconcile};

    use crate::support::parsed;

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
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                &format!("build_script::tests::{build_script}"),
            ])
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

    /// Set the mtime of `path` to the epoch.
    fn reset_mtime(path: &PathBuf) -> std::io::Result<()> {
        std::fs::File::options().write(true).open(path)?.set_modified(SystemTime::UNIX_EPOCH)
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    /// The files of the directory `dir` under `root` by path under `root`.
    fn disk_of(root: &Path, dir: &str) -> BTreeMap<PathBuf, String> {
        std::fs::read_dir(root.join(dir))
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .map(|path| (Path::new(dir).join(path.file_name().unwrap()), read(&path)))
            .collect()
    }

    /// What `plan` would write, remove and keep in `dir` under `root`.
    fn due(plan: &Codegen, root: &Path, dir: &str) -> Reconciled {
        reconcile(&plan.output().unwrap(), &disk_of(root, dir))
    }

    fn paths(names: &[&str]) -> BTreeSet<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    /// Two shoelace elements in a module directory, placed at `shoelace`.
    fn shoelace() -> Codegen {
        Codegen::modules(
            "shoelace",
            Elements::new("fixtures/shoelace-2.20.1.json").only(parsed(["sl-button", "sl-badge"])),
        )
    }

    #[test]
    #[ignore = "run by `two_libraries_in_one_crate` with OUT_DIR set"]
    fn two_libraries_script() {
        Codegen::from([
            Codegen::file("shoelace.rs", Elements::new("fixtures/button.json")),
            Codegen::file("material.rs", Elements::new("fixtures/css.json")),
        ])
        .run()
        .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `build_writes_elements_rs` with OUT_DIR set"]
    fn build_script() {
        Codegen::file("elements.rs", Elements::new("fixtures/named.json").types("fixtures/named"))
            .run()
            .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `a_failed_build_still_watches_the_manifest` with OUT_DIR set"]
    fn failing_build_script() {
        Codegen::file("elements.rs", Elements::new("fixtures/missing.json"))
            .run()
            .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `a_rejected_plan_writes_nothing` with OUT_DIR set"]
    fn rejected_plan_script() {
        Codegen::from([
            Codegen::file("/abs.rs", Elements::new("fixtures/button.json")),
            Codegen::file("a.rs", Elements::new("fixtures/button.json")),
            Codegen::file("a.rs", Elements::new("fixtures/missing.json")),
        ])
        .run()
        .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    #[ignore = "run by `a_crate_includes_the_modules_from_out_dir` with OUT_DIR set"]
    fn components_script() {
        Codegen::features(
            "elements",
            Elements::new("fixtures/shoelace-2.20.1.json").only(parsed(["sl-button", "sl-badge"])),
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
                "cargo::rerun-if-changed=fixtures/button.json",
                "cargo::rerun-if-changed=fixtures/css.json",
                "cargo::rerun-if-changed=fixtures/package.json",
                "cargo::warning=fixtures/button.json: <sl-button> attribute form: type \"HTMLFormElement\" is not modelled",
            ]
        );
        insta::assert_snapshot!("two_libraries_shoelace", read(&out.join("shoelace.rs")));
        insta::assert_snapshot!("two_libraries_material", read(&out.join("material.rs")));
    }

    #[test]
    fn build_writes_elements_rs() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let ran = run(out, "build_script");
        assert!(ran.success, "{}", ran.output);
        insta::assert_snapshot!("build_writes_elements_rs_cargo", ran.cargo.join("\n"));
        insta::assert_snapshot!("build_writes_elements_rs", read(&out.join("elements.rs")));
    }

    #[test]
    fn a_failed_build_still_watches_the_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let ran = run(out, "failing_build_script");
        assert!(!ran.success);
        assert_eq!(ran.cargo, ["cargo::rerun-if-changed=fixtures/missing.json"]);
        assert!(ran.output.contains("cannot read"), "{}", ran.output);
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
                "cargo::rerun-if-changed=fixtures/button.json",
                "cargo::rerun-if-changed=fixtures/missing.json",
            ]
        );
        let errors = [r#"cannot place "/abs.rs""#, r#"cannot place "a.rs""#, "cannot read"];
        assert!(errors.iter().all(|error| ran.output.contains(error)), "{}", ran.output);
        assert!(std::fs::read_dir(out).unwrap().next().is_none());
    }

    #[test]
    fn a_missing_out_dir_is_an_error() {
        let ran = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "build_script::tests::build_script"])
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
        let button = || Elements::new("fixtures/button.json");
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
        insta::assert_snapshot!("every_bad_placement_text", text);
        insta::assert_snapshot!("every_bad_placement_causes", causes(errors));
        assert!(std::fs::read_dir(root).unwrap().next().is_none());
    }

    #[test]
    fn a_dotted_placement_path_is_written_once_and_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("shoelace");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sl_old.rs"), "// Generated by sofi from old.json. Do not edit.\n")
            .unwrap();
        let plan = Codegen::modules(
            "./shoelace",
            Elements::new("fixtures/shoelace-2.20.1.json").only(parsed(["sl-button"])),
        );
        plan.write_to(root).unwrap();
        assert!(!dir.join("sl_old.rs").exists());
        assert_eq!(due(&plan, root, "shoelace"), Reconciled::default());
    }

    #[test]
    fn placements_differing_only_in_case_overlap() {
        let tmp = tempfile::tempdir().unwrap();
        let button = || Elements::new("fixtures/button.json");
        let errors = Codegen::from([
            Codegen::modules("ui", button()),
            Codegen::file("UI/extra.rs", button()),
            Codegen::file("./ui/../ui/other.rs", button()),
        ])
        .write_to(tmp.path())
        .expect_err("the plan was accepted");
        assert_eq!(causes(errors), "the path overlaps ui\nthe path overlaps ui");
        assert!(std::fs::read_dir(tmp.path()).unwrap().next().is_none());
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
        let due_now = due(&plan, root, "shoelace");
        assert_eq!(due_now.remove, paths(&["shoelace/sl_old.rs"]));
        assert_eq!(due_now.keep, paths(&["shoelace/mine.rs"]));
        assert!(due_now.write.contains_key(Path::new("shoelace/mod.rs")));
        plan.write_to(root).unwrap();
        assert!(dir.join("mod.rs").is_file() && dir.join("sl_button.rs").is_file());
        assert!(!dir.join("sl_old.rs").exists());
        assert!(dir.join("mine.rs").exists());
        assert_eq!(
            due(&plan, root, "shoelace"),
            Reconciled { keep: paths(&["shoelace/mine.rs"]), ..Reconciled::default() }
        );
        std::fs::write(dir.join("sl_button.rs"), "// Generated by sofi, changed").unwrap();
        let drifted = due(&plan, root, "shoelace");
        assert_eq!(drifted.write.keys().collect::<Vec<_>>(), [Path::new("shoelace/sl_button.rs")]);
        assert_eq!((drifted.remove, drifted.keep), (paths(&[]), paths(&["shoelace/mine.rs"])));
    }

    #[test]
    fn output_is_what_write_to_returns_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = shoelace();
        let want = plan.output().unwrap();
        assert!(!root.join("shoelace").exists());
        assert_eq!(plan.write_to(root).unwrap(), want);
        assert!(want.files.keys().any(|path| path.ends_with("mod.rs")));
        assert_eq!(due(&plan, root, "shoelace"), Reconciled::default());
    }

    #[test]
    fn output_holds_the_files_to_write_under_a_root_that_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("missing");
        let manifest = "fixtures/button.json";
        let plan = Codegen::file("out/button.rs", Elements::new(manifest));
        let text = Elements::new(manifest).generate().unwrap().to_string();
        let files = BTreeMap::from([(PathBuf::from("out/button.rs"), text)]);
        assert_eq!(
            due(&plan, &root, "out"),
            Reconciled { write: files.clone(), ..Reconciled::default() }
        );
        assert_eq!(plan.output().unwrap().files, files);
        assert!(!root.exists());
    }

    #[test]
    fn unchanged_files_keep_their_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = shoelace();
        let first = plan.write_to(root).unwrap();
        let files: Vec<PathBuf> = first.files.keys().map(|path| root.join(path)).collect();
        assert_ne!(files.len(), 0, "the first run writes files");
        files.iter().map(reset_mtime).collect::<Result<Vec<()>, std::io::Error>>().unwrap();
        plan.write_to(root).unwrap();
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
        let manifest = "fixtures/button.json";
        let output =
            Codegen::file("out/button.rs", Elements::new(manifest)).write_to(root).unwrap();
        let text = Elements::new(manifest).generate().unwrap().to_string();
        assert_eq!(output.files, BTreeMap::from([(PathBuf::from("out/button.rs"), text)]));
    }

    #[test]
    fn features_list_each_element() {
        let plan = Codegen::features(
            "shoelace",
            Elements::new("fixtures/shoelace-2.20.1.json").only(parsed(["sl-button", "sl-badge"])),
        );
        let features = plan.output().unwrap().features;
        assert_eq!(features.keys().collect::<Vec<_>>(), ["sl-badge", "sl-button"]);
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
        let plan = Codegen::file("a.rs", Elements::new("fixtures/button.json"));
        let errors = plan.write_to(root).expect_err("write_to succeeded");
        insta::assert_snapshot!(
            "a_hand_written_file_causes",
            causes(errors).replace(&root.display().to_string(), "<root>")
        );
        assert_eq!(std::fs::read_to_string(root.join("a.rs")).unwrap(), "// mine");
    }

    #[test]
    fn each_error_names_its_manifest() {
        let errors = Codegen::from([
            Codegen::file("a.rs", Elements::new("fixtures/button.json").rename(parsed(["sl-*=*"]))),
            Codegen::file("b.rs", Elements::new("fixtures/css.json").only(parsed(["nope-*"]))),
        ])
        .output()
        .expect_err("the plan should fail");
        let text = errors.to_string();
        insta::assert_snapshot!("each_error_names_its_manifest", text);
    }

    #[test]
    fn placement_generation_and_hand_written_errors_come_together() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::write(root.join("hand.rs"), "// mine\n").unwrap();
        let errors = Codegen::from([
            Codegen::file("/abs.rs", Elements::new("fixtures/button.json")),
            Codegen::file(
                "glob.rs",
                Elements::new("fixtures/button.json").rename(parsed(["sl-*=*"])),
            ),
            Codegen::file("hand.rs", Elements::new("fixtures/css.json")),
        ])
        .write_to(root)
        .expect_err("the plan should fail");
        let text = errors.to_string().replace(&root.display().to_string(), "<root>");
        insta::assert_snapshot!("placement_generation_and_hand_written_text", text);
        insta::assert_snapshot!(
            "placement_generation_and_hand_written_causes",
            causes(errors).replace(&root.display().to_string(), "<root>")
        );
    }
}
