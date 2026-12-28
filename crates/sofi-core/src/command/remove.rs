//! `sofi remove`: a dependency out of `sofi.toml`, and the pins nothing needs
//! any more, without touching the rest of the file.

use core::{error::Error as _, iter::once};
use std::path::PathBuf;

use sofi_types::{package_name::PackageName, pin::Pins, range::Version, validated::NonEmptyVec};

use crate::{
    command::{
        Command, Lockfile, PathLibraries, ProjectRoots, pinned, prune::pruned_line, read_document,
    },
    config::{Config, ConfigDocument, Problem, Section, displayed_value, read_validated},
    diagnostics, error,
    plan::{Plan, Project, answer::Read, stage},
    report::{Expected, FileChanges, Format, Report},
};

/// Deletes a `[dependencies]` entry and the pins its tree no longer needs.
#[derive(Debug, Clone)]
pub struct Remove {
    /// The dependency, as `[dependencies]` names it, for example `@acme/ui-kit`
    pub name: String,
    /// The config file to write
    pub config: PathBuf,
    /// How the results are printed: `text`, or `json` for one object per line
    pub format: Format,
}

impl Command for Remove {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let format = self.format;
        project
            .ready(self) //                   pure:   the flags
            .read() //                        effect: sofi.toml
            .try_map(Removal::from_config) // pure:   text -> Removal, with the config left
            .and_then(move |(edit, deps), plan| plan_pruning(edit, deps, plan, format))
    }

    fn format(&self) -> Format {
        self.format
    }
}

/// Why the entry cannot be removed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The config file has entries, and not this one.
    #[error("{} is not in {} of {}", displayed_value(.name), Section::Dependencies.in_file(path), path.display())]
    NotAnEntry {
        /// The name asked for.
        name: String,
        /// The config file.
        path: PathBuf,
        /// The entries there are.
        entry_names: Vec<String>,
    },
    /// The config file has no entry at all.
    #[error("{} is not in {} of {}", displayed_value(.name), Section::Dependencies.in_file(path), path.display())]
    NoEntries {
        /// The name asked for.
        name: String,
        /// The config file.
        path: PathBuf,
    },
}

impl diagnostics::Diagnostic for Error {
    fn details(&self) -> diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::NotAnEntry { entry_names, .. } => Details::coded("SOFI0909")
                .with_help(format!("the entries are {}", displayed_names(entry_names))),
            Self::NoEntries { .. } => Details::registered("SOFI0907"),
        }
    }
}

// Removal can repair an invalid config, so these keys are not validated package names.
fn displayed_names(names: &[String]) -> String {
    names.iter().map(|name| displayed_value(name)).collect::<Vec<_>>().join(", ")
}

fn require_entry(name: &str, doc: &ConfigDocument) -> Result<(), Error> {
    if doc.contains_dependency(name) {
        return Ok(());
    }
    let path = doc.path().to_owned();
    let entry_names = doc.names();
    if entry_names.is_empty() {
        Err(Error::NoEntries { name: name.into(), path })
    } else {
        Err(Error::NotAnEntry { name: name.into(), path, entry_names })
    }
}

#[derive(Debug)]
enum RemainingDependencies {
    Resolve(Box<ProjectRoots<(), PathLibraries>>),
    KeepPins(NonEmptyVec<Problem>),
}

/// The config without the entry, its pins as they were.
#[derive(Debug)]
#[must_use = "a value does nothing until the plan goes on from it"]
struct Removal {
    doc: ConfigDocument,
    lockfile: Option<Lockfile>,
    /// The output file of the removed entry.
    output: Option<String>,
}

impl Removal {
    fn from_config(read: Read<Remove>) -> Result<(Self, RemainingDependencies), error::Error> {
        let (Remove { name, .. }, _, doc, lockfile, registries) = read_document(read)?;
        require_entry(&name, &doc)?;
        let output = doc.output_of(&name);
        let doc = doc.without_dependency(&name)?;
        // Removing the last dotted key can also remove its implicit table on disk.
        let remaining = remaining_to_resolve(&doc, registries, lockfile.as_ref())?;
        Ok((Self { doc, lockfile, output }, remaining))
    }

    fn prune(
        self,
        resolved_pins: Result<Pins, PruneWarning>,
        format: Format,
    ) -> Result<Report, error::Error> {
        let stored =
            self.lockfile.as_ref().map(|lock| &lock.pins).unwrap_or_else(|| self.doc.stored_pins());
        let pruned = resolved_pins.and_then(|found| prune_unused_pins(stored, found, format));
        self.report(pruned.map_err(once), format)
    }

    fn report(
        self,
        pruned: Result<(Pins, Vec<String>), impl IntoIterator<Item = PruneWarning>>,
        format: Format,
    ) -> Result<Report, error::Error> {
        let Self { doc, lockfile, output } = self;
        let (doc, lock_edit, lines, warnings) = match (pruned, lockfile) {
            (Ok((retained, lines)), Some(lock)) => (doc, lock.edit(&retained)?, lines, Vec::new()),
            (Ok((retained, lines)), None) => (doc.with_pins(&retained), None, lines, Vec::new()),
            (Err(warnings), _) => (
                doc,
                None,
                Vec::new(),
                warnings.into_iter().flat_map(|warning| warning.lines(format)).collect(),
            ),
        };
        let (stdout, stderr) = match format {
            Format::Text => (warnings, Vec::new()),
            Format::Json => (Vec::new(), warnings),
        };
        let unused = output.as_deref().and_then(|file| UnusedOutput { path: file }.line(format));
        let (path, text) = doc.into_edit();
        let changes = apply_lock_edit(
            FileChanges::new().with_project_edit(path, text.into_bytes(), Expected::OriginalRead),
            lock_edit,
        );
        Ok(Report {
            changes,
            lines: lines.into_iter().chain(stdout).chain(unused).collect(),
            stderr,
            ..Report::default()
        })
    }
}

fn remaining_to_resolve(
    doc: &ConfigDocument,
    registries: crate::npmrc::Registries,
    lockfile: Option<&Lockfile>,
) -> Result<RemainingDependencies, error::Error> {
    let (dir, mut file) = match read_validated(doc.path(), &doc.text()) {
        Ok(parsed) => parsed,
        Err(problems) => return Ok(RemainingDependencies::KeepPins(problems)),
    };
    if let Some(lock) = lockfile {
        file.pins = lock.pins.clone();
    }
    Ok(RemainingDependencies::Resolve(Box::new(ProjectRoots::new(
        Config::from_entries(dir, file, registries),
        PathLibraries::from_config(doc)?,
        (),
    ))))
}

fn apply_lock_edit(changes: FileChanges, lock_edit: Option<(PathBuf, String)>) -> FileChanges {
    match lock_edit {
        Some((lock_path, lock_text)) => {
            changes.with_project_edit(lock_path, lock_text.into_bytes(), Expected::OriginalRead)
        }
        None => changes,
    }
}

fn plan_pruning(
    removal: Removal,
    remaining: RemainingDependencies,
    plan: Plan<'_, (), stage::Loaded>,
    format: Format,
) -> Plan<'_, Report> {
    match remaining {
        RemainingDependencies::Resolve(roots) => plan
            .map(|()| *roots)
            .read()
            .try_map(ProjectRoots::read_libraries)
            .attempt()
            .and_then(move |roots, plan| resolve_remaining(removal, roots, plan, format)),
        RemainingDependencies::KeepPins(problems) => {
            let warnings = problems.into_iter().map(PruneWarning::Entry);
            plan.try_map(move |()| removal.report(Err(warnings), format)).report()
        }
    }
}

fn resolve_remaining(
    removal: Removal,
    roots: Result<ProjectRoots<()>, error::Error>,
    plan: Plan<'_, (), stage::Loaded>,
    format: Format,
) -> Plan<'_, Report> {
    match roots {
        Ok(roots) => plan
            .map(|()| roots)
            .try_resolve()
            .map(|search| {
                search
                    .map(|resolved| Pins::from(&resolved.into_parts().1))
                    .map_err(|(_, error)| PruneWarning::Cause(Box::new(error.into())))
            })
            .try_map(|pins| removal.prune(pins, format))
            .report(),
        Err(error) => plan
            .try_map(move |()| {
                removal.report(Err(once(PruneWarning::Cause(Box::new(error)))), format)
            })
            .report(),
    }
}

fn prune_unused_pins(
    stored: &Pins,
    resolved: Pins,
    format: Format,
) -> Result<(Pins, Vec<String>), PruneWarning> {
    let retained = resolved
        .into_iter()
        .map(|(name, pin)| match stored.get(&name) {
            Some(kept) if pinned::same_version(&kept.version, &pin.version) => {
                Ok((name, kept.clone()))
            }
            _ => Err(PruneWarning::UnpinnedVersion(name, pin.version)),
        })
        .collect::<Result<Pins, _>>()?;
    let lines = stored
        .iter()
        .filter(|(name, _)| retained.get(*name).is_none())
        .map(|pin| pruned_line(format, pin))
        .collect();
    Ok((retained, lines))
}

/// Why the pins stay as they were: a warning, as the run did not fail.
#[derive(Debug)]
enum PruneWarning {
    /// A remaining library could not be read or its dependencies resolved.
    Cause(Box<error::Error>),
    /// The remaining tree needs a release that is absent from the stored pins.
    UnpinnedVersion(PackageName, Version),
    /// An entry of the config file is broken; `sofi update` fails on it too.
    Entry(Problem),
}

impl PruneWarning {
    fn lines(&self, format: Format) -> Vec<String> {
        let message = "cannot prune the pins";
        let fix_entry = "fix the entry, then run sofi update";
        let unpinned = "SOFI0912";
        let (cause, code, help) = match self {
            Self::Cause(error) => (
                error.source().map(ToString::to_string).unwrap_or_else(|| error.to_string()),
                warning_code(error.as_ref()),
                "run sofi update",
            ),
            Self::UnpinnedVersion(name, version) => (
                format!("the remaining dependencies need {name}@{version}, which is not pinned"),
                Some(unpinned.to_owned()),
                diagnostics::help(unpinned),
            ),
            Self::Entry(problem) => (problem.to_string(), warning_code(problem), fix_entry),
        };
        match format {
            Format::Text => vec![
                format!("warning: {message}: {cause}"),
                match code {
                    Some(code) => format!("help: {help} (sofi explain {code})"),
                    None => format!("help: {help}"),
                },
            ],
            Format::Json => vec![
                serde_json::json!({
                    "kind": "warning",
                    "message": message,
                    "severity": "warning",
                    "code": code,
                    "causes": [cause],
                    "labels": [],
                    "related": [],
                    "help": help,
                })
                .to_string(),
            ],
        }
    }
}

// A context-only wrapper may carry the message while its typed cause has the code.
fn warning_code(error: &dyn diagnostics::Diagnostic) -> Option<String> {
    core::iter::successors(Some(error), |cause| cause.diagnostic_source())
        .find_map(|cause| cause.code().map(str::to_owned))
}

#[derive(serde::Serialize)]
#[serde(tag = "kind", rename = "unused_output")]
struct UnusedOutput<'a> {
    path: &'a str,
}

impl UnusedOutput<'_> {
    fn line(&self, format: Format) -> Option<String> {
        let Self { path } = self;
        match format {
            Format::Text => Some(format!("{path} is no longer generated; delete it if unused")),
            Format::Json => serde_json::to_string(self).ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::str::from_utf8;
    use std::path::{Path, PathBuf};

    use rstest::rstest;
    use sofi_types::{package_name::PackageName, registry_url::RegistryUrl};

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::remove::{Error, Remove},
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        file::{self, File},
        npmrc::{Registry, Tokens},
        report::{FileOp, Format, Report},
        secret::Text,
    };

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
lit = { version = \"^3\", output = \"lit.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const BROKEN: &str = "[dependencies]
kit = { path = \"p\", version = \"^1\", output = \"kit.rs\" }
lit = { version = \"^3\", output = \"lit.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const LIBRARY: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
ui = { path = \"ui\", output = \"ui.rs\" }

[pins]
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const UI: &str = r#"{"dependencies":{"lit":"^3"}}"#;
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;
    const LIT_2: &str = r#"{"versions":{"2.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-eAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;

    fn remove(name: &str) -> Remove {
        Remove { name: name.to_owned(), config: "sofi.toml".into(), format: Format::Text }
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The answers of a project whose config file is `config`, with an empty
    /// `.npmrc`, a library folder `ui` that asks for `lit` and, when given, what
    /// the registry says of `lit`.
    fn responses(config: &str, lit: Option<&str>) -> TestResult<Responses> {
        let registry = Registry::new(RegistryUrl::npmjs(), Tokens::default());
        let name = "lit".parse::<PackageName>()?;
        let packument = lit.map(|text| ((name, registry), Ok(text.into()))).into_iter().collect();
        Ok(Responses {
            read: sofi_toml_only([found("sofi.toml", config), found("ui/package.json", UI)]),
            npmrc: [("".into(), Ok(Text::new(String::new())))].into_iter().collect(),
            packument,
            ..Responses::default()
        })
    }

    fn report_snapshot(report: &Report) -> String {
        let files = report
            .changes
            .ops()
            .iter()
            .filter_map(|(path, op)| match op {
                FileOp::Write { bytes, policy } => Some(format!(
                    "{path:?} {:?}\n{}",
                    policy.mode(),
                    from_utf8(bytes).unwrap_or_default()
                )),
                FileOp::Copy { .. } | FileOp::Remove { .. } => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        format!("{}\n---\n{files}\n---\n{:?}", report.lines.join("\n"), report.status)
    }

    fn removal_report(command: Remove, responses: &Responses) -> Option<Report> {
        round_report(run(command, responses, Verbosity::Normal))
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(remove("kit"), &Responses::default(), Verbosity::Verbose);
        assert_eq!(
            pending_requests(round),
            Some((
                Requests::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                    Request::Npmrc("".into()),
                ]),
                3
            ))
        );
    }

    #[rstest]
    #[case::the_pins_only_the_removed_entry_needed_go(
        "kit",
        CONFIG,
        Some(LIT),
        "the_pins_only_the_removed_entry_needed_go"
    )]
    #[case::a_search_that_fails_still_removes_the_entry(
        "kit",
        CONFIG,
        Some(LIT_2),
        "a_search_that_fails_still_removes_the_entry"
    )]
    #[case::another_broken_entry_stays_and_so_do_the_pins(
        "lit",
        BROKEN,
        None,
        "another_broken_entry_stays_and_so_do_the_pins"
    )]
    fn a_removed_entry_leaves_the_file_as_written(
        #[case] entry: &str,
        #[case] config: &str,
        #[case] lit: Option<&str>,
        #[case] name: &str,
    ) -> TestResult {
        let report = removal_report(remove(entry), &responses(config, lit)?).ok_or("not done")?;

        insta::assert_snapshot!(name, report_snapshot(&report));
        Ok(())
    }

    #[test]
    fn invalid_remainder_skips_library_and_registry_requests_and_keeps_every_pin() -> TestResult {
        let config = BROKEN.replace(
            "[dependencies]",
            r#"[dependencies]
zulu = { version = "^1", path = "z" }
local = { path = "unanswered" }
remote = "^2""#,
        );
        let command = Remove { format: Format::Json, ..remove("lit") };
        let report = removal_report(command, &responses(&config, None)?).ok_or("not done")?;
        let written = report.changes.written_bytes(Path::new("sofi.toml")).ok_or("no edit")?;
        assert_eq!(
            from_utf8(written)?,
            config.replace("lit = { version = \"^3\", output = \"lit.rs\" }\n", "")
        );
        assert_eq!(report.lines, [r#"{"kind":"unused_output","path":"lit.rs"}"#]);
        let expected = ["kit", "zulu"].map(entry_warning);
        assert_eq!(report.stderr, expected);
        Ok(())
    }

    fn entry_warning(name: &str) -> String {
        serde_json::json!({
            "kind": "warning", "message": "cannot prune the pins", "severity": "warning", "code": "SOFI0213",
            "causes": [format!("sofi.toml: the entry {name} cannot be used")],
            "labels": [], "related": [], "help": "fix the entry, then run sofi update",
        })
        .to_string()
    }

    #[test]
    fn removing_the_last_dotted_entry_leaves_no_dependencies_table() -> TestResult {
        let config = "dependencies.kit = \"^1\"\n";
        let report = removal_report(remove("kit"), &responses(config, None)?).ok_or("not done")?;
        assert_eq!(
            report.lines,
            [
                "warning: cannot prune the pins: sofi.toml has no [dependencies] table",
                "help: fix the entry, then run sofi update (sofi explain SOFI0202)",
            ]
        );
        Ok(())
    }

    #[test]
    fn library_errors_follow_document_order_not_package_name_order() -> TestResult {
        let config = LIBRARY.replace("ui =", "zulu = { path = \"z\" }\nui =");
        let answers = Responses {
            read: sofi_toml_only([
                found("sofi.toml", &config),
                found("z/package.json", "!"),
                found("ui/package.json", "!"),
            ]),
            ..responses(&config, None)?
        };
        let report = removal_report(remove("kit"), &answers).ok_or("not done")?;
        assert_eq!(
            report.lines,
            [
                "warning: cannot prune the pins: z/package.json is not JSON at line 1 column 1",
                "help: run sofi update (sofi explain SOFI0526)",
                "kit.rs is no longer generated; delete it if unused",
            ]
        );
        Ok(())
    }

    #[test]
    fn a_pin_only_a_path_library_needs_stays() -> TestResult {
        let report =
            removal_report(remove("kit"), &responses(LIBRARY, Some(LIT))?).ok_or("not done")?;

        assert_eq!(
            report.lines,
            ["- kit 1.0.0", "kit.rs is no longer generated; delete it if unused"]
        );
        Ok(())
    }

    #[rstest]
    #[case::guarantee_different_build(CONFIG.replace("3.0.0", "3.0.0+stored"), LIT)]
    #[case::hand_edited_range(CONFIG.replace("^3", "^2"), LIT_2)]
    #[case::missing_pin(CONFIG.replace("lit = { version = \"3.0.0\"", "old = { version = \"3.0.0\""), LIT)]
    fn removing_keeps_all_pins_and_warns_when_the_remaining_pins_cannot_satisfy_the_tree(
        #[case] config: String,
        #[case] registry: &str,
    ) -> TestResult {
        let command = Remove { format: Format::Json, ..remove("kit") };
        let report =
            removal_report(command, &responses(&config, Some(registry))?).ok_or("not done")?;

        let written =
            report.changes.written_bytes(Path::new("sofi.toml")).ok_or("no config edit")?;
        let expected = config.replace("kit = { version = \"^1\", output = \"kit.rs\" }\n", "");
        assert_eq!(from_utf8(written)?, expected);
        assert_eq!(report.lines, [r#"{"kind":"unused_output","path":"kit.rs"}"#]);
        let warning: serde_json::Value = serde_json::from_str(&report.stderr.join("\n"))?;
        assert_eq!(warning["kind"], "warning");
        assert_eq!(warning["code"], "SOFI0912");
        assert_eq!(warning["help"], "run sofi update");
        Ok(())
    }

    #[rstest]
    #[case::an_entry_that_is_not_there_names_those_that_are(
        "nope",
        CONFIG,
        &["cannot remove the library", "nope is not in [dependencies] of sofi.toml"],
        (
            Error::NotAnEntry {
            name: "nope".to_owned(),
            path: "sofi.toml".into(),
            entry_names: vec!["kit".to_owned(), "lit".to_owned()],
            },
            "the entries are kit, lit"
        )
    )]
    #[case::a_config_without_entries_says_to_add_one(
        "kit",
        "",
        &["cannot remove the library", "kit is not in [dependencies] of sofi.toml"],
        (Error::NoEntries { name: "kit".to_owned(), path: "sofi.toml".into() }, "run sofi add <package> to add a library")
    )]
    fn a_missing_entry_fails_with_the_way_out(
        #[case] entry: &str,
        #[case] config: &str,
        #[case] chain: &[&str],
        #[case] cause: (Error, &str),
    ) -> TestResult {
        let round = run(remove(entry), &responses(config, None)?, Verbosity::Normal);

        let error = round_error(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let links = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(links.map(ToString::to_string).collect::<Vec<_>>(), chain);
        let (cause, expected) = cause;
        let shown = crate::diagnostics::Diagnostic::help(&cause).map(|text| text.to_string());
        assert_eq!(shown, Some(expected.to_owned()));
        Ok(())
    }
}
