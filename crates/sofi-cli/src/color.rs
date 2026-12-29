//! Resolves the binary's color policy once for human-readable stderr output.

use std::{
    ffi::{OsStr, OsString},
    io::IsTerminal as _,
};

use clap::builder::styling::{AnsiColor, Style};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ColorChoice {
    Always,
    Never,
}

impl ColorChoice {
    pub(crate) fn new(choice: clap::ColorChoice) -> Self {
        match choice {
            clap::ColorChoice::Always => Self::Always,
            clap::ColorChoice::Never => Self::Never,
            clap::ColorChoice::Auto => Self::auto(),
        }
    }

    pub(crate) fn auto() -> Self {
        auto_stderr(std::env::var_os)
    }

    pub(crate) fn style(self, color: AnsiColor) -> Style {
        match self {
            Self::Always => color.on_default().bold(),
            Self::Never => Style::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum StderrTarget {
    #[default]
    NonInteractive,
    Terminal,
}

fn auto_stderr(var: impl Fn(&'static str) -> Option<OsString>) -> ColorChoice {
    // Unit tests capture reports even when the test runner has a terminal.
    let target = if !cfg!(test) && std::io::stderr().is_terminal() {
        StderrTarget::Terminal
    } else {
        StderrTarget::NonInteractive
    };
    detect(target, var)
}

fn detect(target: StderrTarget, var: impl Fn(&'static str) -> Option<OsString>) -> ColorChoice {
    if target == StderrTarget::Terminal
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
    use crate::color::{ColorChoice, StderrTarget, detect};

    #[rstest::rstest]
    #[case::terminal(StderrTarget::Terminal, "TERM", "xterm", true)]
    #[case::redirected(StderrTarget::NonInteractive, "TERM", "xterm", false)]
    #[case::ci(StderrTarget::Terminal, "CI", "1", false)]
    #[case::no_color(StderrTarget::Terminal, "NO_COLOR", "", false)]
    #[case::dumb(StderrTarget::Terminal, "TERM", "dumb", false)]
    fn auto_respects_stderr_and_environment(
        #[case] target: StderrTarget,
        #[case] name: &str,
        #[case] value: &str,
        #[case] enabled: bool,
    ) {
        let color = detect(target, |key| (key == name).then(|| value.into()));
        assert_eq!(color == ColorChoice::Always, enabled);
    }
}
