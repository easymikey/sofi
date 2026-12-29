//! Text and verbosity policy, independent of the process streams.

use std::{
    fmt,
    io::{self, Write},
};

use crate::color::ColorChoice;

#[derive(Clone, Copy)]
pub(crate) struct Output {
    pub(crate) color: ColorChoice,
    pub(crate) quiet: bool,
    pub(crate) verbose: bool,
}

impl Output {
    pub(crate) const fn new(quiet: bool, verbose: bool, color: ColorChoice) -> Self {
        Self { color, quiet, verbose }
    }

    pub(crate) fn status(self, out: &mut impl Write, message: impl fmt::Display) -> io::Result<()> {
        (!self.quiet).then(|| writeln!(out, "{message}")).transpose().map(drop)
    }
}
