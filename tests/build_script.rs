#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        error::Error,
        path::{Path, PathBuf},
    };

    use rstest::rstest;
    use sofi::{Codegen, Errors, Input, maud::Elements};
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

    fn compile_consumer(out: &Path, source: &str, rustc_args: &[&str]) {
        let lib = out.join("lib.rs");
        fixture::write(&lib, source).unwrap();
        let compiled = crate::support::with_maud(fixture::rustc())
            .args(["--crate-type", "lib", "--emit=metadata"])
            .args(rustc_args)
            .arg("--out-dir")
            .arg(out)
            .arg(lib)
            .env("OUT_DIR", out)
            .output()
            .unwrap();
        assert!(compiled.status.success(), "{}", String::from_utf8(compiled.stderr).unwrap());
    }

    fn read(path: &Path) -> String {
        fixture::read_text(path).unwrap()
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
    #[ignore = "run by `failed_write_plan_creates_no_watch_dirs_in_out_dir` with OUT_DIR set"]
    fn watch_dir_conflict_script() {
        let manifest_dir = fixture::manifest_dir().unwrap();
        Codegen::file("bindings/a.rs", Elements::new(manifest_dir.join("custom-elements.json")))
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
        compile_consumer(
            out,
            r#"
            mod shoelace { include!(concat!(env!("OUT_DIR"), "/shoelace.rs")); }
            mod material { include!(concat!(env!("OUT_DIR"), "/material.rs")); }
            pub fn controls() -> (shoelace::SlButton, material::XCss) {
                (shoelace::SlButton::new(), material::XCss::new())
            }
            "#,
            &[],
        );
    }

    #[test]
    fn same_manifest_in_two_modules_compiles_with_a_local_maud_module() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();
        let elements = Elements::new("fixtures/button.json");
        let plan = Codegen::from([
            Codegen::file("pages.rs", elements.clone()),
            Codegen::file("app.rs", elements),
        ]);
        plan.output()
            .unwrap()
            .files
            .into_iter()
            .try_for_each(|(path, code)| fixture::write(out.join(path), code))
            .unwrap();
        compile_consumer(
            out,
            r#"
            pub mod pages {
                pub mod maud {}
                include!(concat!(env!("OUT_DIR"), "/pages.rs"));
            }
            pub mod app { include!(concat!(env!("OUT_DIR"), "/app.rs")); }
            pub fn render(value: impl pages::__SofiElement + ::maud::Render) -> ::maud::Markup {
                ::maud::Render::render(&value)
            }
        "#,
            &[],
        );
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
        compile_consumer(
            out,
            r#"
            mod elements { include!(concat!(env!("OUT_DIR"), "/elements.rs")); }
            pub fn controls(size: elements::Size) -> (elements::XA, elements::XB) {
                (elements::XA::new().size(size.clone()), elements::XB::new().size(size))
            }
            "#,
            &[],
        );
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
        let button = || Elements::new("fixtures/button.json");
        let errors = Codegen::from([
            Codegen::file("/abs.rs", button()),
            Codegen::file("../up.rs", button()),
            Codegen::file("", button()),
            Codegen::file("lib", button()),
            Codegen::file("lib/x.rs", button()),
        ])
        .output()
        .expect_err("the plan was accepted");
        let text = errors.to_string();
        insta::assert_snapshot!("every_bad_placement_text", text);
        insta::assert_snapshot!("every_bad_placement_causes", causes(errors));
    }

    #[test]
    fn a_dotted_placement_path_yields_only_the_requested_file() {
        let plan = Codegen::file(
            "./shoelace/mod.rs",
            Elements::new("fixtures/shoelace-2.20.1.json").only(parsed(["sl-button"])),
        );
        let files = plan.output().unwrap().files;
        assert_eq!(files.keys().collect::<Vec<_>>(), [Path::new("shoelace/mod.rs")]);
    }

    #[test]
    fn placements_differing_only_in_case_overlap() {
        let button = || Elements::new("fixtures/button.json");
        let errors = Codegen::from([
            Codegen::file("ui", button()),
            Codegen::file("UI/extra.rs", button()),
            Codegen::file("./ui/../ui/other.rs", button()),
        ])
        .output()
        .expect_err("the plan was accepted");
        assert_eq!(causes(errors), "the path overlaps ui\nthe path overlaps ui");
    }

    #[test]
    fn output_reports_placement_and_generation_errors_together() {
        let plan = Codegen::from([
            Codegen::file("../outside.rs", Elements::new("fixtures/button.json")),
            Codegen::file("ui.rs", Elements::new("fixtures/missing.json")),
        ]);
        let errors = plan.output().expect_err("the plan was accepted");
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
    fn output_matches_the_build_script_and_unchanged_files_keep_their_mtime() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let plan = Codegen::file(
            "elements.rs",
            Elements::new("fixtures/named.json").types("fixtures/named"),
        );
        let planned_output = plan.output().unwrap();
        let path = Path::new("elements.rs");
        assert_eq!(planned_output.files.keys().collect::<Vec<_>>(), [path]);
        let target = root.join(path);
        fixture::write(&target, [0xff]).unwrap();
        let sibling = root.join("sibling.rs");
        fixture::write(&sibling, "// unrelated").unwrap();
        let first = run_build_script(root, "build_script");
        assert!(first.success, "{}", first.combined_output);
        assert_eq!(read(&target), planned_output.files[path]);
        fixture::mark_unchanged(&target).unwrap();
        let second = run_build_script(root, "build_script");
        assert!(second.success, "{}", second.combined_output);
        assert!(fixture::still_marked(&target).unwrap());
        assert_eq!(read(&sibling), "// unrelated");
    }

    fn fallback_manifest(root: &Path, extension: &str) -> PathBuf {
        let manifest = root.join("custom-elements.json");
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
        fixture::write(root.join("element.d.ts"), "export type Mode = 'small' | 'large';\n")
            .unwrap();
        manifest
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
        let manifest = fallback_manifest(&root, extension);
        let declaration = root.join("element.d.ts");
        let preferred = root.join(format!("element.{preferred_extension}"));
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
        assert!(!fixture::exists(&root).unwrap());
    }

    #[test]
    fn partial_use_in_binary_compiles_without_dead_code_warnings() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path();

        let single_file =
            Elements::new("fixtures/shoelace-2.20.1.json").generate().unwrap().to_string();
        fixture::write(out.join("single.rs"), &single_file).unwrap();

        let main = out.join("main.rs");
        fixture::write(
            &main,
            r#"
            #![deny(dead_code)]
            mod single {
                pub const PRECEDING: usize = 1;
                include!(concat!(env!("OUT_DIR"), "/single.rs"));
            }
            fn main() {
                let _ = (
                    single::PRECEDING,
                    single::SlButton::new(),
                );
            }
            "#,
        )
        .unwrap();

        let compiled = crate::support::with_maud(fixture::rustc())
            .args(["--crate-type", "bin", "-D", "dead_code", "-D", "warnings"])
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
    fn each_error_names_its_manifest() {
        let errors = Codegen::from([
            Codegen::file("a.rs", Elements::new("fixtures/empty.json")),
            Codegen::file("b.rs", Elements::new("fixtures/css.json").only(parsed(["nope-*"]))),
        ])
        .output()
        .expect_err("the plan should fail");
        let text = errors.to_string();
        insta::assert_snapshot!("each_error_names_its_manifest", text);
    }

    #[test]
    #[ignore = "run by `concurrent_absent_watch_path_calls_succeed_inside_target_parent`"]
    fn install_watch() {
        let root = fixture::manifest_dir().unwrap();
        sofi::cli_files::absent_watch_path(&root.join("sofi.toml"), &root.join("target")).unwrap();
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
        // A missing .d.mts beside the .d.ts fallback needs a watch under OUT_DIR.
        fallback_manifest(project, "mjs");
        fixture::write(out.join("bindings"), "not a directory").unwrap();

        let failed = run_watch_script(project, &out);
        assert!(!failed.status.success());
        let stderr = String::from_utf8(failed.stderr).unwrap();
        assert!(stderr.contains("bindings"), "{stderr}");
        let entries: Vec<String> = fixture::entries(&out)
            .unwrap()
            .iter()
            .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        assert_eq!(entries, ["bindings"]);
        assert_eq!(read(&out.join("bindings")), "not a directory");

        fixture::remove_conflict(out.join("bindings")).unwrap();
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
}
