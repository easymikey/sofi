#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        error::Error,
        path::{Path, PathBuf},
    };

    use rstest::rstest;
    use sofi::{Codegen, Errors, Input, OutputFilePlan, html::Elements, reconcile};
    use sofi_test_common::fixture;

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
    struct BuildScriptOutput {
        success: bool,
        /// The `cargo::` lines of stdout.
        cargo_directives: Vec<String>,
        /// Everything either stream held.
        combined_output: String,
    }

    /// Runs the ignored test `build_script` with `OUT_DIR` set to `out`.
    fn run_build_script(out: &Path, build_script: &str) -> BuildScriptOutput {
        let process = fixture::ignored_test(&format!("build_script::tests::{build_script}"))
            .unwrap()
            .arg("--nocapture")
            .env("OUT_DIR", out)
            .output()
            .unwrap();
        let stdout = String::from_utf8(process.stdout).unwrap();
        BuildScriptOutput {
            success: process.status.success(),
            cargo_directives: stdout
                .lines()
                .filter_map(|line| line.split_once("cargo::"))
                .map(|(_, line)| format!("cargo::{line}"))
                .collect(),
            combined_output: format!("{stdout}{}", String::from_utf8(process.stderr).unwrap()),
        }
    }

    fn read(path: &Path) -> String {
        fixture::read_text(path).unwrap()
    }

    /// The files of the directory `dir` under `root` by path under `root`.
    fn files_on_disk(root: &Path, dir: &str) -> BTreeMap<PathBuf, String> {
        let directory = root.join(dir);
        fixture::exists(&directory)
            .unwrap()
            .then(|| fixture::entries(directory).unwrap())
            .into_iter()
            .flatten()
            .map(|path| (Path::new(dir).join(path.file_name().unwrap()), read(&path)))
            .collect()
    }

    /// What `plan` would write, remove and keep in `dir` under `root`.
    fn pending_changes(plan: &Codegen, root: &Path, dir: &str) -> OutputFilePlan {
        plan.reconcile(&files_on_disk(root, dir)).unwrap()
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
    #[ignore = "run by `failed_write_plan_creates_no_watch_dirs_in_out_dir` with OUT_DIR set"]
    fn watch_dir_conflict_script() {
        let manifest_dir = fixture::manifest_dir().unwrap();
        Codegen::file("a.rs", Elements::new(manifest_dir.join("custom-elements.json")))
            .run()
            .unwrap_or_else(|errors| panic!("{errors}"));
    }

    #[test]
    fn two_libraries_in_one_crate() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let result = run_build_script(out, "two_libraries_script");
        assert!(result.success, "{}", result.combined_output);
        assert_eq!(
            result.cargo_directives,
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
        let result = run_build_script(out, "build_script");
        assert!(result.success, "{}", result.combined_output);
        insta::assert_snapshot!(
            "build_writes_elements_rs_cargo",
            result.cargo_directives.join("\n")
        );
        insta::assert_snapshot!("build_writes_elements_rs", read(&out.join("elements.rs")));
    }

    #[test]
    fn a_failed_build_still_watches_the_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let result = run_build_script(out, "failing_build_script");
        assert!(!result.success);
        assert_eq!(result.cargo_directives, ["cargo::rerun-if-changed=fixtures/missing.json"]);
        assert!(result.combined_output.contains("cannot read"), "{}", result.combined_output);
    }

    #[test]
    fn a_rejected_plan_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let result = run_build_script(out, "rejected_plan_script");
        assert!(!result.success);
        assert_eq!(
            result.cargo_directives,
            [
                "cargo::rerun-if-changed=fixtures/button.json",
                "cargo::rerun-if-changed=fixtures/missing.json",
            ]
        );
        let errors = [r#"cannot place "/abs.rs""#, r#"cannot place "a.rs""#, "cannot read"];
        assert!(
            errors.iter().all(|error| result.combined_output.contains(error)),
            "{}",
            result.combined_output
        );
        assert_eq!(fixture::entries(out).unwrap(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_missing_out_dir_is_an_error() {
        let process = fixture::ignored_test("build_script::tests::build_script")
            .unwrap()
            .env_remove("OUT_DIR")
            .output()
            .unwrap();
        assert!(!process.status.success());
        assert!(String::from_utf8(process.stdout).unwrap().contains("OUT_DIR is not set"));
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
        assert_eq!(fixture::entries(root).unwrap(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_dotted_placement_path_is_written_once_and_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("shoelace");
        fixture::create_dir(&dir).unwrap();
        fixture::write(dir.join("sl_old.rs"), "// Generated by sofi from old.json. Do not edit.\n")
            .unwrap();
        let plan = Codegen::modules(
            "./shoelace",
            Elements::new("fixtures/shoelace-2.20.1.json").only(parsed(["sl-button"])),
        );
        plan.write_to(root).unwrap();
        assert!(!fixture::exists(dir.join("sl_old.rs")).unwrap());
        assert_eq!(pending_changes(&plan, root, "shoelace"), OutputFilePlan::default());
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
        assert_eq!(fixture::entries(tmp.path()).unwrap(), Vec::<PathBuf>::new());
    }

    #[test]
    fn standalone_mod_rs_does_not_own_its_siblings() {
        // Both layouts emit only ui/mod.rs when the selection is empty.
        let empty =
            || Elements::new("fixtures/button.json").except(parsed(["*"])).allow_empty(true);
        let file = Codegen::file("ui/mod.rs", empty());
        let modules = Codegen::modules("ui", empty());
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let sibling = root.join("ui/other.rs");
        fixture::create_dir(root.join("ui")).unwrap();
        fixture::write(&sibling, "// Generated by sofi\n").unwrap();
        let disk = files_on_disk(root, "ui");

        let standalone = file.reconcile(&disk).unwrap();
        assert!(standalone.remove.is_empty());
        assert_eq!(modules.reconcile(&disk).unwrap().remove, paths(&["ui/other.rs"]));

        let output = file.write_to(root).unwrap();
        assert_eq!(reconcile(&output, &disk), standalone);
        assert_eq!(read(&sibling), "// Generated by sofi\n");

        modules.write_to(root).unwrap();
        assert!(!fixture::exists(sibling).unwrap());
    }

    #[test]
    fn only_module_placements_manage_immediate_rust_siblings() {
        let button = || Elements::new("fixtures/button.json");
        let plan = Codegen::from([
            Codegen::file("src/mod.rs", button()),
            Codegen::file("src/button.rs", button()),
            Codegen::features("./ui", button()),
        ]);
        let generated = "// Generated by sofi\n";
        let disk = BTreeMap::from([
            ("src/old.rs".into(), generated.into()),
            ("src/mine.rs".into(), "fn mine() {}".into()),
            ("ui/old.rs".into(), generated.into()),
            ("ui/mine.rs".into(), "fn mine() {}".into()),
            ("ui/nested/old.rs".into(), generated.into()),
            ("ui/notes.txt".into(), generated.into()),
        ]);

        let changes = plan.reconcile(&disk).unwrap();
        assert_eq!(changes.remove, paths(&["ui/old.rs"]));
        assert_eq!(changes.keep, paths(&["ui/mine.rs"]));
    }

    #[test]
    fn reconciliation_reports_placement_and_generation_errors_together() {
        let plan = Codegen::from([
            Codegen::file("../outside.rs", Elements::new("fixtures/button.json")),
            Codegen::modules("ui", Elements::new("fixtures/missing.json")),
        ]);
        let errors = plan.reconcile(&BTreeMap::new()).expect_err("the plan was accepted");
        let diagnostics: BTreeSet<_> =
            errors.iter().map(|error| (error.diagnostic_code(), error.diagnostic_path())).collect();
        assert_eq!(
            diagnostics,
            BTreeSet::from([
                ("SOFI0515", Some(Path::new("../outside.rs"))),
                ("SOFI0500", Some(Path::new("fixtures/missing.json"))),
            ])
        );
    }

    #[test]
    fn modules_are_written_checked_and_cleaned() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("shoelace");
        fixture::create_dir(&dir).unwrap();
        fixture::write(dir.join("sl_old.rs"), "// Generated by sofi from old.json. Do not edit.\n")
            .unwrap();
        fixture::write(dir.join("mine.rs"), "fn mine() {}\n").unwrap();
        let plan = shoelace();
        let initial_changes = pending_changes(&plan, root, "shoelace");
        assert_eq!(initial_changes.remove, paths(&["shoelace/sl_old.rs"]));
        assert_eq!(initial_changes.keep, paths(&["shoelace/mine.rs"]));
        assert!(initial_changes.write.contains_key(Path::new("shoelace/mod.rs")));
        plan.write_to(root).unwrap();
        assert!(
            fixture::is_file(dir.join("mod.rs")).unwrap()
                && fixture::is_file(dir.join("sl_button.rs")).unwrap()
        );
        assert!(!fixture::exists(dir.join("sl_old.rs")).unwrap());
        assert!(fixture::exists(dir.join("mine.rs")).unwrap());
        assert_eq!(
            pending_changes(&plan, root, "shoelace"),
            OutputFilePlan { keep: paths(&["shoelace/mine.rs"]), ..OutputFilePlan::default() }
        );
        fixture::write(dir.join("sl_button.rs"), "// Generated by sofi, changed").unwrap();
        let drifted = pending_changes(&plan, root, "shoelace");
        assert_eq!(drifted.write.keys().collect::<Vec<_>>(), [Path::new("shoelace/sl_button.rs")]);
        assert_eq!((drifted.remove, drifted.keep), (paths(&[]), paths(&["shoelace/mine.rs"])));
    }

    #[test]
    fn output_is_what_write_to_returns_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = shoelace();
        let planned_output = plan.output().unwrap();
        assert!(!fixture::exists(root.join("shoelace")).unwrap());
        assert_eq!(plan.write_to(root).unwrap(), planned_output);
        assert!(planned_output.files.keys().any(|path| path.ends_with("mod.rs")));
        assert_eq!(pending_changes(&plan, root, "shoelace"), OutputFilePlan::default());
    }

    #[rstest]
    #[case::mjs("mjs", "d.mts")]
    #[case::cjs("cjs", "d.cts")]
    fn fallback_and_absent_preferred_declarations_are_both_inputs(
        #[case] extension: &str,
        #[case] preferred_extension: &str,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let root = fixture::canonicalize(tmp.path()).unwrap();
        let manifest = root.join("custom-elements.json");
        let declaration = root.join("element.d.ts");
        let preferred = root.join(format!("element.{preferred_extension}"));
        let cem = serde_json::json!({"modules": [{
            "path": format!("element.{extension}"),
            "declarations": [{
                "name": "Element", "customElement": true, "tagName": "x-element",
                "attributes": [{"name": "mode", "type": {"text": "Mode"}}]
            }]
        }]});
        fixture::write(&manifest, cem.to_string()).unwrap();
        fixture::write(root.join("package.json"), r#"{"name":"fallback-test","version":"1.0.0"}"#)
            .unwrap();
        fixture::write(&declaration, "export type Mode = 'small' | 'large';\n").unwrap();

        let output = Codegen::file("elements.rs", Elements::new(manifest)).output().unwrap();

        assert!(output.inputs.contains(&Input::Project { path: declaration }));
        assert!(output.inputs.contains(&Input::Absent { path: preferred }));
    }

    #[test]
    fn output_holds_the_files_to_write_under_a_root_that_does_not_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("missing");
        let manifest = "fixtures/button.json";
        let plan = Codegen::file("out/button.rs", Elements::new(manifest));
        let files = plan.output().unwrap().files;
        assert_eq!(files.keys().collect::<Vec<_>>(), [Path::new("out/button.rs")]);
        assert_eq!(
            pending_changes(&plan, &root, "out"),
            OutputFilePlan { write: files, ..OutputFilePlan::default() }
        );
        assert!(!fixture::exists(&root).unwrap());
    }

    #[test]
    fn unchanged_files_keep_their_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = shoelace();
        let first = plan.write_to(root).unwrap();
        let files: Vec<PathBuf> = first.files.keys().map(|path| root.join(path)).collect();
        assert_ne!(files.len(), 0, "the first run writes files");
        files.iter().try_for_each(|path| fixture::mark_unchanged(path)).unwrap();
        plan.write_to(root).unwrap();
        let rewritten: Vec<_> =
            files.iter().filter(|path| !fixture::still_marked(path).unwrap()).collect();
        assert!(rewritten.is_empty(), "rewrote {rewritten:?}");
    }

    #[test]
    fn standalone_file_passes_rustfmt_check() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let manifest = "fixtures/button.json";
        let output =
            Codegen::file("out/button.rs", Elements::new(manifest)).write_to(root).unwrap();
        let path = Path::new("out/button.rs");
        assert!(output.files.get(path).is_some_and(|text| !text.contains("rustfmt::skip")));
        let status = fixture::check_format(root.join(path));
        assert!(
            status.as_ref().is_ok_and(std::process::ExitStatus::success)
                || status.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        );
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
        let dir = out.join("elements");
        fixture::create_dir(&dir).unwrap();
        fixture::write(dir.join("stale.rs"), "// Generated by sofi\n").unwrap();
        let result = run_build_script(out, "components_script");
        assert!(result.success, "{}", result.combined_output);
        assert!(!fixture::exists(dir.join("stale.rs")).unwrap());
        let link = r#"include!(concat!(env!("OUT_DIR"), "/elements/sl_button.rs"));"#;
        let mod_rs = fixture::read_text(dir.join("mod.rs")).unwrap();
        assert!(mod_rs.contains(link), "{mod_rs}");
        assert!(!mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
        let inner = fixture::entries(&dir)
            .unwrap()
            .iter()
            .map(|path| read(path))
            .collect::<Vec<String>>()
            .iter()
            .any(|text| has_inner_attribute(text));
        assert!(!inner, "a split file holds an inner attribute");
        let lib = out.join("lib.rs");
        fixture::write(
            &lib,
            "mod elements { include!(concat!(env!(\"OUT_DIR\"), \"/elements/mod.rs\")); }\n",
        )
        .unwrap();
        let compiled = fixture::rustc()
            .args(["--crate-type", "lib", "--emit=metadata"])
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
    fn partial_use_in_binary_compiles_without_dead_code_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();

        let single_file =
            Elements::new("fixtures/shoelace-2.20.1.json").generate().unwrap().to_string();
        fixture::write(out.join("single.rs"), &single_file).unwrap();

        let modules_dir = out.join("split");
        Codegen::modules("split", Elements::new("fixtures/shoelace-2.20.1.json"))
            .write_to(out)
            .unwrap();
        assert!(fixture::is_file(modules_dir.join("mod.rs")).unwrap());

        let features_dir = out.join("features");
        Codegen::features("features", Elements::new("fixtures/shoelace-2.20.1.json"))
            .write_to(out)
            .unwrap();
        assert!(fixture::is_file(features_dir.join("mod.rs")).unwrap());

        let main = out.join("main.rs");
        fixture::write(
            &main,
            r#"
            #![deny(dead_code)]
            mod single {
                pub const PRECEDING: usize = 1;
                include!(concat!(env!("OUT_DIR"), "/single.rs"));
            }
            mod split;
            mod features;
            fn main() {
                let _ = (
                    single::PRECEDING,
                    single::SlButton::new(),
                    split::SlButton::new(),
                    features::SlButton::new(),
                );
            }
            "#,
        )
        .unwrap();

        let compiled = fixture::rustc()
            .args([
                "--crate-type",
                "bin",
                "--cfg",
                "feature=\"sl-button\"",
                "--cfg",
                "feature=\"sl-alert\"",
                "-D",
                "dead_code",
                "-D",
                "warnings",
            ])
            .arg("-o")
            .arg(out.join("bin"))
            .arg(&main)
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
        let mod_rs = fixture::read_text(root.join("shoelace/mod.rs")).unwrap();
        assert!(mod_rs.contains("pub mod sl_button;"), "{mod_rs}");
        assert!(!mod_rs.contains("include!"), "{mod_rs}");
    }

    #[test]
    fn a_hand_written_file_is_not_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fixture::write(root.join("a.rs"), "// mine").unwrap();
        let plan = Codegen::file("a.rs", Elements::new("fixtures/button.json"));
        let errors = plan.write_to(root).expect_err("write_to succeeded");
        insta::assert_snapshot!(
            "a_hand_written_file_causes",
            causes(errors).replace(&root.display().to_string(), "<root>")
        );
        assert_eq!(fixture::read_text(root.join("a.rs")).unwrap(), "// mine");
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
        fixture::write(root.join("hand.rs"), "// mine\n").unwrap();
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

    #[test]
    #[ignore = "run by `concurrent_absent_watch_path_calls_succeed_inside_target_parent`"]
    fn install_watch() {
        let root = fixture::manifest_dir().unwrap();
        sofi::absent_watch_path(&root.join("sofi.toml"), &root.join("target")).unwrap();
    }

    fn watch_worker(project: &Path) -> std::process::Child {
        fixture::ignored_test("build_script::tests::install_watch")
            .unwrap()
            .env("CARGO_MANIFEST_DIR", project)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn concurrent_absent_watch_path_calls_succeed_inside_target_parent() {
        let project = tempfile::tempdir().unwrap();
        let out = project.path().join("target");
        fixture::create_dir(&out).unwrap();
        let workers: Vec<_> = (0..4).map(|_| watch_worker(project.path())).collect();
        let statuses: Vec<_> = workers.into_iter().map(|mut child| child.wait().unwrap()).collect();
        assert!(statuses.iter().all(std::process::ExitStatus::success));
        let watches = fixture::entries(out).unwrap();
        assert_eq!(watches.len(), 1);
        let inputs = fixture::entries(&watches[0]).unwrap();
        assert_eq!(inputs.len(), 1);
        fixture::write(project.path().join("sofi.toml"), b"new config").unwrap();
        assert_eq!(read(&inputs[0]), "new config");
    }

    fn run_watch_script(project: &Path, out: &Path) -> std::process::Output {
        fixture::ignored_test("build_script::tests::watch_dir_conflict_script")
            .unwrap()
            .arg("--nocapture")
            .env("OUT_DIR", out)
            .env("CARGO_MANIFEST_DIR", project)
            .output()
            .unwrap()
    }

    #[test]
    fn failed_write_plan_creates_no_watch_dirs_in_out_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path();
        let out = project.join("target");
        fixture::create_dir(&out).unwrap();
        fixture::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"watch-test\"\nversion = \"0.1.0\"\n\n[package.metadata.sofi]\n",
        )
        .unwrap();
        fixture::write(
            project.join("custom-elements.json"),
            r#"{"modules":[{"path":"el.js","declarations":[{"name":"El","customElement":true,"tagName":"x-el"}]}]}"#,
        )
        .unwrap();
        fixture::write(out.join("a.rs"), "// hand-written\n").unwrap();

        let failed = run_watch_script(project, &out);
        assert!(!failed.status.success());
        let stderr = String::from_utf8(failed.stderr).unwrap();
        assert!(stderr.contains("exists and was not written by sofi"), "{stderr}");
        let entries: Vec<String> = fixture::entries(&out)
            .unwrap()
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        assert_eq!(entries, ["a.rs"]);
        assert_eq!(read(&out.join("a.rs")), "// hand-written\n");

        fixture::remove_conflict(out.join("a.rs")).unwrap();
        let succeeded = run_watch_script(project, &out);
        assert!(succeeded.status.success(), "{}", String::from_utf8(succeeded.stderr).unwrap());
        let watch_dirs: Vec<String> = fixture::entries(&out)
            .unwrap()
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
            .filter(|name| name.starts_with(".sofi-watch-"))
            .collect();
        assert_eq!(watch_dirs.len(), 1, "expected a watch dir when run succeeds: {watch_dirs:?}");
    }

    #[test]
    fn non_utf8_files_are_protected_and_kept_across_write_to() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fixture::write(root.join("planned.rs"), [0xff, 0xfe]).unwrap();
        let err = Codegen::file("planned.rs", Elements::new("fixtures/button.json"))
            .write_to(root)
            .expect_err("non-utf8 planned file must not be overwritten");
        assert!(err.to_string().contains("exists and was not written by sofi"), "{err}");
        assert_eq!(fixture::read_bytes(root.join("planned.rs")).unwrap(), [0xff, 0xfe]);

        fixture::create_dir(root.join("shoelace")).unwrap();
        fixture::write(root.join("shoelace/binary.rs"), [0xff, 0x00]).unwrap();
        shoelace().write_to(root).unwrap();
        assert_eq!(fixture::read_bytes(root.join("shoelace/binary.rs")).unwrap(), [0xff, 0x00]);
    }

    #[test]
    fn colliding_feature_placements_fail_write_to_without_writing() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("out");
        let m1 = tmp.path().join("m1.json");
        let m2 = tmp.path().join("m2.json");
        fixture::write(
            &m1,
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"sl-button","dependencies":["sl-icon"]},
                {"name":"B","customElement":true,"tagName":"sl-icon"}
            ]}]}"#,
        )
        .unwrap();
        fixture::write(
            &m2,
            r#"{"modules":[{"path":"a.js","declarations":[
                {"name":"A","customElement":true,"tagName":"sl-button"}
            ]}]}"#,
        )
        .unwrap();
        let plan = Codegen::from([
            Codegen::features("a", Elements::new(&m1)),
            Codegen::features("b", Elements::new(&m2)),
        ]);
        let err = plan.write_to(&root).expect_err("divergent feature keys must fail");
        assert!(err.to_string().contains("sl-button"), "{err}");
        assert!(!fixture::exists(&root).unwrap());
    }
}
