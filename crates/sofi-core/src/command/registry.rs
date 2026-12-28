//! `sofi registry`: offline edits to the selected Sofi configuration.

use std::path::{Path, PathBuf};

use sofi_types::registry_url::RegistryUrl;

use crate::{
    command::Command,
    config::{self, ConfigDocument, NamedRegistryEdit, read_file},
    error,
    file::{self, File, Paths},
    plan::{Plan, Project, answer::Read},
    registries::TlsVerification,
    report::Report,
};

/// The arguments of `sofi registry set`.
#[derive(Debug, Clone)]
pub struct RegistrySet {
    /// The npm scope to route, such as @acme
    pub scope: String,
    /// The URL of the npm registry
    pub url: RegistryUrl,
    /// Skip TLS certificate verification for all requests to this registry URL
    pub no_strict_ssl: bool,
    /// The config file to write
    pub config: PathBuf,
}

/// The flags of `sofi registry add`.
#[derive(Debug, Clone)]
pub struct RegistryAdd {
    /// The name of this registry in the Sofi config
    pub name: String,
    /// The URL of the npm registry
    pub url: RegistryUrl,
    /// An npm scope this registry serves. Repeat for further scopes
    pub scopes: Vec<String>,
    /// Skip TLS certificate verification for this registry
    pub no_strict_ssl: bool,
    /// The config file to write
    pub config: PathBuf,
}

/// The flags of `sofi registry default`.
#[derive(Debug, Clone)]
pub struct RegistryDefault {
    /// The URL of the npm registry
    pub url: RegistryUrl,
    /// The config file to write
    pub config: PathBuf,
}

impl Command for RegistrySet {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.ready(self).read().try_map(|read| edit_config(read, set_scope)).report()
    }
}

impl Command for RegistryAdd {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project
            .ready(self)
            .try_map(require_scopes)
            .read()
            .try_map(|read| edit_config(read, add_registry))
            .report()
    }
}

impl Command for RegistryDefault {
    fn plan(self, project: Project<'_>) -> Plan<'_, Report> {
        project.ready(self).read().try_map(|read| edit_config(read, set_default)).report()
    }
}

impl Paths for RegistrySet {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

impl Paths for RegistryAdd {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

impl Paths for RegistryDefault {
    fn config(&self) -> Option<&Path> {
        Some(&self.config)
    }
}

fn set_scope(
    document: ConfigDocument,
    flags: &RegistrySet,
) -> Result<ConfigDocument, config::Error> {
    let tls =
        if flags.no_strict_ssl { TlsVerification::Relaxed } else { TlsVerification::Required };
    document.with_scope_registry(&flags.scope, &flags.url, tls)
}

fn require_scopes(flags: RegistryAdd) -> Result<RegistryAdd, config::Error> {
    if flags.scopes.is_empty() {
        return Err(config::Error::InvalidPackageScope);
    }
    Ok(flags)
}

fn add_registry(
    document: ConfigDocument,
    flags: &RegistryAdd,
) -> Result<ConfigDocument, config::Error> {
    let tls =
        if flags.no_strict_ssl { TlsVerification::Relaxed } else { TlsVerification::Required };
    document.with_named_registry(&NamedRegistryEdit {
        name: &flags.name,
        url: &flags.url,
        scopes: &flags.scopes,
        tls,
    })
}

fn set_default(
    document: ConfigDocument,
    flags: &RegistryDefault,
) -> Result<ConfigDocument, config::Error> {
    document.with_default_registry(&flags.url)
}

fn edit_config<C: Paths>(
    read: Read<C>,
    edit: impl FnOnce(ConfigDocument, &C) -> Result<ConfigDocument, config::Error>,
) -> Result<Report, error::Error> {
    let (flags, config, _, _) = read.into_config_parts();
    let missing =
        || file::Error::Missing { path: flags.config().map(Path::to_path_buf).unwrap_or_default() };
    let file = config.ok_or_else(missing)?;
    let (path, original) = match file {
        File::Missing { path } if path.ends_with("Cargo.toml") => {
            return Err(file::Error::Missing { path }.into());
        }
        File::Missing { path } => (path, String::new()),
        File::Found { .. } => file.into_text()?,
    };
    let document = ConfigDocument::parse(&path, &original)?;
    let text = edit(document, &flags)?.text();
    read_file(&path, &text)?;
    Ok(Report::config_edit(path, text))
}

#[cfg(test)]
mod tests {
    use sofi_types::registry_url::RegistryUrl;

    use crate::{
        Responses,
        cli::{RegistryAdd, round_error},
        config::{self, Problem},
        error,
        event::Verbosity,
        execute,
    };

    #[test]
    fn empty_scopes_are_rejected_before_reading_the_config() {
        let flags = RegistryAdd {
            name: "example".into(),
            url: RegistryUrl::npmjs(),
            scopes: Vec::new(),
            no_strict_ssl: false,
            config: "sofi.toml".into(),
        };
        let error = round_error(execute(flags, &Responses::default(), Verbosity::Normal)).unwrap();
        assert!(
            matches!(error, error::Error::Config { problems } if matches!(problems.as_slice(), [Problem::File(config::Error::InvalidPackageScope)]))
        );
    }
}
