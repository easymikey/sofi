//! `sofi prune`: removal of pins unreachable from `[dependencies]`.

use std::path::PathBuf;

use sofi_types::{
    package_name::PackageName,
    pin::{Pin, PinDiff, Pins},
    range::Version,
};

use crate::{
    command::{
        Command, Lockfile, ResolutionPolicy,
        pinned::{self, PinnedTree},
    },
    config::{self, ConfigDocument},
    error,
    plan::{Plan, Project},
    report::{Format, Report, Write},
};

/// Drops the pins no entry needs any more.
#[derive(Debug, Clone)]
pub struct Prune {
    /// The config file to write
    pub config: PathBuf,
    /// How the dropped pins are printed: `text`, or `json` for one object per line
    pub format: Format,
    /// Say what would be written and write nothing
    pub dry_run: bool,
}

impl Command for Prune {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        let format = self.format;
        pinned::project(project, self, |doc, lockfile| PrunedDocument { doc, lockfile })
            .try_map(move |tree| prune_pins(tree, format))
            .report()
    }

    fn format(&self) -> Format {
        self.format
    }

    fn write(&self) -> Write {
        Write::from(self.dry_run)
    }
}

/// A result line of `--format json`.
#[derive(serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Line<'a> {
    /// A new pin.
    Added { name: &'a str, version: &'a Version },
    /// A pin at a different version.
    Updated { name: &'a str, from: &'a Version, to: &'a Version },
    /// A pin with changed integrity.
    Repacked { name: &'a str, version: &'a Version },
    /// A pin dropped.
    Pruned { name: &'a str, version: &'a Version },
    /// Every pin is needed.
    NothingToPrune,
}

impl Line<'_> {
    /// Serializes a line whose fields are all strings.
    fn json(self) -> String {
        serde_json::json!(self).to_string()
    }
}

/// Renders a pin change as a JSON record.
pub(in crate::command) fn pin_change_json(change: &PinDiff) -> String {
    let line = match change {
        PinDiff::Added(name, pin) => Line::Added { name: name.as_str(), version: &pin.version },
        PinDiff::Removed(name, pin) => Line::Pruned { name: name.as_str(), version: &pin.version },
        PinDiff::Updated { name, from, to } => {
            Line::Updated { name: name.as_str(), from: &from.version, to: &to.version }
        }
        PinDiff::Repacked { name, to, .. } => {
            Line::Repacked { name: name.as_str(), version: &to.version }
        }
    };
    line.json()
}

/// Renders the same dropped pin result for `prune` and `remove`.
pub(in crate::command) fn pruned_line(format: Format, (name, pin): (&PackageName, &Pin)) -> String {
    match format {
        Format::Text => format!("- {name} {}", pin.version),
        Format::Json => Line::Pruned { name: name.as_str(), version: &pin.version }.json(),
    }
}

fn nothing_to_prune(format: Format) -> Report {
    let line = match format {
        Format::Text => "nothing to prune".to_owned(),
        Format::Json => Line::NothingToPrune.json(),
    };
    Report { lines: vec![line], ..Report::default() }
}

struct PrunedDocument {
    doc: ConfigDocument,
    lockfile: Option<Lockfile>,
}

impl ResolutionPolicy for PrunedDocument {}

fn prune_pins(tree: PinnedTree<PrunedDocument>, format: Format) -> Result<Report, error::Error> {
    let (PrunedDocument { doc, lockfile }, resolution) = tree.into_parts();
    let stored = lockfile.as_ref().map(|lock| &lock.pins).unwrap_or_else(|| doc.stored_pins());
    let (retained, dropped): (Vec<_>, Vec<_>) =
        stored.iter().partition(|(name, _)| resolution.get(name).is_some());
    if dropped.is_empty() {
        return Ok(nothing_to_prune(format));
    }
    let lines = dropped.into_iter().map(|pin| pruned_line(format, pin)).collect();
    let retained: Pins =
        retained.into_iter().map(|(name, pin)| (name.clone(), pin.clone())).collect();
    let (path, text) = match lockfile {
        Some(lock) => (lock.path, config::format_lockfile(&lock.text, &retained)?),
        None => doc.with_pins(&retained).into_edit(),
    };
    Ok(Report { lines, ..Report::config_edit(path, text) })
}

#[cfg(test)]
mod tests {
    use core::str::from_utf8;
    use std::path::PathBuf;

    use rstest::rstest;
    use sofi_types::{package_name::PackageName, range::ParseError, registry_url::RegistryUrl};

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run, sofi_toml_only},
        command::prune::Prune,
        config::{self, Problem},
        error,
        event::Verbosity,
        exchange::{Request, Requests, Responses},
        file::{self, File},
        npmrc::{Registry, Tokens},
        report::{ExitStatus, FileOp, Format, Report},
        secret::Text,
    };

    const CONFIG: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }

[pins]
icons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const LIBRARY: &str = "[dependencies]
kit = { version = \"^1\", output = \"kit.rs\" }
ui = { path = \"ui\", output = \"ui.rs\" }

[pins]
icons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
kit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
lit = { version = \"3.0.0\", integrity = \"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }
";
    const KIT: &str = r#"{"versions":{"1.0.0":{"dist":{"tarball":"https://r/kit.tgz","integrity":"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;
    const LIT: &str = r#"{"versions":{"3.0.0":{"dist":{"tarball":"https://r/lit.tgz","integrity":"sha512-b2xkAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="}}}}"#;
    const UI: &str = r#"{"dependencies":{"lit":"^3"}}"#;

    fn prune(format: Format, dry_run: bool) -> Prune {
        Prune { config: "sofi.toml".into(), format, dry_run }
    }

    fn found(path: &str, text: &str) -> (PathBuf, Result<File, file::Error>) {
        let file = File::Found { path: path.into(), bytes: text.as_bytes().to_vec(), mode: None };
        (path.into(), Ok(file))
    }

    /// The answers of a project whose config file is `config`, with an empty
    /// `.npmrc`, a library folder `ui` that asks for `lit`, and what the registry says of `kit` and `lit`.
    fn responses(config: &str) -> TestResult<Responses> {
        let registry = Registry::new(RegistryUrl::npmjs(), Tokens::default());
        let key = |name: &str| name.parse::<PackageName>().map(|name| (name, registry.clone()));
        let packument = [("kit", KIT), ("lit", LIT)]
            .into_iter()
            .map(|(name, text)| Ok((key(name)?, Ok(text.into()))))
            .collect::<Result<_, ParseError>>()?;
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

    fn report(command: Prune, config: &str) -> TestResult<Report> {
        let round = run(command, &responses(config)?, Verbosity::Normal);
        Ok(round_report(round).ok_or("not done")?)
    }

    #[rstest]
    #[case::standalone("sofi.toml", "# project\n[dependencies]\nkit = { version = false }\n")]
    #[case::metadata(
        "Cargo.toml",
        "[package]\nname = 'app'\n[package.metadata.sofi.dependencies]\nkit = { version = false }\n"
    )]
    fn a_bad_dependency_type_points_into_the_selected_file(
        #[case] file: &str,
        #[case] text: &str,
    ) -> TestResult {
        let command = Prune { config: file.into(), ..prune(Format::Text, false) };
        let read = sofi_toml_only([found(file, text)])
            .into_iter()
            .chain([("sofi.lock".into(), Ok(File::Missing { path: "sofi.lock".into() }))])
            .collect();
        let answers = Responses { read, ..responses(text)? };
        let error = round_error(run(command, &answers, Verbosity::Normal))
            .ok_or("expected config error")?;
        let error::Error::Config { problems } = error else { return Err(error.into()) };
        let [Problem::File(config::Error::Toml { path, source })] = problems.as_slice() else {
            return Err("expected one TOML diagnostic".into());
        };
        assert_eq!(path, &PathBuf::from(file));
        assert_eq!(source.span().and_then(|span| text.get(span)), Some("false"));
        Ok(())
    }

    #[test]
    fn a_plan_asks_for_the_config_file_first() {
        let round = run(prune(Format::Text, false), &Responses::default(), Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((
                Requests::from([
                    Request::Read("Cargo.toml".into()),
                    Request::Read("sofi.toml".into()),
                    Request::Npmrc("".into()),
                ]),
                0
            ))
        );
    }

    #[rstest]
    #[case::a_pin_the_search_did_not_pick_goes(
        Format::Text,
        false,
        "a_pin_the_search_did_not_pick_goes"
    )]
    #[case::json_is_an_object_per_dropped_pin(
        Format::Json,
        false,
        "json_is_an_object_per_dropped_pin"
    )]
    #[case::a_dry_run_says_what_would_be_written(
        Format::Text,
        true,
        "a_dry_run_says_what_would_be_written"
    )]
    fn pruning_reports_the_dropped_pins(
        #[case] format: Format,
        #[case] dry_run: bool,
        #[case] name: &str,
    ) -> TestResult {
        let report = report(prune(format, dry_run), CONFIG)?;

        insta::assert_snapshot!(name, report_snapshot(&report));
        Ok(())
    }

    #[test]
    fn a_pin_only_a_path_library_needs_stays() -> TestResult {
        let report = report(prune(Format::Text, false), LIBRARY)?;

        assert_eq!(report.lines, ["- icons 2.0.0"]);
        Ok(())
    }

    #[rstest]
    #[case::text(Format::Text, false, "nothing to prune")]
    #[case::json(Format::Json, false, r#"{"kind":"nothing_to_prune"}"#)]
    #[case::dry_run(Format::Text, true, "nothing to prune")]
    fn pruning_reports_when_every_pin_is_needed_without_writing(
        #[case] format: Format,
        #[case] dry_run: bool,
        #[case] line: &str,
    ) -> TestResult {
        let needed =
            CONFIG.replace("icons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n", "");

        let report = report(prune(format, dry_run), &needed)?;

        assert_eq!(report.lines, [line]);
        assert!(report.changes.is_empty());
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }

    #[test]
    fn cargo_toml_without_inline_pins_prunes_sofi_lock_only() -> TestResult {
        let cargo =
            "[package]\nname = \"app\"\n\n[package.metadata.sofi.dependencies]\nkit = \"^1\"\n";
        let lock = "# lock\n[pins]\nicons = { version = \"2.0.0\", integrity = \"sha512-aQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\nkit = { version = \"1.0.0\", integrity = \"sha512-awAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let base = responses(CONFIG)?;
        let answers = Responses {
            read: [
                ("sofi.toml".into(), Ok(File::Missing { path: "sofi.toml".into() })),
                found("Cargo.toml", cargo),
                found("sofi.lock", lock),
            ]
            .into_iter()
            .collect(),
            ..base
        };
        let report = round_report(run(prune(Format::Text, false), &answers, Verbosity::Normal))
            .ok_or("not done")?;
        assert_eq!(report.lines, ["- icons 2.0.0"]);
        assert!(report.changes.written_bytes(std::path::Path::new("Cargo.toml")).is_none());
        let written = from_utf8(
            report.changes.written_bytes(std::path::Path::new("sofi.lock")).ok_or("no lockfile")?,
        )?;
        assert!(written.starts_with("# lock\n[pins]\nkit ="));
        assert!(!written.contains("icons"));
        Ok(())
    }
}
