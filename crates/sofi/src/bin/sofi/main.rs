// style: legacy
//! `sofi`: Rust types from a Custom Elements Manifest.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::ExitCode,
};

mod add;
mod assets;
mod config;
mod fetch;
mod lint;
mod npmrc;
mod registry;
mod report;
mod resolve;

use clap::{Parser, Subcommand};
use config::{BackendChoice, Entry, Job, Layout, Problem, RenameRule};
use report::{Format, Mode, Report, View};
use sofi_core::{CustomDataData, Effect, Error, Errors, Generated, Impact};

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Write a Rust module for each custom-elements.json.
    #[command(after_help = "Examples:
  sofi gen custom-elements.json -o src/elements.rs
  sofi gen a.json b.json -o src/generated/ --only 'sl-*' --rename 'sl-*=acme-*' --check
  sofi gen          # every [dependencies] entry of sofi.toml

Exit status: 0 clean, 1 drift under --check, 2 error.")]
    Gen(Box<Gen>),
    /// Write a `sofi.toml` with an entry per package in `node_modules` that has
    /// a custom-elements.json.
    #[command(after_help = "Exit status: 0 written, 2 error.")]
    Init(Init),
    /// Compare the elements of two custom-elements.json files as the
    /// generated Rust sees them; exit 1 when a change is breaking.
    #[command(after_help = "Example:
  sofi diff old/custom-elements.json new/custom-elements.json --only 'sl-*'

Exit status: 0 no breaking change, 1 breaking change, 2 error.")]
    Diff(Diff),
    /// Check custom elements in HTML files and maud `html!` blocks of `.rs`
    /// files against a manifest; exit 1 when anything is found.
    #[command(after_help = "Example:
  sofi lint --manifest custom-elements.json templates/*.html src/pages.rs

Exit status: 0 no finding, 1 finding, 2 error.")]
    Lint(lint::Lint),
    /// Download the packages of `[pins]` into the cache `sofi gen` reads
    /// dependency types from (with `--manifest`, those the library's
    /// package-lock.json names); the only command that uses the network.
    #[command(after_help = "Examples:
  sofi fetch --manifest ui/custom-elements.json
  sofi fetch        # every pin of sofi.toml

The cache is $XDG_CACHE_HOME/sofi, else ~/.cache/sofi.
Exit status: 0 done, 2 error.")]
    Fetch(fetch::Fetch),
    /// Copy the JavaScript the generated import map points at, the library's
    /// built files and its dependencies from the cache, into a directory the
    /// web server serves (`sofi fetch` first).
    #[command(after_help = "Examples:
  sofi assets static/vendor --manifest ui/custom-elements.json
  sofi assets static/vendor        # the path libraries and pins of sofi.toml

Files that are already up to date are left alone.
Exit status: 0 done, 2 error.")]
    Assets(assets::Assets),
    /// Add a library from an npm registry to `sofi.toml`: resolve its tree,
    /// write the entry and the `[pins]`, and fetch the packages; a library
    /// directory is added as a path dependency.
    #[command(after_help = "Examples:
  sofi add @acme/ui-kit
  sofi add @acme/ui-kit@^1 --backend maud --output src/ui.rs
  sofi add @acme/ui-kit --registry https://npm.acme.dev/
  sofi add ../ui-kit

A pin line is printed for each package that is new (+) or changed (~).
Registries and tokens come from .npmrc.
Exit status: 0 done, 2 error.")]
    Add(add::Add),
}

#[derive(Debug, clap::Args)]
struct Diff {
    /// The manifest before.
    old: PathBuf,
    /// The manifest after.
    new: PathBuf,
    /// Directory both manifests' module paths are relative to, searched for
    /// `.d.ts` files; default: none.
    #[arg(long)]
    types: Option<PathBuf>,
    /// Only elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Skip elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    except: Vec<String>,
    /// How changes are printed on stdout: `json` is one object per line.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
}

#[derive(Debug, clap::Args)]
struct Init {
    /// The backend of every entry.
    #[arg(long, value_enum)]
    backend: Option<BackendChoice>,
}

#[derive(Debug, clap::Args)]
struct Gen {
    /// Paths to custom-elements.json files; none runs every `[dependencies]`
    /// entry of the config file instead.
    #[arg(requires = "output")]
    manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// The config file read when no manifests are given: one `[dependencies]`
    /// entry per run, keyed by the npm package name, with the keys `path`
    /// (the library directory), `output` (required path), `types` (path),
    /// `backend` (`html`, `maud`, `dioxus`, `leptos`), `layout` (`file`,
    /// `modules`, `features`), `only` and `except` (lists of tag globs) and
    /// `rename` (list of `FROM=TO`).
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// Directory of the `.d.ts` files the manifest's module paths map onto;
    /// default: `types` in package.json next to the manifest, else the
    /// manifest's directory.
    #[arg(long)]
    types: Option<PathBuf>,
    /// Only elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    /// Skip elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    except: Vec<String>,
    /// Rename tags: `FROM=TO`, patterns with the same count of `*`, none (one
    /// exact tag) or one (the rest of the tag); repeatable, the first rule
    /// that matches a tag renames it. Rust names keep the original tag.
    #[arg(long, value_name = "FROM=TO")]
    rename: Vec<RenameRule>,
    /// Write nothing; exit 1 with a diff for outputs that differ from the
    /// generated code.
    #[arg(long)]
    check: bool,
    /// `file`: a file per manifest; `modules`: `-o` is a directory with
    /// `mod.rs` and a file per element; `features`: as `modules`, each
    /// element module behind the cargo feature named after its tag.
    #[arg(long, value_enum, default_value_t = Layout::File)]
    layout: Layout,
    /// With `--layout features`, print the `[features]` table for Cargo.toml.
    #[arg(long)]
    print_features: bool,
    /// What the generated code plugs into: `maud` adds `maud::Render`,
    /// `dioxus` a component per element, `leptos` a module of leptos
    /// components.
    #[arg(long, value_enum, default_value_t = BackendChoice::Html)]
    backend: BackendChoice,
    /// How diagnostics and drift are printed on stderr: `json` is one
    /// object per line.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    format: Format,
    /// Print no diagnostics.
    #[arg(short, long)]
    quiet: bool,
    /// The package cache to read dependency types from; for tests.
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
    /// Also write VS Code `html.customData` JSON for the elements here.
    #[arg(long, value_name = "PATH")]
    vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as
    /// pseudo-elements) here.
    #[arg(long, value_name = "PATH")]
    css_data: Option<PathBuf>,
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Gen(args) => gen_command(&args),
        Command::Init(args) => exit_code(init(&args).map_or_else(
            |error| {
                print(&report::errors([error.to_string()], Format::Text));
                Outcome::Failed
            },
            |()| Outcome::Clean,
        )),
        Command::Diff(args) => exit_code(diff(&args, &mut std::io::stderr().lock())),
        Command::Lint(args) => {
            exit_code(lint::lint(&args, &mut std::io::stderr().lock()))
        }
        Command::Assets(args) => exit_code(
            assets::assets(&args, &mut std::io::stdout().lock()).map_or_else(
                |error| {
                    print(&report::errors([error.to_string()], Format::Text));
                    Outcome::Failed
                },
                |()| Outcome::Clean,
            ),
        ),
        Command::Add(args) => {
            exit_code(add::add(&args, &mut std::io::stdout().lock()).map_or_else(
                |error| {
                    print(&report::errors(
                        std::iter::once(error.to_string())
                            .chain(error.help().map(|help| format!("help: {help}"))),
                        Format::Text,
                    ));
                    Outcome::Failed
                },
                |()| Outcome::Clean,
            ))
        }
        Command::Fetch(args) => exit_code(
            fetch::fetch(&args, &mut std::io::stdout().lock()).map_or_else(
                |error| {
                    print(&report::errors([error.to_string()], Format::Text));
                    Outcome::Failed
                },
                |()| Outcome::Clean,
            ),
        ),
    }
}

/// How a command ended; a run of several parts ends as its worst part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Outcome {
    /// Nothing to report.
    Clean,
    /// Drift under `--check`, a breaking change, a lint finding.
    Drift,
    /// An error.
    Failed,
}

/// 0 clean, 1 drift, 2 error.
fn exit_code(outcome: Outcome) -> ExitCode {
    match outcome {
        Outcome::Clean => ExitCode::SUCCESS,
        Outcome::Drift => ExitCode::from(1),
        Outcome::Failed => ExitCode::from(2),
    }
}

/// Runs `sofi gen`.
fn gen_command(args: &Gen) -> ExitCode {
    let run = run(args);
    print(&run.report);
    exit_code(run.outcome)
}

/// Prints the report's lines.
fn print(report: &Report) {
    // A closed stream only loses the notes, not the run.
    drop(
        report
            .stdout
            .iter()
            .try_for_each(|line| writeln!(std::io::stdout(), "{line}")),
    );
    drop(
        report
            .stderr
            .iter()
            .try_for_each(|line| writeln!(std::io::stderr(), "{line}")),
    );
}

/// What a run of `sofi gen` produced.
struct Run {
    report: Report,
    /// The worst of its jobs.
    outcome: Outcome,
}

/// Every job of the flags or the config file, each planned, written or
/// checked, with what it says.
fn run(args: &Gen) -> Run {
    let view = View {
        mode: if args.check { Mode::Check } else { Mode::Write },
        format: args.format,
        quiet: args.quiet,
        features: args.print_features,
    };
    match jobs(args) {
        Err(problems) => Run {
            report: report::errors(
                problems.iter().map(ToString::to_string),
                view.format,
            ),
            outcome: Outcome::Failed,
        },
        Ok(jobs) => {
            let runs: Vec<Run> =
                jobs.iter().map(|job| run_job(job, args, view)).collect();
            Run {
                outcome: runs
                    .iter()
                    .map(|run| run.outcome)
                    .max()
                    .unwrap_or(Outcome::Clean),
                report: runs.into_iter().map(|run| run.report).collect(),
            }
        }
    }
}

/// The job given by flags, else every entry of the config file.
fn jobs(args: &Gen) -> Result<Vec<Job>, Vec<Problem>> {
    args.output
        .as_ref()
        .filter(|_| !args.manifests.is_empty())
        .map_or_else(
            || {
                std::fs::read_to_string(&args.config)
                    .map_err(|error| {
                        vec![Problem::Config {
                            path: args.config.clone(),
                            message: format!("cannot read: {error}"),
                        }]
                    })
                    .and_then(|text| {
                        config::parse_config(
                            &args.config,
                            &text,
                            args.print_features,
                            args.cache
                                .clone()
                                .or_else(sofi_core::cache_root)
                                .as_deref(),
                        )
                    })
            },
            |output| {
                if args.print_features && args.layout != Layout::Features {
                    return Err(vec![Problem::PrintFeatures {
                        layout: args.layout.name(),
                    }]);
                }
                Job::try_from(Entry {
                    manifests: args.manifests.clone(),
                    output: output.clone(),
                    types: args.types.clone(),
                    backend: args.backend,
                    layout: args.layout,
                    only: args.only.clone(),
                    except: args.except.clone(),
                    rename: args.rename.clone(),
                    pins: None,
                })
                .map(|job| vec![job])
            },
        )
        .map(|jobs| {
            jobs.into_iter()
                .map(|job| job.cache(args.cache.clone()))
                .collect()
        })
}

/// Writes or checks the plan of `job`, then the editor data when asked for.
fn run_job(job: &Job, flags: &Gen, view: View) -> Run {
    let plan = job.plan(|manifest| {
        module_name(
            manifest,
            std::fs::read_to_string(sibling_package_json(manifest))
                .ok()
                .as_deref(),
        )
    });
    let root = job.target().root();
    let result = match view.mode {
        Mode::Check => plan.check(root),
        Mode::Write => plan.write_to(root),
    };
    let (said, outcome) = match result {
        Ok(effects) => {
            let editor = match view.mode {
                Mode::Write => write_editor_data(flags, job),
                Mode::Check => Ok(()),
            };
            let drift =
                view.mode == Mode::Check && effects.iter().any(Effect::changes_disk);
            let failure = editor
                .as_ref()
                .err()
                .map(|error| report::errors([error.to_string()], view.format))
                .unwrap_or_default();
            (
                [report::effects(&effects, view), failure]
                    .into_iter()
                    .collect::<Report>(),
                match (editor.is_ok(), drift) {
                    (false, _) => Outcome::Failed,
                    (true, true) => Outcome::Drift,
                    (true, false) => Outcome::Clean,
                },
            )
        }
        Err(errors) => (
            report::errors(
                errors.into_iter().map(|error| error.to_string()),
                view.format,
            ),
            Outcome::Failed,
        ),
    };
    Run {
        report: said,
        outcome,
    }
}

/// Writes the `--vscode-data` and `--css-data` files that were asked for,
/// from the elements of every manifest of `job` under their renamed tags.
fn write_editor_data(flags: &Gen, job: &Job) -> Result<(), Errors> {
    if flags.vscode_data.is_none() && flags.css_data.is_none() {
        return Ok(());
    }
    let editor: Vec<sofi_core::CustomDataElement> = job
        .manifests()
        .iter()
        .map(|manifest| job.editor_elements(manifest).generate())
        .collect::<Result<Vec<_>, Errors>>()?
        .iter()
        .flat_map(|generated| CustomDataData::from(generated).0)
        .collect();
    [
        (&flags.vscode_data, html_data(&editor)),
        (&flags.css_data, css_data(&editor)),
    ]
    .into_iter()
    .filter_map(|(path, value)| path.as_ref().map(|path| (path, value)))
    .try_for_each(|(path, value)| {
        std::fs::write(path, format!("{value:#}\n")).map_err(|source| {
            Errors::from(Error::Write {
                path: path.clone(),
                source,
            })
        })
    })
}

/// An error of `sofi init`.
#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error(transparent)]
    Core(#[from] Error),
    #[error("{} exists, not overwriting it", path.display())]
    ConfigExists { path: PathBuf },
    #[error("no custom-elements.json in node_modules")]
    NoManifests,
}

/// `generated`, or `None` when its only errors are [`Error::NothingSelected`]:
/// a selection that keeps no element of one side is an empty side for `diff`,
/// where the element may exist on the other side only. Else the errors as text.
fn side(generated: Result<Generated, Errors>) -> Result<Option<Generated>, String> {
    generated.map(Some).or_else(|errors| {
        let text = errors.to_string();
        errors
            .into_iter()
            .all(|error| {
                matches!(
                    error,
                    Error::NothingSelected { .. } | Error::NoElements { .. }
                )
            })
            .then_some(None)
            .ok_or(text)
    })
}

/// Prints the changes from `args.old` to `args.new` on stdout; failure when
/// one is breaking or a manifest cannot be read.
fn diff(args: &Diff, stderr: &mut impl std::io::Write) -> Outcome {
    use std::io::Write as _;
    let module = |manifest: &Path| {
        let elements = sofi_core::html::Elements::new(manifest)
            .only(&args.only)
            .except(&args.except);
        args.types
            .iter()
            .fold(elements, sofi_core::Elements::types)
            .generate()
    };
    let changes = side(module(&args.old)).and_then(|old| {
        Ok(sofi_core::diff(
            old.as_ref(),
            side(module(&args.new))?.as_ref(),
        ))
    });
    let changes = match changes {
        Ok(changes) => changes,
        Err(error) => {
            return report::fail(stderr, error, args.format);
        }
    };
    let mut stdout = std::io::stdout().lock();
    for change in &changes {
        let impact = match change.impact {
            Impact::Breaking => "breaking",
            Impact::Additive => "additive",
        };
        let line = match args.format {
            Format::Json => serde_json::json!({
                "kind": "change",
                "impact": impact,
                "tag": change.tag,
                "change": change.what,
            })
            .to_string(),
            Format::Text => format!("{impact} <{}> {}", change.tag, change.what),
        };
        if writeln!(stdout, "{line}").is_err() {
            break;
        }
    }
    if changes
        .iter()
        .any(|change| change.impact == Impact::Breaking)
    {
        Outcome::Drift
    } else {
        Outcome::Clean
    }
}

/// VS Code `html.customData`: tags with their attributes and literal values.
fn html_data(elements: &[sofi_core::CustomDataElement]) -> serde_json::Value {
    let tags: Vec<serde_json::Value> = elements
        .iter()
        .map(|element| {
            let attributes: Vec<serde_json::Value> = element
                .attributes
                .iter()
                .map(|attribute| {
                    let values: Vec<serde_json::Value> = attribute
                        .values
                        .iter()
                        .map(|value| serde_json::json!({ "name": value }))
                        .collect();
                    serde_json::json!({
                        "name": attribute.name,
                        "description": attribute.description.as_deref().unwrap_or_default(),
                        "values": values,
                    })
                })
                .collect();
            serde_json::json!({
                "name": element.tag,
                "description": element.description.as_deref().unwrap_or_default(),
                "attributes": attributes,
            })
        })
        .collect();
    serde_json::json!({ "version": 1.1, "tags": tags })
}

/// VS Code `css.customData`: custom properties and `::part()` pseudo-elements.
fn css_data(elements: &[sofi_core::CustomDataElement]) -> serde_json::Value {
    let properties: Vec<serde_json::Value> = elements
        .iter()
        .flat_map(|element| &element.css_properties)
        .map(|item| serde_json::json!({ "name": item.name, "description": item.description }))
        .collect();
    let parts: Vec<serde_json::Value> = elements
        .iter()
        .flat_map(|element| {
            element.parts.iter().map(move |item| {
                serde_json::json!({
                    "name": format!("::part({})", item.name),
                    "description": format!("{}: {}", element.tag, item.description),
                })
            })
        })
        .collect();
    serde_json::json!({ "version": 1.1, "properties": properties, "pseudoElements": parts })
}

/// Writes `sofi.toml` in the working directory for the packages in
/// `node_modules`.
fn init(args: &Init) -> Result<(), CliError> {
    let config = PathBuf::from("sofi.toml");
    if config.exists() {
        return Err(CliError::ConfigExists { path: config });
    }
    let quote = |text: &str| toml::Value::from(text).to_string();
    let backend = args
        .backend
        .map(|backend| format!("backend = \"{}\", ", backend.name()))
        .unwrap_or_default();
    // A path dependency needs the package name and `customElements`, so a
    // package without either is skipped.
    let entries: Vec<String> = packages(Path::new("node_modules"))
        .iter()
        .filter_map(|package| {
            let package_json =
                std::fs::read_to_string(package.join("package.json")).ok();
            let name = package_field(package_json.as_deref(), &["name"])?;
            let manifest = package
                .join(package_field(package_json.as_deref(), &["customElements"])?);
            let output = Path::new("src/elements")
                .join(module_name(&manifest, package_json.as_deref()))
                .with_extension("rs");
            manifest.is_file().then(|| {
                format!(
                    "{} = {{ path = {}, {backend}output = {} }}\n",
                    quote(&name),
                    quote(&package.display().to_string()),
                    quote(&output.display().to_string())
                )
            })
        })
        .collect();
    if entries.is_empty() {
        return Err(CliError::NoManifests);
    }
    std::fs::write(&config, format!("[dependencies]\n{}", entries.concat())).map_err(
        |source| Error::Write {
            path: config,
            source,
        },
    )?;
    Ok(())
}

/// The package directories in `node_modules`, scoped ones included, sorted.
fn packages(node_modules: &Path) -> Vec<PathBuf> {
    let dirs = |dir: &Path| -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.is_dir()
                    && !path
                        .file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
            })
            .collect();
        dirs.sort();
        dirs
    };
    dirs(node_modules)
        .into_iter()
        .flat_map(|dir| {
            if dir
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('@'))
            {
                dirs(&dir)
            } else {
                vec![dir]
            }
        })
        .collect()
}

fn read(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(|source| Error::Read {
        path: path.to_path_buf(),
        source,
    })
}

fn manifest_dir(manifest: &Path) -> PathBuf {
    manifest
        .parent()
        .map_or_else(PathBuf::new, Path::to_path_buf)
}

fn sibling_package_json(manifest: &Path) -> PathBuf {
    manifest_dir(manifest).join("package.json")
}

/// A string field of package.json.
fn package_field(package_json: Option<&str>, keys: &[&str]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(package_json?).ok()?;
    keys.iter()
        .find_map(|key| value.get(key)?.as_str().map(str::to_owned))
}

/// The output file stem: package.json `name` without its scope, else the
/// manifest's file stem, as a Rust module name.
fn module_name(manifest: &Path, package_json: Option<&str>) -> String {
    let name = package_field(package_json, &["name"])
        .and_then(|name| name.rsplit('/').next().map(str::to_owned))
        .or_else(|| {
            manifest
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    rust_name(&name)
}

/// `name` as a Rust module name.
fn rust_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    reason = "a failed setup step should fail the test"
)]
mod tests {
    use sofi_core::{Error, Errors};

    use super::side;

    #[test]
    fn a_side_with_only_nothing_selected_is_empty() {
        let nothing = Errors::from(Error::NothingSelected {
            manifest: "a.json".into(),
            hint: None,
        });
        assert!(side(Err(nothing)).unwrap().is_none());
    }

    #[test]
    fn a_side_with_another_error_fails_with_its_text() {
        let text = side(Err(Errors::from(Error::OutDir))).err();
        assert_eq!(
            text.as_deref(),
            Some("OUT_DIR is not set, run from a build script")
        );
    }
}
