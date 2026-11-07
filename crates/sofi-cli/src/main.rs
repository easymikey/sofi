// style: legacy
//! `sofi`: Rust types from a Custom Elements Manifest.

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

mod lint;

use clap::{Parser, Subcommand};
use sofi_core::{Diagnostic, Error, Impact};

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
  sofi gen a.json b.json -o src/generated/ --tags 'sl-*' --check
  sofi gen          # every [[gen]] entry of sofi.toml")]
    Gen(Box<Gen>),
    /// Write a `sofi.toml` with an entry per package in `node_modules` that has
    /// a custom-elements.json.
    Init(Init),
    /// Compare the elements of two custom-elements.json files as the
    /// generated Rust sees them; exit 1 when a change is breaking.
    #[command(after_help = "Example:
  sofi diff old/custom-elements.json new/custom-elements.json --tags 'sl-*'")]
    Diff(Diff),
    /// Check custom elements in HTML files and maud `html!` blocks of `.rs`
    /// files against a manifest; exit 1 when anything is found.
    #[command(after_help = "Example:
  sofi lint --manifest custom-elements.json templates/*.html src/pages.rs")]
    Lint(lint::Lint),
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
    package: Option<PathBuf>,
    /// Only elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    tags: Vec<String>,
    /// Skip elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    exclude_tags: Vec<String>,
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
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent command-line flags"
)]
struct Gen {
    /// Paths to custom-elements.json files; none runs every `[[gen]]` entry
    /// of the config file instead.
    #[arg(requires = "output")]
    manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest.
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// The config file read when no manifests are given.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// Directory the manifest's module paths are relative to, searched for
    /// `.d.ts` files; default: `types` in package.json next to the manifest,
    /// else the manifest's directory.
    #[arg(long)]
    package: Option<PathBuf>,
    /// Only elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    tags: Vec<String>,
    /// Skip elements whose tag matches one of these `*` globs.
    #[arg(long, value_delimiter = ',')]
    exclude_tags: Vec<String>,
    /// Rename tags starting with this prefix (default: every tag) to
    /// `--tag-prefix-to`; Rust names keep the original tag.
    #[arg(long, default_value = "")]
    tag_prefix_from: String,
    /// The prefix that replaces `--tag-prefix-from`.
    #[arg(long, default_value = "")]
    tag_prefix_to: String,
    /// Appended to every renamed tag.
    #[arg(long, default_value = "")]
    tag_suffix: String,
    /// Write nothing; exit 1 with a diff for outputs that differ from the
    /// generated code.
    #[arg(long)]
    check: bool,
    /// `-o` is a directory: `mod.rs` with shared items and a file per
    /// element (html and maud backends).
    #[arg(long)]
    split: bool,
    /// With `--split`, each element module behind the cargo feature named
    /// after its tag.
    #[arg(long, requires = "split")]
    features: bool,
    /// With `--features`, print the `[features]` table for Cargo.toml.
    #[arg(long, requires = "features")]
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
    /// After the first run, regenerate whenever an input file changes;
    /// Ctrl-C ends it.
    #[arg(long)]
    watch: bool,
    /// Print no diagnostics.
    #[arg(short, long)]
    quiet: bool,
    /// Also write VS Code `html.customData` JSON for the elements here.
    #[arg(long, value_name = "PATH")]
    vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as
    /// pseudo-elements) here.
    #[arg(long, value_name = "PATH")]
    css_data: Option<PathBuf>,
}

fn main() -> ExitCode {
    let mut stderr = std::io::stderr().lock();
    let cli = Cli::parse();
    let args = match &cli.command {
        Command::Gen(args) => args,
        Command::Init(args) => {
            return finish(
                init(args).map(|()| Outcome::Clean),
                Format::Text,
                &mut stderr,
            );
        }
        Command::Diff(args) => return diff(args, &mut stderr),
        Command::Lint(args) => return lint::lint(args, &mut stderr),
    };
    let format = args.format;
    let mut inputs = Vec::new();
    let code = finish(run(args, &mut stderr, &mut inputs), format, &mut stderr);
    if !args.watch {
        return code;
    }
    let mut seen = mtimes(&inputs);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if mtimes(&inputs) != seen {
            inputs.clear();
            finish(run(args, &mut stderr, &mut inputs), format, &mut stderr);
            seen = mtimes(&inputs);
        }
    }
}

/// Prints a run's drift or error; its exit code.
fn finish(
    result: Result<Outcome, CliError>,
    format: Format,
    stderr: &mut impl std::io::Write,
) -> ExitCode {
    // Nothing is left to report to if stderr is closed, so write errors are
    // dropped.
    match result {
        Ok(Outcome::Clean) => ExitCode::SUCCESS,
        Ok(Outcome::Drift(drifts)) => {
            for drift in drifts {
                if write_diff(stderr, &drift, format).is_err() {
                    break;
                }
            }
            ExitCode::FAILURE
        }
        Err(error) => {
            drop(writeln!(stderr, "sofi: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// Prints the changes from `args.old` to `args.new` on stdout; failure when
/// one is breaking or a manifest cannot be read.
fn diff(args: &Diff, stderr: &mut impl std::io::Write) -> ExitCode {
    use std::io::Write as _;
    let options = sofi_core::Options {
        package: args.package.as_deref(),
        tags: &args.tags,
        exclude_tags: &args.exclude_tags,
        ..sofi_core::Options::default()
    };
    let changes = read(&args.old).and_then(|old| {
        let new = read(&args.new)?;
        sofi_core::diff(&old, &new, &options)
    });
    let changes = match changes {
        Ok(changes) => changes,
        Err(error) => {
            drop(writeln!(stderr, "sofi: {error}"));
            return ExitCode::FAILURE;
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
                "kind": impact,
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
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The modification time of each path, `None` when it cannot be read; a
/// change between two calls means an input changed.
fn mtimes(paths: &[PathBuf]) -> Vec<Option<std::time::SystemTime>> {
    paths
        .iter()
        .map(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .collect()
}

/// How `sofi gen` prints diagnostics and drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Format {
    Text,
    Json,
}

/// A `sofi_core::Backend` as a command line or config value.
#[derive(Debug, Clone, Copy, Default, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum BackendChoice {
    #[default]
    Html,
    Maud,
    Dioxus,
    Leptos,
}

/// One generation: the `sofi gen` flags, or a `[[gen]]` entry of the config.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    manifests: Vec<PathBuf>,
    output: PathBuf,
    #[serde(default)]
    package: Option<PathBuf>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    exclude_tags: Vec<String>,
    #[serde(default)]
    tag_prefix_from: String,
    #[serde(default)]
    tag_prefix_to: String,
    #[serde(default)]
    tag_suffix: String,
    #[serde(default)]
    backend: BackendChoice,
    #[serde(default)]
    split: bool,
    #[serde(default)]
    features: bool,
}

/// The config file: a list of `[[gen]]` tables.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(rename = "gen")]
    jobs: Vec<Job>,
}

/// How a run ended without an error.
#[derive(Debug)]
enum Outcome {
    Clean,
    /// `--check` found these outputs out of date.
    Drift(Vec<Drift>),
}

/// An output whose file differs from the freshly generated code.
#[derive(Debug)]
struct Drift {
    path: PathBuf,
    /// The file as it is, empty when missing.
    old: String,
    new: String,
}

/// The first 40 lines of the unified diff from the file to the fresh code.
/// In `json`, one `drift` object with the whole diff.
fn write_diff(
    out: &mut impl std::io::Write,
    drift: &Drift,
    format: Format,
) -> std::io::Result<()> {
    let path = drift.path.display().to_string();
    let diff = similar::TextDiff::from_lines(&drift.old, &drift.new)
        .unified_diff()
        .header(&path, "generated")
        .to_string();
    if format == Format::Json {
        let line = serde_json::json!({ "kind": "drift", "path": path, "diff": diff });
        return writeln!(out, "{line}");
    }
    for line in diff.lines().take(40) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// An error of the run itself, before core is reached.
#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error(transparent)]
    Core(#[from] Error),
    #[error("-o {} is a file but {count} manifests were given", path.display())]
    FileForMany { path: PathBuf, count: usize },
    #[error("{} and {} both write {}", first.display(), second.display(), output.display())]
    SameOutput {
        first: PathBuf,
        second: PathBuf,
        output: PathBuf,
    },
    #[error("{} exists, not overwriting it", path.display())]
    ConfigExists { path: PathBuf },
    #[error("no custom-elements.json in node_modules")]
    NoManifests,
    #[error("--split writes a directory for one manifest, not {}", path.display())]
    SplitTarget { path: PathBuf },
    #[error("{}: {message}", path.display())]
    Config { path: PathBuf, message: String },
}

/// Pushes every file the run read, or tried to, onto `inputs`.
fn run(
    args: &Gen,
    stderr: &mut impl std::io::Write,
    inputs: &mut Vec<PathBuf>,
) -> Result<Outcome, CliError> {
    let mut drift = Vec::new();
    if args.manifests.is_empty() {
        inputs.push(args.config.clone());
    }
    for job in jobs(args)? {
        if let Outcome::Drift(found) = run_job(&job, args, stderr, inputs)? {
            drift.extend(found);
        }
    }
    Ok(if drift.is_empty() {
        Outcome::Clean
    } else {
        Outcome::Drift(drift)
    })
}

impl BackendChoice {
    /// The port that generates this choice.
    const fn backend(self) -> &'static dyn sofi_core::Backend {
        match self {
            Self::Html => &sofi_core::HtmlBackend,
            Self::Maud => &sofi_maud::MaudBackend,
            Self::Dioxus => &sofi_dioxus::DioxusBackend,
            Self::Leptos => &sofi_leptos::LeptosBackend,
        }
    }
}

/// The job given by flags, else every entry of the config file, with paths
/// relative to the config file's directory.
fn jobs(args: &Gen) -> Result<Vec<Job>, CliError> {
    if let Some(output) = args.output.as_ref().filter(|_| !args.manifests.is_empty()) {
        return Ok(vec![Job {
            manifests: args.manifests.clone(),
            output: output.clone(),
            package: args.package.clone(),
            tags: args.tags.clone(),
            exclude_tags: args.exclude_tags.clone(),
            tag_prefix_from: args.tag_prefix_from.clone(),
            tag_prefix_to: args.tag_prefix_to.clone(),
            tag_suffix: args.tag_suffix.clone(),
            backend: args.backend,
            split: args.split,
            features: args.features,
        }]);
    }
    let text = read(&args.config)?;
    let config: Config = toml::from_str(&text).map_err(|error| CliError::Config {
        path: args.config.clone(),
        message: error.message().to_owned(),
    })?;
    let dir = manifest_dir(&args.config);
    Ok(config
        .jobs
        .into_iter()
        .map(|job| Job {
            manifests: job.manifests.iter().map(|path| dir.join(path)).collect(),
            output: dir.join(&job.output),
            package: job.package.map(|path| dir.join(path)),
            ..job
        })
        .collect())
}

#[expect(
    clippy::too_many_lines,
    reason = "one manifest loop: generate, report, place, editor data"
)]
fn run_job(
    args: &Job,
    flags: &Gen,
    stderr: &mut impl std::io::Write,
    inputs: &mut Vec<PathBuf>,
) -> Result<Outcome, CliError> {
    let to_file = args.output.extension().is_some_and(|ext| ext == "rs");
    if args.split && (to_file || args.manifests.len() > 1) {
        return Err(CliError::SplitTarget {
            path: args.output.clone(),
        });
    }
    if to_file && args.manifests.len() > 1 {
        return Err(CliError::FileForMany {
            path: args.output.clone(),
            count: args.manifests.len(),
        });
    }
    let mut outputs: Vec<(PathBuf, PathBuf, String)> = Vec::new();
    let mut editor = Vec::new();
    for manifest in &args.manifests {
        inputs.push(manifest.clone());
        inputs.push(sibling_package_json(manifest));
        let json = read(manifest)?;
        let package_json = read(&sibling_package_json(manifest)).ok();
        let package = args
            .package
            .clone()
            .unwrap_or_else(|| package_root(manifest, package_json.as_deref()));
        let options = sofi_core::Options {
            package: Some(&package),
            tags: &args.tags,
            exclude_tags: &args.exclude_tags,
            backend: args.backend.backend(),
            package_json: package_json.as_deref(),
            tag_prefix_from: &args.tag_prefix_from,
            tag_prefix_to: &args.tag_prefix_to,
            tag_suffix: &args.tag_suffix,
            split: match (args.split, args.features) {
                (false, _) => sofi_core::Split::Off,
                (true, false) => sofi_core::Split::Modules,
                (true, true) => sofi_core::Split::Features,
            },
        };
        let generated =
            sofi_core::generate_with(&json, &manifest.display().to_string(), &options)?;
        if flags.vscode_data.is_some() || flags.css_data.is_some() {
            editor.extend(sofi_core::editor_data(&json, Some(&package), &options)?);
        }
        inputs.extend(generated.read_files.iter().cloned());
        if !flags.quiet {
            // A closed stderr only loses the notes, not the run.
            drop(report(stderr, manifest, &generated, flags.format));
            if let Some(problem) = package_json
                .as_deref()
                .and_then(|text| serde_json::from_str::<serde_json::Value>(text).err())
            {
                let path = sibling_package_json(manifest).display().to_string();
                drop(match flags.format {
                    Format::Text => {
                        writeln!(stderr, "sofi: warning: {path}: {problem}")
                    }
                    Format::Json => writeln!(
                        stderr,
                        "{}",
                        serde_json::json!({
                            "kind": "invalid_package_json",
                            "path": path,
                            "message": problem.to_string(),
                        })
                    ),
                });
            }
        }
        if flags.print_features {
            // A closed stdout only loses the table, not the run.
            drop(std::io::Write::write_all(
                &mut std::io::stdout(),
                format!("{}\n", features_table(&generated.features)).as_bytes(),
            ));
        }
        if args.split {
            for (name, code) in &generated.files {
                outputs.push((manifest.clone(), args.output.join(name), code.clone()));
            }
            outputs.push((
                manifest.clone(),
                args.output.join("mod.rs"),
                generated.code,
            ));
            continue;
        }
        let output = if to_file {
            args.output.clone()
        } else {
            args.output
                .join(module_name(manifest, package_json.as_deref()))
                .with_extension("rs")
        };
        if let Some((first, ..)) = outputs.iter().find(|(_, path, _)| *path == output) {
            return Err(CliError::SameOutput {
                first: first.clone(),
                second: manifest.clone(),
                output,
            });
        }
        outputs.push((manifest.clone(), output, generated.code));
    }
    let (stale, foreign) = if args.split {
        stale_files(&args.output, &outputs)
    } else {
        (Vec::new(), Vec::new())
    };
    if flags.check {
        let drift = outputs
            .into_iter()
            .filter_map(|(_, path, new)| {
                let old = std::fs::read_to_string(&path).ok();
                (old.as_ref() != Some(&new)).then(|| Drift {
                    path,
                    old: old.unwrap_or_default(),
                    new,
                })
            })
            .chain(stale.into_iter().map(|path| Drift {
                // A stale file is drift even when empty.
                old: std::fs::read_to_string(&path).unwrap_or_default(),
                path,
                new: String::new(),
            }))
            .collect::<Vec<_>>();
        return Ok(if drift.is_empty() {
            Outcome::Clean
        } else {
            Outcome::Drift(drift)
        });
    }
    let dir = if to_file {
        manifest_dir(&args.output)
    } else {
        args.output.clone()
    };
    std::fs::create_dir_all(&dir)
        .map_err(|source| Error::Write { path: dir, source })?;
    for (_, path, code) in outputs {
        std::fs::write(&path, code).map_err(|source| Error::Write { path, source })?;
    }
    if !flags.quiet {
        // A closed stderr only loses the notes, not the run.
        drop(foreign.iter().try_for_each(|path| {
            let path = path.display().to_string();
            match flags.format {
                Format::Text => {
                    writeln!(
                        stderr,
                        "sofi: warning: {path}: not generated by sofi, kept"
                    )
                }
                Format::Json => writeln!(
                    stderr,
                    "{}",
                    serde_json::json!({ "kind": "foreign_file", "path": path })
                ),
            }
        }));
    }
    for path in stale {
        std::fs::remove_file(&path).map_err(|source| Error::Write { path, source })?;
    }
    write_editor_data(flags, &editor)?;
    Ok(Outcome::Clean)
}

/// Writes the `--vscode-data` and `--css-data` files that were asked for.
/// The `.rs` files in the split directory `dir` that no output writes:
/// those sofi generated, which are stale, and the others, which are kept.
fn stale_files(
    dir: &Path,
    outputs: &[(PathBuf, PathBuf, String)],
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let unwritten: std::collections::BTreeSet<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "rs")
                && !outputs.iter().any(|(_, output, _)| output == path)
        })
        .collect();
    unwritten.into_iter().partition(|path| {
        std::fs::read_to_string(path)
            .is_ok_and(|text| text.starts_with(sofi_core::GENERATED_HEADER))
    })
}

/// The `[features]` table for Cargo.toml.
fn features_table(features: &[(String, Vec<String>)]) -> String {
    let lines: Vec<String> = features
        .iter()
        .map(|(feature, needs)| {
            let needs: Vec<String> =
                needs.iter().map(|need| format!("{need:?}")).collect();
            format!("{feature:?} = [{}]", needs.join(", "))
        })
        .collect();
    format!("[features]\n{}", lines.join("\n"))
}

fn write_editor_data(
    flags: &Gen,
    editor: &[sofi_core::EditorElement],
) -> Result<(), Error> {
    let data = [
        (&flags.vscode_data, html_data(editor)),
        (&flags.css_data, css_data(editor)),
    ];
    for (path, value) in data {
        if let Some(path) = path {
            let text = format!("{value:#}\n");
            std::fs::write(path, text).map_err(|source| Error::Write {
                path: path.clone(),
                source,
            })?;
        }
    }
    Ok(())
}

/// VS Code `html.customData`: tags with their attributes and literal values.
fn html_data(elements: &[sofi_core::EditorElement]) -> serde_json::Value {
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
fn css_data(elements: &[sofi_core::EditorElement]) -> serde_json::Value {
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
    let mut entries = Vec::new();
    for package in packages(Path::new("node_modules")) {
        let package_json = std::fs::read_to_string(package.join("package.json")).ok();
        let manifest = package.join(
            package_field(package_json.as_deref(), &["customElements"])
                .unwrap_or_else(|| "custom-elements.json".to_owned()),
        );
        if !manifest.is_file() {
            continue;
        }
        let quote =
            |path: &Path| toml::Value::from(path.display().to_string()).to_string();
        let output = Path::new("src/elements")
            .join(match package_json.as_deref() {
                Some(_) => module_name(&manifest, package_json.as_deref()),
                None => rust_name(
                    &package.file_name().unwrap_or_default().to_string_lossy(),
                ),
            })
            .with_extension("rs");
        let backend = args
            .backend
            .map(|backend| {
                format!("backend = \"{}\"\n", format!("{backend:?}").to_lowercase())
            })
            .unwrap_or_default();
        entries.push(format!(
            "[[gen]]\nmanifests = [{}]\noutput = {}\n{backend}",
            quote(&manifest),
            quote(&output)
        ));
    }
    if entries.is_empty() {
        return Err(CliError::NoManifests);
    }
    std::fs::write(&config, entries.join("\n")).map_err(|source| Error::Write {
        path: config,
        source,
    })?;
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

/// One stderr line per diagnostic.
fn report(
    stderr: &mut impl std::io::Write,
    manifest: &Path,
    generated: &sofi_core::Generated,
    format: Format,
) -> std::io::Result<()> {
    let path = manifest.display().to_string();
    for diagnostic in &generated.diagnostics {
        match format {
            Format::Text => writeln!(stderr, "sofi: warning: {path}: {diagnostic}")?,
            Format::Json => writeln!(stderr, "{}", diagnostic_json(&path, diagnostic))?,
        }
    }
    Ok(())
}

fn diagnostic_json(manifest: &str, diagnostic: &Diagnostic) -> serde_json::Value {
    use serde_json::json;
    match diagnostic {
        Diagnostic::DuplicateTag { tag, module } => json!({
            "kind": "duplicate_tag", "manifest": manifest, "tag": tag, "module": module,
        }),
        Diagnostic::InvalidMarkupName { backend, tag, name } => json!({
            "kind": "invalid_markup_name",
            "manifest": manifest,
            "tag": tag,
            "name": name,
            "backend": backend,
        }),
        Diagnostic::InvalidMarkupTag { tag, backend } => json!({
            "kind": "invalid_markup_tag",
            "manifest": manifest,
            "tag": tag,
            "backend": backend,
        }),
        Diagnostic::UnknownDependency { tag, dependency } => json!({
            "kind": "unknown_dependency",
            "manifest": manifest,
            "tag": tag,
            "dependency": dependency,
        }),
        Diagnostic::Unresolved { count } => json!({
            "kind": "unresolved", "manifest": manifest, "count": count,
        }),
    }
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

/// The directory of package.json's `types`/`typings` file, else the
/// manifest's directory.
fn package_root(manifest: &Path, package_json: Option<&str>) -> PathBuf {
    let dir = manifest_dir(manifest);
    package_field(package_json, &["types", "typings"])
        .and_then(|types| dir.join(types).parent().map(Path::to_path_buf))
        .unwrap_or(dir)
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
    use clap::ValueEnum as _;

    use super::{BackendChoice, mtimes};

    #[test]
    fn port_names_are_the_backend_values() {
        let names: Vec<(String, &str)> = BackendChoice::value_variants()
            .iter()
            .filter_map(|choice| {
                choice
                    .to_possible_value()
                    .map(|value| (value.get_name().to_owned(), choice.backend().name()))
            })
            .collect();
        assert_eq!(names.len(), 4);
        assert!(names.iter().all(|(cli, port)| cli == port), "{names:?}");
    }

    #[test]
    fn mtimes_change_when_a_file_is_touched_or_appears() {
        let dir =
            std::env::temp_dir().join(format!("sofi-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.json");
        let later = dir.join("b.json");
        std::fs::write(&file, "{}").unwrap();
        let paths = [file.clone(), later.clone()];
        let before = mtimes(&paths);
        assert_eq!(before, mtimes(&paths));
        assert_eq!(before.get(1), Some(&None));
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let touched = mtimes(&paths);
        assert_ne!(before, touched);
        std::fs::write(&later, "{}").unwrap();
        assert_ne!(touched, mtimes(&paths));
        drop(std::fs::remove_dir_all(&dir));
    }
}
