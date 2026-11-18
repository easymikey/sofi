//! `sofi completions`: the completion script of a shell.

use clap::CommandFactory as _;
use clap_complete::Shell;
use sofi_core::Cli;

/// The completion script of `shell`, built from the clap definitions.
pub(crate) fn script(shell: Shell) -> Vec<u8> {
    let mut script = Vec::new(); // mut: clap_complete writes through `&mut`
    clap_complete::generate(shell, &mut Cli::command(), "sofi", &mut script);
    script
}
