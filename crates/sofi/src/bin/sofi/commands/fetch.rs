//! `sofi fetch`: the packages of `[pins]`, or those a library's
//! package-lock.json names for a manifest given as a flag, into the cache that
//! `sofi gen` reads types from; `add`, `update` and `init` fetch through it.

use std::{io::Write, path::PathBuf};

use crate::{
    dependencies::{
        fetch::{self as installs, Input},
        program::Error,
    },
    shell::{self, Shell, cache_dir},
};

#[derive(Debug, clap::Args)]
pub(crate) struct Fetch {
    /// The library's custom-elements.json; its package-lock.json is the
    /// nearest one above it. Default: the `[pins]` of the config file.
    #[arg(long)]
    manifest: Option<PathBuf>,
    /// The config file read when there is no `--manifest`.
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    config: PathBuf,
    /// The cache to fill; for tests.
    #[arg(long, hide = true)]
    cache: Option<PathBuf>,
}

/// Runs `sofi fetch` with the `.npmrc` beside the lock, or beside the config
/// file, as `sofi add` writes it.
pub(crate) fn fetch(args: &Fetch, out: &mut impl Write) -> Result<(), Error> {
    let shell = Shell::new(cache_dir(args.cache.as_ref())?);
    let input = args.manifest.clone().map_or_else(
        || Input::Pins { config: args.config.clone() },
        |manifest| Input::Lock { manifest },
    );
    shell::run::<installs::Fetch>(input, &shell, out)
}
