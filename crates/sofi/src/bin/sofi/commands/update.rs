//! `sofi update`: pins moved to the newest versions their ranges allow,
//! without rewriting a range.

use std::{io::Write, path::PathBuf};

use super::add::tarball_change;
use crate::{
    dependencies::{
        program::Error,
        types::PackageName,
        update::{self as core, Input},
    },
    shell::{self, Shell},
};

/// Moves the pins of the named packages and their dependencies (all pins when
/// none is named) to the newest versions the ranges of `[dependencies]` allow.
#[derive(Debug, clap::Args)]
pub(crate) struct Update {
    /// The packages to update, for example `@acme/ui-kit`; none updates every pin
    pub(crate) names: Vec<String>,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
    /// Pin the new integrity of a version whose tarball the registry changed, instead of stopping
    #[arg(long)]
    pub(crate) accept_tarball_change: bool,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    pub(crate) cache: Option<PathBuf>,
}

/// Runs `sofi update`: re-resolves ignoring the pins of the named packages
/// and their trees, fetches what is new, writes the pins, and prints a line
/// per pin that moved and the element changes of the dependencies that did.
pub(crate) fn update(args: &Update, out: &mut impl Write) -> Result<(), Error> {
    // A name that is no package name is in neither table either.
    let names = args
        .names
        .iter()
        .map(|name| {
            PackageName::try_from(name.as_str())
                .map_err(|_| Error::UnknownPackage { name: name.clone() })
        })
        .collect::<Result<_, _>>()?;
    let input = Input {
        names,
        config: args.config.clone(),
        change: tarball_change(args.accept_tarball_change),
    };
    let shell = Shell::new(shell::cache_dir(args.cache.as_ref())?);
    shell::run::<core::Update>(input, &shell, out)
}
