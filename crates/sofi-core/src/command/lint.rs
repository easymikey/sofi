//! `sofi lint`: HTML and Maud checks against explicit or configured manifests.

use alloc::collections::BTreeMap;
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use sofi_types::{
    codegen::{RenameRule, TagGlob},
    exports::PackagePath,
    lint::Syntax,
    validated::{self, NonEmptyVec},
};

use crate::{
    command::{
        Command, Lockfile,
        generate::libraries::{
            self, LibraryConfig, LibraryDirectory, LibraryEntry, LibraryJobs, LibrarySource,
        },
    },
    config::{Dependency, read_validated},
    diagnostics,
    elements::{FileFinding, LintRequest, LintTarget, MarkupSource},
    error,
    file::{self, Cause, File, Paths},
    plan::{
        Plan, Project,
        answer::{Linted, Read},
    },
    report::{ExitStatus, Format, IntoReport, Report},
};

/// Finds unknown custom elements in HTML and maud files.
#[derive(Debug, Clone)]
pub struct Lint {
    /// The custom-elements.json the markup uses [default: libraries configured in `sofi.toml`]
    pub manifest: Option<PathBuf>,
    /// Read libraries from this config file when `--manifest` is omitted
    pub config: PathBuf,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    pub types: Option<PathBuf>,
    /// Rename tags as `sofi gen --rename` does, for example `sl-*=acme-*`; repeatable, the first rule that matches renames the tag
    pub rename: Vec<RenameRule>,
    /// How markup findings are printed on stdout: `text`, or `json` for one object per line
    pub format: Format,
    /// HTML files, and `.rs` files whose maud `html! { … }` blocks are checked
    pub files: Vec<PathBuf>,
    /// The package cache to read dependency manifests and types from; for tests
    pub cache: Option<PathBuf>,
}

impl Command for Lint {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        match self.manifest {
            Some(_) => lint_explicit_manifest(self, project),
            None => lint_from_config(self, project),
        }
    }

    fn format(&self) -> Format {
        self.format
    }
}

fn lint_explicit_manifest(lint: Lint, project: Project<'_>) -> Plan<'_, Report> {
    project
        .ready(lint) //                    pure:   the flags are the first value
        .read() //                         effect: the files to check
        .try_map(lint_manifest_request) // pure:   Read<Lint> -> LintRequest
        .lint() //                         effect: the generator checks them
        .report() //                       pure:   Linted -> Report
}

fn lint_from_config(lint: Lint, project: Project<'_>) -> Plan<'_, Report> {
    project
        .ready(lint) //                       pure:   the flags
        .read() //                            effect: config file and markup files
        .try_map(LintConfig::from_read) //    pure:   configured dependencies + sources
        .cached() //                          effect: registry packages in cache
        .map(LintConfig::locate_libraries) // pure:   library directories
        .read() //                            effect: package.json of every library
        .try_map(LintConfig::into_request) // pure:   LintRequest
        .lint() //                            effect: the generator checks them
        .report() //                          pure:   Linted -> Report
}

impl Paths for Lint {
    fn config(&self) -> Option<&Path> {
        self.manifest.is_none().then_some(self.config.as_path())
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.files.clone()
    }
}

/// Why the markup cannot be checked.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// A file to check cannot be read: its words are the file's own.
    #[error(transparent)]
    Unreadable(#[from] file::Error),
    /// The config file or one of its library entries cannot be used.
    #[error(transparent)]
    Config(#[from] libraries::Error),
    /// The config file has no custom element libraries to lint against.
    #[error("{} has no custom element libraries to lint against", path.display())]
    NoLibraries {
        /// The config file.
        path: PathBuf,
    },
}

impl diagnostics::Diagnostic for Error {
    fn details(&self) -> diagnostics::Details<'_> {
        use crate::diagnostics::Details;
        match self {
            Self::Unreadable(inner) => inner.details(),
            Self::Config(inner) => inner.details(),
            Self::NoLibraries { .. } => Details::registered("SOFI0705"),
        }
    }
}

/// Reads and validates markup files from `files`.
fn parse_sources(files: Vec<File>) -> Result<Vec<MarkupSource>, Error> {
    files
        .into_iter()
        .map(|file| file.into_text().map_err(unreadable))
        .map(|found| {
            found.map(|(path, text)| MarkupSource { syntax: Syntax::of(&path), path, text })
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(Error::from)
}

/// What to check when `--manifest` is given explicitly.
fn lint_manifest_request(read: Read<Lint>) -> Result<LintRequest, Error> {
    let (Lint { manifest, types, rename, .. }, files) = read.into_parts();
    let manifest = manifest.unwrap_or_default();
    let sources = parse_sources(files)?;
    Ok(LintRequest {
        targets: vec![LintTarget { manifest, types, only: Vec::new(), except: Vec::new(), rename }],
        pins: None,
        sources,
    })
}

type LintConfig<P> = LibraryJobs<P, LintProject, LintSettings>;

#[derive(Clone, Copy, Default)]
enum ManifestRequirement {
    #[default]
    Required,
    Optional,
}

struct LintSettings {
    types: Option<PathBuf>,
    only: Vec<TagGlob>,
    except: Vec<TagGlob>,
    rename: Vec<RenameRule>,
    manifest: ManifestRequirement,
}

struct LintProject {
    config: LibraryConfig,
    sources: Vec<MarkupSource>,
}

impl LintConfig<LibrarySource> {
    fn from_read(read: Read<Lint>) -> Result<Self, error::Error> {
        let (Lint { config: asked, rename: cli_rename, .. }, config_file, lockfile, files, _) =
            read.into_config_and_lock_parts();
        let sources = parse_sources(files)?;
        let (path, text) = config_file.ok_or(file::Error::Missing { path: asked })?.into_text()?;
        let (dir, mut config) = read_validated(&path, &text)
            .map_err(|problems| error::Error::from(libraries::Error::Config { problems }))?;
        config.pins = Lockfile::read_pins(lockfile)?.unwrap_or(config.pins);
        let project =
            LintProject { config: LibraryConfig { path, dir, pins: config.pins }, sources };
        let entries = config
            .dependencies
            .into_iter()
            .map(|(name, dep)| lint_entry(name.to_string(), dep, &project, &cli_rename))
            .collect();
        Ok(Self { project, entries })
    }
}

fn lint_entry(
    name: String,
    dep: Dependency,
    project: &LintProject,
    cli_rename: &[RenameRule],
) -> LibraryEntry<LibrarySource, LintSettings> {
    let (source, types, only, except, rename, manifest) = match dep {
        Dependency::WithOutput(lib) => (
            lib.source,
            lib.settings.types,
            lib.settings.only,
            lib.settings.except,
            lib.settings.rename,
            ManifestRequirement::Required,
        ),
        Dependency::WithoutOutput(source, opts) if opts.is_empty() => {
            (source, opts.types, opts.only, opts.except, opts.rename, ManifestRequirement::Optional)
        }
        Dependency::WithoutOutput(source, opts) => {
            (source, opts.types, opts.only, opts.except, opts.rename, ManifestRequirement::Required)
        }
    };
    let rename = rename.into_iter().chain(cli_rename.iter().cloned()).collect();
    let settings = LintSettings { types, only, except, rename, manifest };
    project.config.entry(name, source, settings)
}

impl LintConfig<LibraryDirectory> {
    fn into_request(read: Read<Self>) -> Result<LintRequest, Error> {
        let (pending, files) = read.into_parts();
        let found: BTreeMap<PathBuf, File> = pending.paths().into_iter().zip(files).collect();
        let LintProject { config, sources } = pending.project;
        let LibraryConfig { path: config_path, dir: config_dir, pins } = config;
        let targets: Vec<LintTarget> = validated::collect(
            pending
                .entries
                .into_iter()
                .map(|entry| entry_target(entry, &found, &config_dir).map_err(NonEmptyVec::from)),
        )
        .map_err(|problems| entry_errors(&config_path, problems))?
        .into_iter()
        .flatten()
        .collect();
        (!targets.is_empty())
            .then_some(LintRequest { targets, pins: Some(pins), sources })
            .ok_or(Error::NoLibraries { path: config_path })
    }
}

fn entry_errors(config_path: &Path, problems: NonEmptyVec<(String, libraries::Problem)>) -> Error {
    let problems = problems.map(|(name, problem)| libraries::EntryError {
        path: config_path.to_path_buf(),
        name,
        problem,
    });
    Error::Config(libraries::Error::Entries { problems })
}

fn entry_target(
    entry: LibraryEntry<LibraryDirectory, LintSettings>,
    found: &BTreeMap<PathBuf, File>,
    config_dir: &Path,
) -> Result<Option<LintTarget>, (String, libraries::Problem)> {
    let library = entry.state.map_err(|problem| (entry.name.clone(), problem))?;
    let json = library.package_json(&entry.name, found).map_err(|p| (entry.name.clone(), p))?;
    let settings = entry.settings;
    let missing = || {
        (
            entry.name,
            libraries::Problem::NoCustomElements { path: library.dir.join("package.json") },
        )
    };
    match (json.get("customElements").and_then(serde_json::Value::as_str), settings.manifest) {
        (None, ManifestRequirement::Optional) => Ok(None),
        (None, ManifestRequirement::Required) => Err(missing()),
        (Some(raw), ManifestRequirement::Optional | ManifestRequirement::Required) => raw
            .parse::<PackagePath>()
            .map(|manifest| {
                Some(LintTarget {
                    manifest: manifest.join_under(&library.dir),
                    types: settings.types.map(|types| config_dir.join(types)),
                    only: settings.only,
                    except: settings.except,
                    rename: settings.rename,
                })
            })
            .map_err(|_| missing()),
    }
}

/// A file that is missing or not text cannot be read, as `std::fs::read_to_string` says.
fn unreadable(error: file::Error) -> file::Error {
    match error {
        file::Error::Missing { path } => file::Error::Read { path, cause: Cause::NOT_FOUND },
        file::Error::NotText { path } => {
            file::Error::Read { path, cause: Cause::from(ErrorKind::InvalidData) }
        }
        other @ (file::Error::Read { .. }
        | file::Error::Write { .. }
        | file::Error::ConfigChanged { .. }
        | file::Error::ConfigLocked { .. }
        | file::Error::Symlink { .. }
        | file::Error::NotToml { .. }
        | file::Error::BothConfigs { .. }
        | file::Error::Uncached { .. }) => other,
    }
}

/// A finding as `--format json` prints it.
#[derive(serde::Serialize)]
struct JsonFinding<'a> {
    kind: &'static str,
    file: &'a Path,
    line: usize,
    tag: &'a str,
    message: &'a str,
    code: &'static str,
    help: &'static str,
}

/// The finding as one line of `format`.
fn finding_line(FileFinding { file, finding }: &FileFinding, format: Format) -> String {
    let code = finding.diagnostic_code();
    let help = diagnostics::help(code);
    match format {
        Format::Text => format!(
            "{}:{}: {finding}  {help} (sofi explain {code})",
            file.display(),
            finding.line()
        ),
        // A line of text always serializes.
        Format::Json => serde_json::to_string(&JsonFinding {
            kind: "finding",
            file,
            line: finding.line(),
            tag: finding.tag().as_str(),
            message: &finding.to_string(),
            code,
            help,
        })
        .into_iter()
        .collect(),
    }
}

/// Reports one line per finding and sets a failure status when any are present.
impl IntoReport for Linted {
    fn report(self, format: Format) -> Report {
        let lines: Vec<String> =
            self.findings().iter().map(|finding| finding_line(finding, format)).collect();
        let status = lines.first().map(|_| ExitStatus::Failure).unwrap_or(ExitStatus::Success);
        Report { lines, status, ..Report::default() }
    }
}

#[cfg(test)]
mod tests {
    use alloc::collections::BTreeMap;
    use std::path::PathBuf;

    use rstest::rstest;
    use sofi_types::{
        integrity::Integrity,
        lint::{MarkupFinding, Syntax},
        pin::Pin,
    };

    use crate::{
        TestResult,
        cli::{pending_requests, round_error, round_report, run},
        command::lint::{Error, Lint},
        diagnostics,
        elements::{FileFinding, LintRequest, LintTarget, MarkupSource},
        event::Verbosity,
        exchange::{InCache, Request, Requests, Responses},
        file::File,
        report::{ExitStatus, Format},
    };

    #[test]
    fn no_libraries_reports_the_catalog_help_for_the_config_path() {
        let error = Error::NoLibraries { path: "app/sofi.toml".into() };
        let code = diagnostics::Diagnostic::code(&error).unwrap();
        assert_eq!(code, "SOFI0705");
        assert!(error.to_string().contains("app/sofi.toml"));
        assert_eq!(
            diagnostics::Diagnostic::help(&error).unwrap().to_string(),
            diagnostics::lookup(code).unwrap().help
        );
    }

    fn lint(format: Format) -> Lint {
        Lint {
            manifest: Some("button.json".into()),
            config: "sofi.toml".into(),
            types: None,
            rename: Vec::new(),
            format,
            files: vec!["page.html".into()],
            cache: None,
        }
    }

    fn page_lint_request() -> LintRequest {
        let source = MarkupSource {
            path: "page.html".into(),
            text: "<sl-buton>".to_owned(),
            syntax: Syntax::Html,
        };
        LintRequest {
            targets: vec![LintTarget {
                manifest: "button.json".into(),
                types: None,
                only: Vec::new(),
                except: Vec::new(),
                rename: Vec::new(),
            }],
            pins: None,
            sources: vec![source],
        }
    }

    fn responses(read: File) -> TestResult<Responses> {
        let finding = FileFinding {
            file: "page.html".into(),
            finding: MarkupFinding::UnknownElement {
                line: 13,
                tag: "sl-buton".parse()?,
                suggestion: Some("sl-button".to_owned()),
            },
        };
        Ok(Responses {
            read: [("page.html".into(), Ok(read))].into_iter().collect(),
            lint: [(page_lint_request(), Ok(vec![finding]))].into_iter().collect(),
            ..Responses::default()
        })
    }

    fn page() -> File {
        File::Found { path: "page.html".into(), bytes: b"<sl-buton>".to_vec(), mode: None }
    }

    #[test]
    fn the_files_are_read_before_the_generator_is_asked() -> TestResult {
        let first = run(lint(Format::Text), &Responses::default(), Verbosity::Normal);
        assert_eq!(
            pending_requests(first),
            Some((Requests::from([Request::Read("page.html".into())]), 0))
        );

        let unchecked = Responses { lint: BTreeMap::new(), ..responses(page())? };
        let round = run(lint(Format::Text), &unchecked, Verbosity::Normal);
        assert_eq!(
            pending_requests(round),
            Some((Requests::from([Request::Lint(page_lint_request())]), 0))
        );
        Ok(())
    }

    #[rstest]
    #[case::text(
        Format::Text,
        &["page.html:13: unknown element <sl-buton> (did you mean <sl-button>?)  Check the tag spelling, selected manifests and rename rules. (sofi explain SOFI0701)"]
    )]
    #[case::json(
        Format::Json,
        &[
            r#"{"kind":"finding","file":"page.html","line":13,"tag":"sl-buton","message":"unknown element <sl-buton> (did you mean <sl-button>?)","code":"SOFI0701","help":"Check the tag spelling, selected manifests and rename rules."}"#
        ]
    )]
    fn a_finding_is_reported_with_failure_status_in_either_format(
        #[case] format: Format,
        #[case] lines: &[&str],
    ) -> TestResult {
        let report = round_report(run(lint(format), &responses(page())?, Verbosity::Normal))
            .ok_or("not done")?;

        assert_eq!(
            (report.lines, report.status),
            (lines.iter().map(ToString::to_string).collect(), ExitStatus::Failure)
        );
        Ok(())
    }

    #[test]
    fn a_clean_page_is_silent() -> TestResult {
        let answered = Responses {
            lint: [(page_lint_request(), Ok(Vec::new()))].into_iter().collect(),
            ..responses(page())?
        };

        let report = round_report(run(lint(Format::Text), &answered, Verbosity::Normal))
            .ok_or("not done")?;

        assert_eq!(report.lines, [""; 0]);
        assert_eq!(report.status, ExitStatus::Success);
        Ok(())
    }

    #[test]
    fn a_missing_file_cannot_be_read() -> TestResult {
        let missing = File::Missing { path: "page.html".into() };
        let round = run(lint(Format::Text), &responses(missing)?, Verbosity::Normal);

        let error = round_error(round).ok_or("did not fail")?;

        let head: &dyn core::error::Error = &error;
        let chain = core::iter::successors(Some(head), |e| e.source());
        assert_eq!(
            chain.map(ToString::to_string).collect::<Vec<_>>(),
            ["cannot read page.html", "No such file or directory (os error 2)"]
        );
        Ok(())
    }

    #[test]
    fn lint_without_manifest_loads_libraries_from_sofi_toml() -> TestResult {
        let toml = "[dependencies]\nmy-ui = { path = \"ui\", output = \"src/ui.rs\", rename = [\"sl-*=acme-*\"] }\nhtmx = \"^2.0.0\"\n[pins]\nhtmx = { version = \"2.0.0\", integrity = \"sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==\" }\n";
        let htmx_integrity: Integrity =
            "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
                .parse()?;
        let answers = Responses {
            read: [
                (
                    PathBuf::from("sofi.toml"),
                    Ok(File::Found {
                        path: "sofi.toml".into(),
                        bytes: toml.as_bytes().to_vec(),
                        mode: None,
                    }),
                ),
                (PathBuf::from("Cargo.toml"), Ok(File::Missing { path: "Cargo.toml".into() })),
                (PathBuf::from("page.html"), Ok(page())),
                (
                    PathBuf::from("ui/package.json"),
                    Ok(File::Found {
                        path: "ui/package.json".into(),
                        bytes: br#"{"name":"my-ui","customElements":"dist/custom-elements.json"}"#
                            .to_vec(),
                        mode: None,
                    }),
                ),
                (
                    PathBuf::from("cache/htmx/package.json"),
                    Ok(File::Found {
                        path: "cache/htmx/package.json".into(),
                        bytes: br#"{"name":"htmx"}"#.to_vec(),
                        mode: None,
                    }),
                ),
            ]
            .into_iter()
            .collect(),
            cached: [(htmx_integrity, InCache::Dir("cache/htmx".into()))].into_iter().collect(),
            ..Responses::default()
        };

        let round = run(
            Lint {
                manifest: None,
                config: "sofi.toml".into(),
                types: None,
                rename: Vec::new(),
                format: Format::Text,
                files: vec!["page.html".into()],
                cache: None,
            },
            &answers,
            Verbosity::Normal,
        );
        let expected = LintRequest {
            targets: vec![LintTarget {
                manifest: PathBuf::from("ui/dist/custom-elements.json"),
                types: None,
                only: Vec::new(),
                except: Vec::new(),
                rename: vec!["sl-*=acme-*".parse()?],
            }],
            pins: Some(
                [(
                    "htmx".parse()?,
                    Pin {
                        version: "2.0.0".parse()?,
                        integrity: "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="
                            .parse()?,
                    },
                )]
                .into_iter()
                .collect(),
            ),
            sources: vec![MarkupSource {
                path: "page.html".into(),
                text: "<sl-buton>".to_owned(),
                syntax: Syntax::Html,
            }],
        };
        assert_eq!(pending_requests(round), Some((Requests::from([Request::Lint(expected)]), 0)));
        Ok(())
    }
}
