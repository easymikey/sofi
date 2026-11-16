//! `sofi gen`: the flags, and the jobs its config file gives. The generating
//! has no plan yet; the binary still runs the old code.

mod jobs;

use std::path::PathBuf;

pub(crate) use jobs::Error;

use crate::{
    config::{Backend, Layout, RenameRule},
    report::Format,
};

/// Writes the Rust modules of each job, and the editor custom data.
// `-q` is the global flag of `app::Cli`: here it would be a second `-q`.
#[derive(Debug, Clone, clap::Args)]
pub struct Generate {
    /// Paths to custom-elements.json files; none generates every `[dependencies]` entry of the config file
    #[arg(requires = "output")]
    pub manifests: Vec<PathBuf>,
    /// Output directory, or a `.rs` file when there is one manifest
    #[arg(short, long, help_heading = "Output")]
    pub output: Option<PathBuf>,
    /// What the generated code plugs into: `html` (plain markup strings), `maud` (`maud::Render`), `dioxus` (a component per element) or `leptos` (a module of leptos components) [default: html]
    #[arg(long, value_enum, help_heading = "Output")]
    pub backend: Option<Backend>,
    /// How the code is split: `file` (a file per manifest), `modules` (`-o` is a directory with `mod.rs` and a file per element) or `features` (as `modules`, each element behind the cargo feature named after its tag) [default: file]
    #[arg(long, value_enum, help_heading = "Output")]
    pub layout: Option<Layout>,
    /// With `--layout features`, print the `[features]` table for Cargo.toml
    #[arg(long, help_heading = "Output")]
    pub print_features: bool,
    /// Directory of the `.d.ts` files the manifest's module paths map onto [default: `types` in the package.json next to the manifest, else the manifest's directory]
    #[arg(long, help_heading = "Output")]
    pub types: Option<PathBuf>,
    /// Only elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub only: Vec<String>,
    /// Skip elements whose tag matches one of these comma-separated globs (`*` any text, `?` one character)
    #[arg(long, value_delimiter = ',', value_name = "GLOBS", help_heading = "Select elements")]
    pub except: Vec<String>,
    /// Rename tags, for example `sl-*=acme-*`; patterns have the same number of `*`, none (one exact tag) or one (the rest of the tag). Repeatable, the first rule that matches renames the tag; Rust names keep the original tag
    #[arg(long, value_name = "FROM=TO", help_heading = "Select elements")]
    pub rename: Vec<RenameRule>,
    /// The config file read when no manifests are given. Each `[dependencies]` entry is keyed by its npm package name and takes the keys `path` (the library folder) or `version` (an npm range, for a registry package), `output` (required), `types`, `backend`, `layout` (as the flags), `only` and `except` (lists of globs) and `rename` (a list of `FROM=TO`)
    #[arg(long, value_name = "PATH", default_value = "sofi.toml", help_heading = "Config")]
    pub config: PathBuf,
    /// Write nothing; exit 1 with a diff for each output that differs from the generated code
    #[arg(long, help_heading = "Report")]
    pub check: bool,
    /// How diagnostics and drift are printed on stderr: `text`, or `json` for one object per line
    #[arg(long, value_enum, default_value_t = Format::Text, help_heading = "Report")]
    pub format: Format,
    /// Also write VS Code `html.customData` JSON for the elements to this file
    #[arg(long, value_name = "PATH", help_heading = "Editor data")]
    pub vscode_data: Option<PathBuf>,
    /// Also write VS Code `css.customData` JSON (custom properties, parts as pseudo-elements) to this file
    #[arg(long, value_name = "PATH", help_heading = "Editor data")]
    pub css_data: Option<PathBuf>,
    /// The package cache to read dependency types from; for tests
    #[arg(long, hide = true)]
    pub cache: Option<PathBuf>,
}
