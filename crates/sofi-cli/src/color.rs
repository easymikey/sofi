//! Resolves the binary's color policy once for human-readable stderr output.

use std::{
    ffi::{OsStr, OsString},
    io::IsTerminal as _,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ColorChoice {
    Always,
    Never,
}

impl ColorChoice {
    pub(crate) fn from_matches(matches: &clap::ArgMatches) -> Self {
        match matches.get_one::<clap::ColorChoice>("color").copied().unwrap_or_default() {
            clap::ColorChoice::Always => Self::Always,
            clap::ColorChoice::Never => Self::Never,
            clap::ColorChoice::Auto => Self::auto(),
        }
    }

    pub(crate) fn auto() -> Self {
        // Unit tests capture reports even when the test runner has a terminal.
        detect(!cfg!(test) && std::io::stderr().is_terminal(), std::env::var_os)
    }

    pub(crate) fn use_color(self) -> bool {
        self == Self::Always
    }
}

fn detect(terminal: bool, var: impl Fn(&'static str) -> Option<OsString>) -> ColorChoice {
    if terminal
        && var("CI").is_none()
        && var("NO_COLOR").is_none()
        && var("TERM").as_deref() != Some(OsStr::new("dumb"))
    {
        ColorChoice::Always
    } else {
        ColorChoice::Never
    }
}

#[cfg(test)]
mod tests {
    use crate::color::{ColorChoice, detect};

    #[rstest::rstest]
    #[case::before(&["--color", "always", "gen"], true)]
    #[case::after(&["gen", "--color=always"], true)]
    #[case::never(&["gen", "--color=never"], false)]
    #[case::default(&["gen"], false)]
    #[case::auto(&["gen", "--color", "auto"], false)]
    fn binary_color_is_global(#[case] args: &[&str], #[case] enabled: bool) {
        let matches = sofi_core::cli::binary_command()
            .try_get_matches_from(core::iter::once("sofi").chain(args.iter().copied()))
            .unwrap();
        assert_eq!(ColorChoice::from_matches(&matches).use_color(), enabled);
    }

    #[test]
    fn invalid_color_is_a_clap_error() {
        let error = sofi_core::cli::binary_command()
            .try_get_matches_from(["sofi", "gen", "--color", "sometimes"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::InvalidValue);
    }

    #[rstest::rstest]
    #[case::terminal(true, "TERM", "xterm", true)]
    #[case::redirected(false, "TERM", "xterm", false)]
    #[case::ci(true, "CI", "1", false)]
    #[case::no_color(true, "NO_COLOR", "", false)]
    #[case::dumb(true, "TERM", "dumb", false)]
    fn auto_respects_stderr_and_environment(
        #[case] terminal: bool,
        #[case] name: &str,
        #[case] value: &str,
        #[case] enabled: bool,
    ) {
        let color = detect(terminal, |key| (key == name).then(|| value.into()));
        assert_eq!(color.use_color(), enabled);
    }
}
