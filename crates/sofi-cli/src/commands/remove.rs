//! `sofi remove`: a dependency out of `sofi.toml`, and the pins nothing needs
//! any more, without touching the rest of the file.

use std::{io::Write, path::PathBuf};

use crate::{
    dependencies::{
        program::Error,
        remove::{self as core, Input},
    },
    shell::{self, Shell},
};

/// Deletes a `[dependencies]` entry and the pins its tree no longer needs.
#[derive(Debug, clap::Args)]
pub(crate) struct Remove {
    /// The dependency, as `[dependencies]` names it, for example `@acme/ui-kit`
    pub(crate) name: String,
    /// The config file to write
    #[arg(long, value_name = "PATH", default_value = "sofi.toml")]
    pub(crate) config: PathBuf,
}

/// Runs `sofi remove`: deletes the entry, resolves the roots that remain with
/// the pins held, writes the pins that are still needed, and prints a line per
/// pin dropped. A pin keeps its stored integrity, since nothing is fetched.
/// When the registry cannot answer, the pins stay as they are, and said. The
/// generated output file is left alone, and said.
pub(crate) fn remove(args: &Remove, out: &mut impl Write) -> Result<(), Error> {
    let input = Input { name: args.name.clone(), config: args.config.clone() };
    // Nothing is installed, so the cache is never read: it needs no directory.
    shell::run::<core::Remove>(input, &Shell::new(sofi_codegen::Cache::new(PathBuf::new())), out)
}
