//! Questions as values. A value says what it would ask; the shell asks it,
//! or takes the flag's answer and asks nothing.

/// Why a question got no answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, miette::Diagnostic)]
pub enum Error {
    /// There is nobody to ask.
    #[error("`{title}` needs an answer and there is no terminal")]
    #[diagnostic(help("answer it with a flag, or run in a terminal"))]
    Unanswered {
        /// The question.
        title: String,
    },
    /// The person gave up.
    #[error("cancelled")]
    Cancelled,
}

/// What a person answered to a menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// A position in the labels, from 0; it may be past their end.
    At(usize),
    /// Text that is no position at all.
    Other(String),
}

/// Choices with their labels. There is always a first one. A position past
/// the end picks nothing: the shell asks again.
///
/// # Examples
///
/// ```
/// # use sofi_core::ask::Menu;
/// let menu = Menu::new("Backend", (1, "maud"), [(2, "leptos")]);
/// assert_eq!(menu.labels(), ["maud", "leptos"]);
/// assert_eq!(menu.pick(1), Some(2));
/// assert_eq!(menu.pick(2), None);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu<A> {
    /// The question.
    pub title: &'static str,
    first: (A, &'static str),
    rest: Vec<(A, &'static str)>,
}

impl<A> Menu<A> {
    /// A menu of `first` and `rest`, each choice with its label.
    #[must_use]
    pub fn new(
        title: &'static str,
        first: (A, &'static str),
        rest: impl IntoIterator<Item = (A, &'static str)>,
    ) -> Self {
        Self { title, first, rest: rest.into_iter().collect() }
    }

    /// The labels, in order.
    #[must_use]
    pub fn labels(&self) -> Vec<&'static str> {
        core::iter::once(&self.first).chain(&self.rest).map(|(_, label)| *label).collect()
    }

    /// The choice at `position`, from 0; none past the end.
    #[must_use]
    pub fn pick(&self, position: usize) -> Option<A>
    where
        A: Clone,
    {
        core::iter::once(&self.first)
            .chain(&self.rest)
            .nth(position)
            .map(|(choice, _)| choice.clone())
    }
}

/// One question with a typed answer.
#[derive(Debug, Clone)]
pub enum Prompt<A> {
    /// A flag answered already.
    Given(A),
    /// A menu.
    Choose(Menu<A>),
    /// A typed line; `parse` is the parser of `A`, and a line it refuses is
    /// asked again.
    Text {
        /// The question.
        title: String,
        /// What an empty line, and a run without a terminal, answers.
        default: Option<String>,
        /// Turns a line into an answer, or says why not.
        parse: fn(&str) -> Result<A, String>,
    },
}

impl<A> Prompt<A> {
    /// The prompt, unless a flag `given` answered it.
    ///
    /// # Examples
    ///
    /// ```
    /// # use sofi_core::ask::{Menu, Prompt};
    /// let menu = Prompt::Choose(Menu::new("Backend", (1, "maud"), []));
    /// assert!(matches!(menu.unless(Some(2)), Prompt::Given(2)));
    /// ```
    #[must_use]
    pub fn unless(self, given: Option<A>) -> Self {
        given.map(Self::Given).unwrap_or(self)
    }
}
