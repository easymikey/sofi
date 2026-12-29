//! Command-line grammar and the generated reference.
mod reference;

use std::{ffi::OsStr, path::PathBuf};

use clap::builder::{StringValueParser, TypedValueParser};
pub use reference::reference;
use sofi_core::{diagnostics::Diagnostic as _, registry_url::RegistryUrl};

/// Parses one of Sofi's seven project commands.
///
/// # Examples
/// ```
/// use clap::Parser as _;
/// let _cli = sofi_cli::Cli::try_parse_from(["sofi", "--quiet", "fetch"])?;
/// # Ok::<(), clap::Error>(())
/// ```
#[derive(Debug, clap::Parser)]
#[command(
    name = "sofi",
    version,
    disable_help_subcommand = true,
    long_about = None,
    about = "Build typed Maud bindings and browser bundles from Web Components."
)]
pub struct Cli {
    /// Suppress progress and normal status messages
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub(crate) quiet: bool,
    /// Show registry and cache activity
    #[arg(short, long, global = true)]
    pub(crate) verbose: bool,
    /// Control the color of diagnostics
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto", value_enum)]
    pub(crate) color: clap::ColorChoice,
    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Command {
    /// Initialize sofi.toml, optionally adding an npm package or a local directory
    Init {
        /// Package name, name@range or local directory
        spec: Option<String>,
        #[command(flatten)]
        source: Source,
    },
    /// Add or change a dependency, pin its tree and populate the cache
    Add {
        /// Package name, name@range or local directory
        #[arg(value_parser = add_spec)]
        spec: String,
        /// Accept a changed integrity digest for an already pinned version
        #[arg(long)]
        accept_tarball_change: bool,
        #[command(flatten)]
        source: Source,
    },
    /// Remove a dependency and prune its unreferenced pins
    Remove {
        /// Direct dependency to remove
        name: String,
        #[command(flatten)]
        settings: Settings,
    },
    /// Resolve newer versions within the configured ranges and report element changes
    Update {
        /// Packages whose dependency trees to update (default: all)
        #[arg(value_name = "NAME", value_parser = update_name)]
        names: Vec<String>,
        /// Report available updates, including versions outside the ranges, without downloading archives or writing files
        #[arg(long, conflicts_with = "accept_tarball_change")]
        dry_run: bool,
        /// Accept a changed integrity digest for an already pinned version
        #[arg(long)]
        accept_tarball_change: bool,
        #[command(flatten)]
        settings: Settings,
    },
    /// Download and verify missing packages from sofi.lock
    Fetch {
        #[command(flatten)]
        settings: Settings,
    },
    /// Generate Maud bindings and bundled browser assets
    Build(Build),
    /// Explain dependency chains using registry metadata only
    Why {
        /// Package to locate in the dependency tree
        package: String,
        #[command(flatten)]
        settings: Settings,
    },
}

fn add_spec(spec: &str) -> Result<String, &'static str> {
    if spec == "registry" {
        return Err("use `sofi add <SPEC> --registry <URL>` to route a package");
    }
    Ok(spec.to_owned())
}

fn update_name(name: &str) -> Result<String, &'static str> {
    match name {
        "pins" | "prune" | "outdated" | "diff" => {
            Err("expected a package name; use `sofi update --dry-run` to preview updates")
        }
        _ => Ok(name.to_owned()),
    }
}

#[derive(Debug, clap::Args)]
pub(crate) struct Source {
    #[command(flatten)]
    pub(crate) settings: Settings,
    /// Route the package scope to this registry, or set the default for unscoped packages
    #[arg(long, value_name = "URL", value_parser = RegistryParser)]
    pub(crate) registry: Option<RegistryUrl>,
}

#[derive(Debug, clap::Args)]
pub(crate) struct Settings {
    /// Standalone project settings; the lockfile is always the sibling sofi.lock
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
}

#[derive(Debug, clap::Args)]
pub(crate) struct Build {
    /// Project directory containing sofi.toml
    #[arg(long, default_value = ".")]
    pub(crate) workspace: PathBuf,
    /// Destination for the generated module and sofi-assets (default: `OUT_DIR` or <workspace>/sofi-out)
    #[arg(long, value_name = "DIR")]
    pub(crate) out_dir: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) output: BuildOutput,
    /// Generate the Axum assets router
    #[arg(long)]
    pub(crate) axum: bool,
    /// Fail on an uncached pin instead of contacting the registry
    #[arg(long)]
    pub(crate) offline: bool,
}

#[derive(Debug, clap::Args)]
pub(crate) struct BuildOutput {
    /// Print build-script watch directives and warnings to stdout
    #[arg(long, conflicts_with = "check")]
    pub(crate) emit_cargo_rerun: bool,
    /// Compare generated files without writing to the destination; exit 1 on drift
    #[arg(long)]
    pub(crate) check: bool,
}

// Clap's default parser echoes rejected input, including URL credentials.
#[derive(Clone)]
struct RegistryParser;

impl TypedValueParser for RegistryParser {
    type Value = RegistryUrl;

    fn parse_ref(
        &self,
        cmd: &clap::Command,
        arg: Option<&clap::Arg>,
        value: &OsStr,
    ) -> Result<RegistryUrl, clap::Error> {
        let text = StringValueParser::new().parse_ref(cmd, arg, value)?;
        RegistryUrl::try_from(text.as_str()).map_err(|error| invalid_registry(cmd, &error))
    }
}

fn invalid_registry(cmd: &clap::Command, error: &sofi_core::range::ParseError) -> clap::Error {
    let help = error.help().unwrap_or_else(|| "provide an absolute registry URL".into());
    let mut failure = cmd.clone().error(
        clap::error::ErrorKind::ValueValidation,
        format!("invalid value for '--registry <URL>'\n  help: {help}"),
    );
    drop(failure.insert(
        clap::error::ContextKind::Custom,
        clap::error::ContextValue::String(error.diagnostic_code().into()),
    ));
    failure
}
