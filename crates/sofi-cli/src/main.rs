//! Sofi command-line entry point.
#![cfg_attr(not(test), deny(clippy::disallowed_macros))]

fn main() -> std::process::ExitCode {
    sofi_cli::command()
}
