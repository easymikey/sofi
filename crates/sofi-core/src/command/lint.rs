//! `sofi lint`: custom elements in HTML and maud files against configured or explicit manifests.
//! The generator knows the elements and the markup, so the checking is one
//! request the shell serves; the plan reads the files (and config/libraries when
//! `--manifest` is omitted) and says what came back.

use alloc::collections::BTreeMap;
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use sofi_types::validated::{NonEmptyVec, collect_validated};

use crate::{
    codegen::{RenameRule, TagGlob},
    command::{
        Command,
        generate::libraries::{
            Entry as LibraryEntryError, Error as LibrariesError, LibraryDirectory, Origin,
            Problem as LibraryProblem, Release, in_cache, package_json, pin_in_range,
        },
    },
    config::{Dependency, Source, read_file},
    elements::{FileFinding, LintRequest, LintTarget, MarkupSource, Syntax},
    error,
    exchange::{CacheKeys, InCache},
    exports::PackagePath,
    file::{self, Cause, File, Paths},
    integrity::Integrity,
    package_name::PackageName,
    pin::Pins,
    plan::{
        Plan, Project,
        answer::{Cached, Linted, Read},
    },
    report::{ExitStatus, Format, IntoReport, Report},
};

/// Finds unknown custom elements in HTML and maud files.
#[derive(Debug, Clone, clap::Args)]
pub struct Lint {
    /// The custom-elements.json the markup uses [default: libraries configured in `sofi.toml`]
    #[arg(long, value_name = "PATH", conflicts_with = "config")]
    pub manifest: Option<PathBuf>,
    /// Read libraries from this config file when `--manifest` is omitted
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub config: PathBuf,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long, requires = "manifest")]
    pub types: Option<PathBuf>,
    /// Rename tags as `sofi gen --rename` does, for example `sl-*=acme-*`; repeatable, the first rule that matches renames the tag
    #[arg(long, value_name = "FROM=TO")]
    pub rename: Vec<RenameRule>,
    /// How markup findings are printed on stdout: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub format: Format,
    /// HTML files, and `.rs` files whose maud `html! { … }` blocks are checked
    #[arg(required = true)]
    pub files: Vec<PathBuf>,
    /// The package cache to read dependency manifests and types from; for tests
    #[arg(long, hide = true)]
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
        .ready(lint) //                   pure:   the flags are the first value
        .read() //                        effect: the files to check
        .try_map(lint_manifest_request) // pure:   Read<Lint> -> LintRequest
        .lint() //                        effect: the generator checks them
        .report() //                      pure:   Linted -> Report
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
#[derive(Debug, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// A file to check cannot be read: its words are the file's own.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Unreadable(#[from] file::Error),
    /// The config file or one of its library entries cannot be used.
    #[error(transparent)]
    #[diagnostic(transparent)]
    Config(#[from] LibrariesError),
    /// The config file has no custom element libraries to lint against.
    #[error("{} has no custom element libraries to lint against", path.display())]
    #[diagnostic(help(
        "add a library with `customElements` in package.json or pass --manifest <PATH>"
    ))]
    NoLibraries {
        /// The config file.
        path: PathBuf,
    },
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

enum LintSource {
    Directory(PathBuf),
    Registry(Release),
}

struct LintEntry<S> {
    name: String,
    types: Option<PathBuf>,
    only: Vec<TagGlob>,
    except: Vec<TagGlob>,
    rename: Vec<RenameRule>,
    requires_custom_elements: bool,
    state: Result<S, LibraryProblem>,
}

struct LintConfig<S> {
    config_path: PathBuf,
    config_dir: PathBuf,
    pins: Pins,
    sources: Vec<MarkupSource>,
    entries: Vec<LintEntry<S>>,
}

impl LintConfig<LintSource> {
    fn from_read(read: Read<Lint>) -> Result<Self, error::Error> {
        let (Lint { config: asked, rename: cli_rename, .. }, config_file, files, _) =
            read.into_config_parts();
        let sources = parse_sources(files)?;
        let (path, text) = config_file.ok_or(file::Error::Missing { path: asked })?.into_text()?;
        let (dir, config) = read_file(&path, &text)
            .map_err(|problems| error::Error::from(LibrariesError::Config { problems }))?;
        let cx = LintConfigContext {
            cli_rename: &cli_rename,
            dir: &dir,
            config_path: &path,
            pins: &config.pins,
        };
        let entries = lint_entries(config.dependencies, &cx);
        Ok(Self { config_path: path, config_dir: dir, pins: config.pins, sources, entries })
    }

    fn locate_libraries(cached: Cached<Self>) -> LintConfig<LibraryDirectory> {
        let (pending, found) = cached.into_parts();
        let cache_entries: BTreeMap<Integrity, InCache> =
            pending.cache_keys().into_iter().zip(found).collect();
        let entries =
            pending.entries.into_iter().map(|entry| locate_entry(entry, &cache_entries)).collect();
        LintConfig {
            config_path: pending.config_path,
            config_dir: pending.config_dir,
            pins: pending.pins,
            sources: pending.sources,
            entries,
        }
    }
}

struct LintConfigContext<'a> {
    cli_rename: &'a [RenameRule],
    dir: &'a Path,
    config_path: &'a Path,
    pins: &'a Pins,
}

fn lint_entries(
    dependencies: BTreeMap<PackageName, Dependency>,
    cx: &LintConfigContext<'_>,
) -> Vec<LintEntry<LintSource>> {
    dependencies.into_iter().map(|(name, dep)| lint_entry(name.to_string(), dep, cx)).collect()
}

fn lint_entry(name: String, dep: Dependency, cx: &LintConfigContext<'_>) -> LintEntry<LintSource> {
    let (source, types, only, except, rename, requires_custom_elements) = match dep {
        Dependency::WithOutput(lib) => (
            lib.source,
            lib.settings.types,
            lib.settings.only,
            lib.settings.except,
            lib.settings.rename,
            true,
        ),
        Dependency::WithoutOutput(source, opts) => {
            let requires_ce = !opts.is_empty();
            (source, opts.types, opts.only, opts.except, opts.rename, requires_ce)
        }
    };
    let rename = rename.into_iter().chain(cx.cli_rename.iter().cloned()).collect();
    let state = match &source {
        Source::Path(rel) => Ok(LintSource::Directory(cx.dir.join(rel))),
        Source::Registry(range) => {
            pin_in_range(&name, range, cx.config_path, cx.pins).map(LintSource::Registry)
        }
    };
    LintEntry { name, types, only, except, rename, requires_custom_elements, state }
}

fn locate_entry(
    entry: LintEntry<LintSource>,
    cache_entries: &BTreeMap<Integrity, InCache>,
) -> LintEntry<LibraryDirectory> {
    let state = entry.state.and_then(|source| match source {
        LintSource::Directory(dir) => Ok(LibraryDirectory { dir, origin: Origin::Path }),
        LintSource::Registry(key) => in_cache(cache_entries.get(&key.integrity), key),
    });
    LintEntry {
        name: entry.name,
        types: entry.types,
        only: entry.only,
        except: entry.except,
        rename: entry.rename,
        requires_custom_elements: entry.requires_custom_elements,
        state,
    }
}

impl CacheKeys for LintConfig<LintSource> {
    fn cache_keys(&self) -> Vec<Integrity> {
        self.entries
            .iter()
            .filter_map(|entry| match entry.state.as_ref() {
                Ok(LintSource::Registry(release)) => Some(release.integrity.clone()),
                Ok(LintSource::Directory(_)) | Err(_) => None,
            })
            .collect()
    }
}

impl Paths for LintConfig<LibraryDirectory> {
    fn paths(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter_map(|entry| entry.state.as_ref().ok())
            .map(|folder| folder.dir.join("package.json"))
            .collect()
    }
}

impl LintConfig<LibraryDirectory> {
    fn into_request(read: Read<Self>) -> Result<LintRequest, Error> {
        let (pending, files) = read.into_parts();
        let found: BTreeMap<PathBuf, File> = pending.paths().into_iter().zip(files).collect();
        let config_path = &pending.config_path;
        let config_dir = &pending.config_dir;
        let targets: Vec<LintTarget> = collect_validated(
            pending
                .entries
                .into_iter()
                .map(|entry| entry_target(entry, &found, config_dir).map_err(NonEmptyVec::from)),
        )
        .map_err(|problems| entry_errors(config_path, problems))?
        .into_iter()
        .flatten()
        .collect();
        (!targets.is_empty())
            .then_some(LintRequest { targets, pins: Some(pending.pins), sources: pending.sources })
            .ok_or(Error::NoLibraries { path: pending.config_path })
    }
}

fn entry_errors(config_path: &Path, problems: NonEmptyVec<(String, LibraryProblem)>) -> Error {
    let problems = problems
        .into_iter()
        .map(|(name, problem)| LibraryEntryError { path: config_path.to_path_buf(), name, problem })
        .collect();
    Error::Config(LibrariesError::Entries { problems })
}

fn entry_target(
    entry: LintEntry<LibraryDirectory>,
    found: &BTreeMap<PathBuf, File>,
    config_dir: &Path,
) -> Result<Option<LintTarget>, (String, LibraryProblem)> {
    let dir = entry.state.map_err(|problem| (entry.name.clone(), problem))?;
    let pkg_path = dir.dir.join("package.json");
    let file =
        found.get(&pkg_path).cloned().unwrap_or_else(|| File::Missing { path: pkg_path.clone() });
    let json = package_json(&pkg_path, &dir.origin, file).map_err(|p| (entry.name.clone(), p))?;
    let field = |key: &str| json.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
    let pkg_name = field("name");
    if pkg_name.as_deref() != Some(&entry.name) {
        return Err((
            entry.name.clone(),
            LibraryProblem::NameMismatch {
                name: entry.name,
                path: pkg_path,
                found: pkg_name.unwrap_or_default(),
            },
        ));
    }
    match field("customElements") {
        None if !entry.requires_custom_elements => Ok(None),
        Some(raw) => raw
            .parse::<PackagePath>()
            .map(|ce_path| {
                Some(LintTarget {
                    manifest: ce_path.join_under(&dir.dir),
                    types: entry.types.map(|t| config_dir.join(t)),
                    only: entry.only,
                    except: entry.except,
                    rename: entry.rename,
                })
            })
            .map_err(|_| (entry.name, LibraryProblem::NoCustomElements { path: pkg_path })),
        None => Err((entry.name, LibraryProblem::NoCustomElements { path: pkg_path })),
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
}

/// The finding as one line of `format`.
fn finding_line(FileFinding { file, finding }: &FileFinding, format: Format) -> String {
    match format {
        Format::Text => format!("{}:{}: {finding}", file.display(), finding.line()),
        // A line of text always serializes.
        Format::Json => serde_json::to_string(&JsonFinding {
            kind: "finding",
            file,
            line: finding.line(),
            tag: finding.tag().as_str(),
            message: &finding.to_string(),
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
    use super::*;
    use crate::{
        cli::{pending_requests, round_error, round_report, run},
        elements::MarkupFinding,
        event::Verbosity,
        exchange::{Request, Requests, Responses},
    };
    use rstest::rstest;

    type Fallible = Result<(), Box<dyn core::error::Error>>;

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

    fn responses(read: File) -> Result<Responses, Box<dyn core::error::Error>> {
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
    fn the_files_are_read_before_the_generator_is_asked() -> Fallible {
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
        &["page.html:13: unknown element <sl-buton> (did you mean <sl-button>?)"]
    )]
    #[case::json(
        Format::Json,
        &[
            r#"{"kind":"finding","file":"page.html","line":13,"tag":"sl-buton","message":"unknown element <sl-buton> (did you mean <sl-button>?)"}"#
        ]
    )]
    fn a_finding_is_reported_with_failure_status_in_either_format(
        #[case] format: Format,
        #[case] lines: &[&str],
    ) -> Fallible {
        let report = round_report(run(lint(format), &responses(page())?, Verbosity::Normal))
            .ok_or("not done")?;

        assert_eq!(
            (report.lines, report.status),
            (lines.iter().map(ToString::to_string).collect(), ExitStatus::Failure)
        );
        Ok(())
    }

    #[test]
    fn a_clean_page_is_silent() -> Fallible {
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
    fn a_missing_file_cannot_be_read() -> Fallible {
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
    fn lint_without_manifest_loads_libraries_from_sofi_toml() -> Fallible {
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
                    crate::pin::Pin {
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
