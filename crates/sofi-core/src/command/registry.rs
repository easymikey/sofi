//! `sofi registry`: offline edits to the selected Sofi configuration.

use alloc::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{
    cli::RegistryValueParser,
    command::{Command, add::config_file_error},
    config::{self, ConfigDocument, NamedRegistryEdit, read_file},
    error,
    file::{self, File, Paths},
    plan::{Plan, Project, answer::Read},
    registry_url::RegistryUrl,
    report::Report,
};

/// Commands for the npm registry routes recorded in the Sofi config.
#[derive(Debug, Clone, clap::Subcommand)]
pub enum RegistryCommand {
    /// Set the npm registry for one scope
    #[command(
        long_about = "Set the npm registry for one scope\n\n\
            Routes direct and transitive packages in this scope to the URL. Writes the active Sofi config, preserving other scope routes, the default registry URL and pins. The destination keeps its existing TLS policy unless --no-strict-ssl is supplied.",
        after_help = "Examples:\n  $ sofi registry set @acme https://npm.acme.dev/\n  $ sofi registry set @acme-icons https://npm.acme.dev/ --config Cargo.toml\n\nExit status: 0 done, 2 error."
    )]
    Set(RegistrySet),
    /// Write a named npm registry and its scope routes
    #[command(
        long_about = "Write a named npm registry and its scope routes\n\n\
            Writes [registries.<name>] in sofi.toml or Cargo metadata. Run it again with the same name to replace its URL and scopes. The registry applies to every package in the listed scopes, including transitive dependencies. Certificate verification is enabled unless --no-strict-ssl is set.",
        after_help = "Examples:\n  $ sofi registry add acme --url https://npm.acme.dev/ --scope @acme\n  $ sofi registry add acme --url https://npm.acme.dev/ --scope @acme --scope @acme-icons --config Cargo.toml\n\nExit status: 0 done, 2 error."
    )]
    Add(RegistryAdd),
    /// Set the npm registry for packages without a scope route
    #[command(
        long_about = "Set the npm registry for packages without a scope route\n\n\
            Writes registry in sofi.toml or Cargo metadata. Named registries and their scope routes remain in the config.",
        after_help = "Examples:\n  $ sofi registry default https://npm.acme.dev/repository/npm-group/\n  $ sofi registry default https://npm.acme.dev/ --config Cargo.toml\n\nExit status: 0 done, 2 error."
    )]
    Default(RegistryDefault),
}

/// The arguments of `sofi registry set`.
///
/// # Examples
///
/// ```
/// use clap::Parser;
/// use sofi_core::Cli;
///
/// let _cli = Cli::try_parse_from(["sofi", "registry", "set", "@acme", "https://npm.example/"])?;
/// # Ok::<(), clap::Error>(())
/// ```
#[derive(Debug, Clone, clap::Args)]
pub struct RegistrySet {
    /// The npm scope to route, such as @acme
    scope: String,
    /// The URL of the npm registry
    #[arg(value_name = "URL", value_parser = RegistryValueParser)]
    url: RegistryUrl,
    /// Skip TLS certificate verification for all requests to this registry URL
    #[arg(long)]
    no_strict_ssl: bool,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
}

/// The flags of `sofi registry add`.
#[derive(Debug, Clone, clap::Args)]
pub struct RegistryAdd {
    /// The name of this registry in the Sofi config
    #[arg(value_parser = clap::builder::NonEmptyStringValueParser::new())]
    name: String,
    /// The URL of the npm registry
    #[arg(long, value_name = "URL", value_parser = RegistryValueParser)]
    url: RegistryUrl,
    /// An npm scope this registry serves. Repeat for further scopes
    #[arg(long = "scope", value_name = "SCOPE", required = true)]
    scopes: Vec<String>,
    /// Skip TLS certificate verification for this registry
    #[arg(long)]
    no_strict_ssl: bool,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
}

/// The flags of `sofi registry default`.
#[derive(Debug, Clone, clap::Args)]
pub struct RegistryDefault {
    /// The URL of the npm registry
    #[arg(value_name = "URL", value_parser = RegistryValueParser)]
    url: RegistryUrl,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
}

impl Command for RegistrySet {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.ready(self).read().try_map(|read| plan_registry_edit(read, edit_scope)).report()
    }
}

impl Command for RegistryAdd {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.ready(self).read().try_map(|read| plan_registry_edit(read, edit_named)).report()
    }
}

impl Command for RegistryDefault {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.ready(self).read().try_map(|read| plan_registry_edit(read, edit_default)).report()
    }
}

impl Paths for RegistrySet {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }

    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

impl Paths for RegistryAdd {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }

    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

impl Paths for RegistryDefault {
    fn paths(&self) -> Vec<PathBuf> {
        vec![self.config.clone()]
    }

    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

fn edit_scope(
    document: ConfigDocument,
    flags: &RegistrySet,
) -> Result<ConfigDocument, config::Error> {
    document.with_scope_registry(&flags.scope, &flags.url, flags.no_strict_ssl)
}

fn edit_named(
    document: ConfigDocument,
    flags: &RegistryAdd,
) -> Result<ConfigDocument, config::Error> {
    document.with_named_registry(&NamedRegistryEdit {
        name: &flags.name,
        url: &flags.url,
        scopes: &flags.scopes,
        strict_ssl: !flags.no_strict_ssl,
    })
}

fn edit_default(
    document: ConfigDocument,
    flags: &RegistryDefault,
) -> Result<ConfigDocument, config::Error> {
    document.with_default_registry(&flags.url)
}

fn plan_registry_edit<C: Paths>(
    read: Read<C>,
    edit: impl FnOnce(ConfigDocument, &C) -> Result<ConfigDocument, config::Error>,
) -> Result<Report, error::Error> {
    let (flags, files) = read.into_parts();
    let missing =
        || file::Error::Missing { path: flags.config().map(Path::to_path_buf).unwrap_or_default() };
    let file = files.into_iter().next().ok_or_else(missing)?;
    let (path, original) = match file {
        File::Missing { path } if path.ends_with("Cargo.toml") => {
            return Err(file::Error::Missing { path }.into());
        }
        File::Missing { path } => (path, String::new()),
        File::Found { .. } => file.into_text()?,
    };
    let document = ConfigDocument::parse(&path, &original).map_err(config_file_error)?;
    let text = edit(document, &flags).map_err(config_file_error)?.text();
    read_file(&path, &text).map_err(|problems| error::Error::Config { problems })?;
    Ok(Report {
        config_path: Some(path.clone()),
        files: BTreeMap::from([(path, (text.into_bytes(), None))]),
        ..Report::default()
    })
}
