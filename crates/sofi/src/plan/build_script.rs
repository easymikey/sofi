//! Cargo build script directives and `OUT_DIR` paths.
use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(feature = "pretty")]
use sofi_codegen::engine::Link;
use sofi_types::{
    codegen::{Error, Errors, Input},
    reconcile::FeatureTable,
};

use crate::plan::placement::{Codegen, HeaderFormat, PlacementMetadata, Warnings, WritePlan};

/// [`Codegen::run`] with the `OUT_DIR` result and the output given.
/// Without an `OUT_DIR` nothing is printed: cargo would watch files of a
/// build that cannot run.
pub(in crate::plan) fn run_in(
    plan: &Codegen,
    out: Result<PathBuf, Error>,
    stdout: &mut impl Write,
) -> Result<(), Errors> {
    #[cfg(feature = "pretty")]
    let placements = plan.generate_placements(HeaderFormat::Included, |dir| Link::Include(dir));
    #[cfg(not(feature = "pretty"))]
    let placements = plan.generate_placements(HeaderFormat::Included);
    let manifests = placements.manifests.clone();
    let root = out.as_ref().ok().cloned();
    let write_plan = match placements.plan_writes(out) {
        Ok(write_plan) => write_plan,
        Err(errors) => {
            emit_rerun(stdout, &manifests, None, root.as_deref())?;
            return Err(errors);
        }
    };
    let apply_result = write_plan.apply();
    let inputs = apply_result.is_ok().then_some(&write_plan.output.inputs);
    emit_rerun(stdout, &manifests, inputs, root.as_deref())?;
    apply_result?;
    if plan.warnings == Warnings::Emit {
        print_all(stdout, &warning_lines(&notes(&write_plan)))?;
    }
    Ok(())
}

fn emit_rerun(
    stdout: &mut impl Write,
    manifests: &[PathBuf],
    inputs: Option<&BTreeSet<Input>>,
    root: Option<&Path>,
) -> Result<(), Error> {
    let Some(root) = root else {
        return Ok(());
    };
    let rerun = rerun_lines(manifests, inputs, root)?;
    print_all(stdout, &rerun)
}

/// `cargo::rerun-if-changed=` for the manifests, also of a placement that
/// failed, and every file of the project and every absent path among
/// `inputs`, each once. Cargo reruns while a watched path is missing. A cached
/// package does not change under its version, which the lock names. A path with
/// a line break would start another cargo instruction, so it is not printed as
/// one: a `cargo::warning=` names it escaped instead.
fn rerun_lines(
    manifests: &[PathBuf],
    inputs: Option<&BTreeSet<Input>>,
    out: &Path,
) -> Result<String, Error> {
    let read = inputs
        .into_iter()
        .flatten()
        .filter_map(|input| watched(input, out))
        .collect::<Result<Vec<_>, _>>()?;
    let (broken, plain): (Vec<_>, Vec<_>) = manifests
        .iter()
        .chain(&read)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .partition(|file| file.display().to_string().contains(['\n', '\r']));
    let skipped: Vec<String> = broken
        .iter()
        .map(|file| {
            let text = file.display().to_string();
            format!("not watched, the path has a line break: \"{}\"", text.escape_debug())
        })
        .collect();
    Ok(plain
        .iter()
        .map(|file| format!("cargo::rerun-if-changed={}\n", file.display()))
        .chain(std::iter::once(warning_lines(&skipped)))
        .collect())
}

/// The path of a file of the project or of an absent path; none for a cached
/// package.
fn watched(input: &Input, out: &Path) -> Option<Result<PathBuf, Error>> {
    if let Input::Absent { path } = input {
        return Some(
            crate::files::watch::absent_watch_path(path, out)
                .map_err(|source| Error::Write { path: out.into(), source }),
        );
    }
    let Input::Project { path } = input else { return None };
    Some(Ok(path.clone()))
}

/// What a build script says of each placement: diagnostics and missing features.
fn notes(write_plan: &WritePlan) -> Vec<String> {
    #[cfg(feature = "packages")]
    let manifest = (!write_plan.output.features.is_empty())
        .then(|| crate::build_host::env_path("CARGO_MANIFEST_DIR"))
        .flatten()
        .and_then(|root| crate::files::read::text(&root.join("Cargo.toml")).ok());
    #[cfg(feature = "packages")]
    let satisfied = satisfied_features(&write_plan.output.features, manifest.as_deref());
    #[cfg(not(feature = "packages"))]
    let satisfied = BTreeSet::new();
    write_plan
        .placements
        .iter()
        .flat_map(|placement| placement_notes(write_plan, placement, &satisfied))
        .collect()
}

#[cfg(feature = "packages")]
fn satisfied_features<'a>(
    required: &'a std::collections::BTreeMap<String, Vec<String>>,
    manifest: Option<&str>,
) -> BTreeSet<&'a str> {
    // A malformed or unavailable manifest must not hide a hint or fail generation.
    let doc = manifest.and_then(|text| text.parse::<toml_edit::DocumentMut>().ok());
    let Some(features) =
        doc.as_ref().and_then(|doc| doc.get("features")).and_then(toml_edit::Item::as_table_like)
    else {
        return BTreeSet::new();
    };
    required
        .iter()
        .filter_map(|(name, dependencies)| {
            let array = features.get(name)?.as_array()?;
            let listed =
                array.iter().map(toml_edit::Value::as_str).collect::<Option<BTreeSet<_>>>()?;
            dependencies.iter().all(|dep| listed.contains(dep.as_str())).then_some(name.as_str())
        })
        .collect()
}

fn placement_notes(
    write_plan: &WritePlan,
    placement: &PlacementMetadata,
    satisfied: &BTreeSet<&str>,
) -> Vec<String> {
    let warnings = placement
        .diagnostics()
        .map(|diagnostic| format!("{}: {diagnostic}", placement.manifest().display()));
    let features = placement
        .feature_table()
        .and_then(|table| feature_hint(&write_plan.dir_of(placement), table, satisfied));
    warnings.chain(features).collect()
}

fn feature_hint(dir: &Path, table: &FeatureTable, satisfied: &BTreeSet<&str>) -> Option<String> {
    let missing = FeatureTable::from_map(
        table
            .as_map()
            .iter()
            .filter(|(name, _)| !satisfied.contains(name.as_str()))
            .map(|(name, deps)| (name.clone(), deps.clone()))
            .collect(),
    );
    (!missing.is_empty())
        .then(|| format!("add to Cargo.toml for the features of {}:\n{missing}", dir.display()))
}

/// `cargo::warning=` for every one of `notes`.
fn warning_lines(notes: &[String]) -> String {
    notes.iter().map(|text| warnings(text)).collect()
}

/// `text` as `cargo::warning=` lines, split at every `\n` and `\r`, so text
/// from a manifest cannot start a line with another cargo instruction.
fn warnings(text: &str) -> String {
    text.split(['\n', '\r'])
        .filter(|line| !line.is_empty())
        .map(|line| ["cargo::warning=", line, "\n"].concat())
        .collect()
}

/// Writes `text` to `stdout`.
fn print_all(stdout: &mut impl Write, text: &str) -> Result<(), Error> {
    stdout.write_all(text.as_bytes()).map_err(Error::Stdout)
}

/// An output that fails on any write, so a test sees that something was
/// printed. Outside `tests` to keep its methods within the nesting limit.
#[cfg(test)]
struct FailingWriter;

#[cfg(test)]
impl Write for FailingWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("printed"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        path::{Path, PathBuf},
    };

    use sofi_types::{
        codegen::{Error, Input},
        reconcile::FeatureTable,
    };

    #[cfg(feature = "packages")]
    use crate::plan::build_script::{feature_hint, satisfied_features, warnings};
    use crate::plan::{
        build_script::{FailingWriter, print_all, rerun_lines, run_in, warning_lines},
        elements::html,
        placement::{Codegen, Warnings},
    };

    #[test]
    fn a_failed_print_is_a_stdout_error() {
        assert!(matches!(print_all(&mut FailingWriter, "text"), Err(Error::Stdout(_))));
    }

    #[test]
    fn manifest_text_cannot_inject_cargo_instructions() {
        let note = "custom-elements.json: x\ncargo::rustc-link-arg=-evil\rcargo::rustc-env=A=B";
        let lines = warning_lines(&[note.to_owned()]);
        assert!(
            lines.lines().all(|line| line.starts_with("cargo::warning=") && !line.contains('\r')),
            "{lines:?}"
        );
    }

    #[test]
    fn rerun_lines_name_each_manifest_and_input_once() {
        let input = |path: &str| Input::Project { path: PathBuf::from(path) };
        let lit = Input::Cached {
            id: sofi_types::package_name::PackageId {
                name: "lit".parse().unwrap(),
                version: "3.3.1".parse().unwrap(),
            },
        };
        let absent = Input::Absent { path: PathBuf::from("cache/sha512/ab") };
        let inputs = BTreeSet::from([
            input("a.json"),
            input("a/package.json"),
            input("a/x.d.ts"),
            lit,
            absent,
        ]);
        let lines = rerun_lines(
            &[PathBuf::from("a.json"), PathBuf::from("bad.json")],
            Some(&inputs),
            Path::new("."),
        )
        .unwrap();
        assert_eq!(
            lines,
            "cargo::rerun-if-changed=a/package.json\n\
             cargo::rerun-if-changed=a/x.d.ts\n\
             cargo::rerun-if-changed=a.json\n\
             cargo::rerun-if-changed=bad.json\n\
             cargo::rerun-if-changed=cache/sha512/ab\n"
        );
    }

    #[test]
    fn a_path_with_a_line_break_is_warned_of_not_watched() {
        let inputs = BTreeSet::from([
            Input::Project { path: PathBuf::from("a.d.ts\ncargo::rustc-link-arg=-evil") },
            Input::Project { path: PathBuf::from("b.d.ts\rcargo::rustc-env=A=B") },
        ]);
        assert_eq!(
            rerun_lines(&[PathBuf::from("a.json")], Some(&inputs), Path::new(".")).unwrap(),
            "cargo::rerun-if-changed=a.json\n\
             cargo::warning=not watched, the path has a line break: \"a.d.ts\\ncargo::rustc-link-arg=-evil\"\n\
             cargo::warning=not watched, the path has a line break: \"b.d.ts\\rcargo::rustc-env=A=B\"\n"
        );
    }

    #[test]
    fn without_out_dir_nothing_is_printed() {
        let plan = Codegen::file("a.rs", html::Elements::new("a.json"));
        let result = run_in(&plan, Err(Error::OutDir), &mut FailingWriter)
            .map_err(|errors| errors.to_string());
        assert!(
            result
                .is_err_and(|text| text.contains("OUT_DIR is not set")
                    && !text.contains("printed")),
            "OUT_DIR error, nothing printed"
        );
    }

    #[test]
    fn quiet_propagates_associatively_with_an_empty_identity() {
        let empty = Codegen::from([]);
        let plain = Codegen::file("a.rs", html::Elements::new("a.json"));
        let quiet = Codegen::file("b.rs", html::Elements::new("b.json")).quiet();
        let combine = |a: &Codegen, b: &Codegen| Codegen::from([a.clone(), b.clone()]);
        assert_eq!(combine(&plain, &empty).warnings, Warnings::Emit);
        assert_eq!(combine(&empty, &plain).warnings, Warnings::Emit);
        assert_eq!(combine(&quiet, &empty).warnings, Warnings::Suppress);
        assert_eq!(combine(&empty, &quiet).warnings, Warnings::Suppress);
        let left = combine(&combine(&plain, &quiet), &plain);
        let right = combine(&plain, &combine(&quiet, &plain));
        assert_eq!(left.warnings, Warnings::Suppress);
        assert_eq!(left.warnings, right.warnings);
    }

    #[test]
    fn quiet_keeps_unwatchable_path_warnings_and_errors() {
        let out = tempfile::tempdir().unwrap();
        let plan = Codegen::file("a.rs", html::Elements::new("bad\npath.json")).quiet();
        let mut lines = Vec::new();
        let errors: Vec<_> =
            run_in(&plan, Ok(out.path().to_owned()), &mut lines).unwrap_err().into_iter().collect();
        assert!(
            matches!(
                errors.as_slice(),
                [Error::Read { path, source }]
                    if path == Path::new("bad\npath.json")
                        && source.kind() == std::io::ErrorKind::NotFound
            ),
            "{errors:?}"
        );
        assert_eq!(
            lines,
            b"cargo::warning=not watched, the path has a line break: \"bad\\npath.json\"\n"
        );
    }

    #[cfg(feature = "pretty")]
    fn run(plan: &Codegen) -> String {
        let out = tempfile::tempdir().unwrap();
        let mut lines = Vec::new();
        run_in(plan, Ok(out.path().to_owned()), &mut lines).unwrap();
        String::from_utf8(lines).unwrap()
    }

    #[cfg(feature = "pretty")]
    #[test]
    fn quiet_keeps_watches_but_skips_diagnostics_and_hints() {
        let plan = Codegen::features("ui", html::Elements::new("../../tests/fixtures/button.json"));
        let verbose = run(&plan);
        assert!(verbose.contains("cargo::warning=add to Cargo.toml"));
        assert!(verbose.contains("HTMLFormElement"));
        let quiet = run(&plan.quiet());
        assert!(quiet.contains("cargo::rerun-if-changed=../../tests/fixtures/button.json"));
        assert!(!quiet.contains("cargo::warning="));
        assert_eq!(
            quiet.lines().collect::<Vec<_>>(),
            verbose
                .lines()
                .filter(|line| line.starts_with("cargo::rerun-if-changed="))
                .collect::<Vec<_>>()
        );
    }

    #[cfg(feature = "packages")]
    fn feature_lines(text: Option<&str>) -> String {
        let table = FeatureTable::from_map(std::collections::BTreeMap::from([
            ("x-a".to_owned(), vec!["x-b".to_owned(), "x-c".to_owned()]),
            ("x-b".to_owned(), vec![]),
            ("x-c".to_owned(), vec![]),
        ]));
        let satisfied = satisfied_features(table.as_map(), text);
        feature_hint(Path::new("ui"), &table, &satisfied)
            .map(|hint| warnings(&hint))
            .unwrap_or_default()
    }

    #[cfg(feature = "packages")]
    #[test]
    fn feature_hints_require_all_dependencies_but_allow_extra_entries() {
        assert_eq!(
            feature_lines(Some("[features]\nx-a=['x-c','extra','x-b']\nx-b=[]\nx-c=[]")),
            ""
        );
        assert_eq!(
            feature_lines(Some("[features]\nx-a=['x-b']\nx-b=[]")),
            "cargo::warning=add to Cargo.toml for the features of ui:\n\
             cargo::warning=[features]\n\
             cargo::warning=\"x-a\" = [\"x-b\", \"x-c\"]\n\
             cargo::warning=\"x-c\" = []\n"
        );
        let full = feature_lines(None);
        assert!(full.contains("cargo::warning=\"x-b\" = []"));
        assert_eq!(feature_lines(Some("[features]\nx-b=['bad'")), full);
        assert_eq!(feature_lines(Some("[features]\nx-b=false")), full);
    }

    #[test]
    fn features_print_the_table_to_add() {
        let features = FeatureTable::from_map(std::collections::BTreeMap::from([(
            "sl-button".to_owned(),
            vec!["sl-icon".to_owned()],
        )]));
        assert_eq!(
            warning_lines(&[features.to_string()]),
            "cargo::warning=[features]\ncargo::warning=\"sl-button\" = [\"sl-icon\"]\n"
        );
    }
}
