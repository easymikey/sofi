//! `sofi add`: a registry dependency and the pins of its tree, or a path
//! dependency, written to `sofi.toml` without touching the rest of the file.

use std::{io::Write, path::PathBuf};

use super::generate::job::BackendChoice;
use crate::{
    dependencies::{
        add::{Given, Input, Spec, parse_spec},
        program::Error,
        project::TarballChange,
        types::RegistryUrl,
    },
    shell::{self, Shell},
};

/// Resolves a package with its tree, then writes its entry and the pins of the
/// tree to the config file and fetches them; a library directory is written as
/// a path dependency.
#[derive(Debug, clap::Args)]
pub(crate) struct Add {
    /// `name` or `name@range` (`@scope/name@range` for a scoped package), or a library folder (starting with `.`, `/` or `~`, or an existing one beside the config file). No range keeps the entry's range, else `^` and the version picked is written
    #[arg(value_parser = parse_spec)]
    pub(crate) spec: Spec,
    /// What the generated code plugs into [default: the entry's, else html]
    #[arg(long, value_enum)]
    pub(crate) backend: Option<BackendChoice>,
    /// A `.rs` file, or a directory [default: the entry's, else src/<package name>.rs]
    #[arg(long, value_name = "PATH")]
    pub(crate) output: Option<String>,
    /// Registry of a scoped package, for example `https://npm.acme.dev/`; appends `@scope:registry=URL` to the .npmrc next to the config file, never a token
    #[arg(long, value_name = "URL", value_parser = |url: &str| RegistryUrl::try_from(url))]
    pub(crate) registry: Option<RegistryUrl>,
    /// The config file to write; created when missing
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    #[arg(long)]
    pub(crate) accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub(crate) cache: Option<PathBuf>,
}

/// What to do with a changed tarball, as the flag says.
pub(crate) fn tarball_change(accept: bool) -> TarballChange {
    if accept { TarballChange::Accept } else { TarballChange::Refuse }
}

/// Runs `sofi add` with the flags checked first, so a bad one writes nothing.
pub(crate) fn add(args: &Add, out: &mut impl Write) -> Result<(), Error> {
    let input = Input {
        spec: args.spec.clone(),
        backend: args.backend,
        output: args.output.clone(),
        given: Given::Flags,
        registry: args.registry.clone(),
        config: args.config.clone(),
        change: tarball_change(args.accept_tarball_change),
    };
    let shell = Shell::new(shell::cache_dir(args.cache.as_ref())?);
    shell::run::<crate::dependencies::add::Add>(input, &shell, out).map(drop)
}
