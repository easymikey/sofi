//! The questions of a plan, put to the person at the terminal. Without one,
//! a question that has a default takes it and one that has none is refused.

use std::io::IsTerminal as _;

use clacky::{
    prelude::{Defaults, Error, Session, select, text},
    terminal::Terminal,
};
use sofi_core::ask::{Choice, Error as Refused};

/// The session at the terminal, or one that takes the defaults when stdin is no terminal.
fn session() -> Result<Session<impl Terminal>, Error> {
    let ui = Session::detect()?;
    Ok(if std::io::stdin().is_terminal() { ui } else { ui.defaults(Defaults::Take) })
}

/// Why `failure` left `title` unanswered.
fn refused(title: &str, failure: &Error) -> Refused {
    match (failure.is_cancel(), matches!(failure, Error::Aborted)) {
        (false, false) => Refused::Unanswered { title: title.to_owned() },
        (true, _) | (_, true) => Refused::Cancelled,
    }
}

/// The position the person picks among `labels`; the first is the default.
pub(crate) fn choose(title: &'static str, labels: &[&'static str]) -> Result<Choice, Refused> {
    let menu = select(title).items(labels.iter().copied().enumerate()).default_at(0);
    session()
        .and_then(|ui| ui.ask(menu))
        .map(Choice::At)
        .map_err(|failure| refused(title, &failure))
}

/// The line the person types; an empty one, and no terminal, answer `default`.
pub(crate) fn line(title: &str, default: Option<&str>) -> Result<String, Refused> {
    let question = default.into_iter().fold(text(title), clacky::Text::default);
    session().and_then(|ui| ui.ask(question)).map_err(|failure| refused(title, &failure))
}
