//! `sofi add`: a registry dependency and the pins of its tree, or a path
//! dependency, written to `sofi.toml` without touching the rest of the file.

use std::{io::Write, path::PathBuf};

use super::generate::job::BackendChoice;
use crate::{
    dependencies::{
        add::{Input, Spec, parse_spec},
        npmrc,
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
    /// `name` or `name@range` (`@scope/name@range` for a scoped package); no
    /// range keeps the entry's range, else writes `^` and the version picked.
    /// A library directory (starting with `.`, `/` or `~`, or an existing
    /// one beside the config file), adds a path dependency.
    #[arg(value_parser = parse_spec)]
    pub(crate) spec: Spec,
    /// What the generated code plugs into; default: the entry's, else `html`.
    #[arg(long, value_enum)]
    pub(crate) backend: Option<BackendChoice>,
    /// A `.rs` file, or a directory; default: the entry's, else
    /// `src/<package name>.rs`.
    #[arg(long, value_name = "PATH")]
    pub(crate) output: Option<PathBuf>,
    /// Appends `@scope:registry=URL` to the `.npmrc` next to the config file,
    /// for a scoped package; a token is never written.
    #[arg(long, value_name = "URL")]
    pub(crate) registry: Option<String>,
    /// The config file to write; created when missing.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
    /// Pins the new integrity of a pinned version whose tarball the registry
    /// changed, instead of stopping.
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
    let output = args
        .output
        .as_ref()
        .map(|output| {
            output.to_str().map(str::to_owned).ok_or_else(|| Error::NotUtf8(output.clone()))
        })
        .transpose()?;
    let registry = args
        .registry
        .as_deref()
        .map(|url| {
            RegistryUrl::parse(url)
                .map_err(|message| npmrc::Error::Url { key: "--registry".to_owned(), message })
        })
        .transpose()?;
    let input = Input {
        spec: args.spec.clone(),
        backend: args.backend,
        output,
        registry,
        config: args.config.clone(),
        change: tarball_change(args.accept_tarball_change),
    };
    let shell = Shell::new(shell::cache_dir(args.cache.as_ref())?);
    shell::run::<crate::dependencies::add::Add>(input, &shell, out).map(drop)
}
