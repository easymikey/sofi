//! Where a plan is in the order of effects. Every stage is a type without
//! values: it is written only as the second argument of [`Plan`](crate::plan::Plan).

use core::marker::PhantomData;

mod sealed {
    pub trait Sealed {}
}

/// A stage of a plan. The stages and their marks are sealed and all are
/// declared in this module.
pub trait Stage: sealed::Sealed {
    /// The stage a pure step leaves the plan at.
    type Settled: Stage;
}

/// Nothing is known of the project yet.
#[derive(Debug)]
pub enum Start {}
/// The config file was read, or found missing. Only `or_default` sees
/// which; every other step goes on from a missing file as from an error.
#[derive(Debug)]
pub enum Configured {}
/// The plan holds its first value: a config, or one it was given.
#[derive(Debug)]
pub enum Loaded {}
/// The packuments are read and the search is over.
#[derive(Debug)]
pub enum Resolved {}
/// The registries were asked for advisories of what the search picked.
#[derive(Debug)]
pub enum Audited {}
/// The packages are in the cache.
#[derive(Debug)]
pub enum Fetched {}
/// The shell has answered the plan's manifest comparison, lint or generation step.
#[derive(Debug)]
pub enum GeneratorAnswered {}
/// The plan is a `Report`: nothing goes after it.
#[derive(Debug)]
pub enum Reported {}
/// Files were read at `S`, and no pure step has used them yet.
#[derive(Debug)]
pub struct Read<S>(PhantomData<S>);
/// Directories were listed at `S`, and no pure step has used them yet.
#[derive(Debug)]
pub struct Listed<S>(PhantomData<S>);
/// Source and destination pairs were compared at `S`, and no pure step has used the result yet.
#[derive(Debug)]
pub struct CopyChecked<S>(PhantomData<S>);
/// The cache was looked up at `S`, and no pure step has used the answer yet.
#[derive(Debug)]
pub struct Cached<S>(PhantomData<S>);

impl<S: Stage> sealed::Sealed for Read<S> {}
impl<S: Stage> sealed::Sealed for Listed<S> {}
impl<S: Stage> sealed::Sealed for CopyChecked<S> {}
impl<S: Stage> sealed::Sealed for Cached<S> {}

impl<S: Stage> Stage for Read<S> {
    type Settled = S::Settled;
}
impl<S: Stage> Stage for Listed<S> {
    type Settled = S::Settled;
}
impl<S: Stage> Stage for CopyChecked<S> {
    type Settled = S::Settled;
}
impl<S: Stage> Stage for Cached<S> {
    type Settled = S::Settled;
}

/// The single source of the order. `stages! { $ order [chain] effects { .. } marks { .. } }`:
/// every stage of `chain` gets `Sealed` and `Stage`; every row
/// `Mark: Requests => Leaves` gives the mark to the stages from `Requests` up
/// to, not including, `Leaves`, so no stage between can be forgotten; an
/// effect row also declares its mark, with `order` as the first note.
/// A macro because nothing else on stable can both compare stage names
/// (the inner `span!`, made per row) and put one literal into several
/// `#[diagnostic::on_unimplemented]` attributes, which take no `concat!`.
macro_rules! stages {
    // The stage after the first effect settles at the next one, so a
    // pure step is enough to leave it.
    (@chain [$start:ident $opened:ident $next:ident $($stage:ident)*]) => {
        impl sealed::Sealed for $opened {}
        impl Stage for $opened {
            type Settled = $next;
        }
        stages!(@settled [$start $next $($stage)*]);
    };
    (@settled [$($stage:ident)*]) => {$(
        impl sealed::Sealed for $stage {}
        impl Stage for $stage {
            type Settled = Self;
        }
    )*};
    (@span $d:tt $mark:ident $requests:ident $leaves:ident [$($chain:ident)*]) => {
        macro_rules! span {
            (off [$requests $d($d rest:ident)*]) => { span!(on [$requests $d($d rest)*]); };
            (off [$d skip:ident $d($d rest:ident)*]) => { span!(off [$d($d rest)*]); };
            (on [$leaves $d($d rest:ident)*]) => {};
            (on [$d at:ident $d($d rest:ident)*]) => {
                impl marks::$mark for $d at {}
                impl $mark for $d at {}
                span!(on [$d($d rest)*]);
            };
        }
        // `Before` is skipped like any stage that is not `$needs`: without it the
        // skip rule would be unused for a span that starts at the first stage.
        span!(off [Before $($chain)*]);
    };
    ($d:tt $order:tt $chain:tt effects { $(
        $(#[$doc:meta])* $effect:ident: $mark:ident, $requests:ident => $leaves:ident,
        $message:tt $(, $note:tt)*;
    )* } marks { $($plain:ident: $since:ident => $until:ident;)* }) => {
        /// One private trait per mark: only the rows below say which
        /// stage has which mark, so no other file of the crate can add one.
        mod marks {
            $(pub trait $mark {})*
            $(pub trait $plain {})*
        }
        #[cfg(test)]
        const ORDER: &str = $order;
        #[cfg(test)]
        const EFFECTS: &[&str] = &[$(stringify!($effect)),*];
        stages!(@chain $chain);
        $(
            $(#[$doc])*
            #[diagnostic::on_unimplemented(
                message = $message,
                label = "this plan is at `{Self}`",
                note = $order $(, note = $note)*
            )]
            pub trait $mark: Stage + marks::$mark {}
            stages!(@span $d $mark $requests $leaves $chain);
        )*
        $(stages!(@span $d $plain $since $until $chain);)*
    };
}

stages! {
    $ "the order is `.resolve().audit().fetch().compare_manifests()`, each at most once, pure steps between. The generator step can also be `.generate()` or `.lint()`"
    [Start Configured Loaded Resolved Audited Fetched GeneratorAnswered Reported]
    effects {
        /// The stages `resolve` may follow.
        resolve: Unresolved, Configured => Resolved,
            "too late for `resolve` at `{Self}`: it goes once, before `.fetch()`";
        /// The stage `audit` may follow: the one `resolve` leaves the plan at.
        audit: Unaudited, Resolved => Audited,
            "no `audit` at `{Self}`: it goes once, straight after `.resolve()`";
        /// The stages `fetch` may follow.
        fetch: Unfetched, Configured => Fetched,
            "too late for `fetch`: it goes once, before a generator step";
        /// The stages a manifest comparison, lint or generation step may follow.
        compare_manifests: BeforeGenerator, Configured => GeneratorAnswered,
            "too late for a generator step at `{Self}`: run `compare_manifests`, `lint` or `generate` only once",
            "supply all manifest pairs at once with `impl elements::ManifestComparisons` when comparing manifests";
    }
    marks {
        Unstarted: Start => Configured;
        Settled: Configured => Reported;
    }
}

/// The stage `config` and `ready` open a plan at.
#[diagnostic::on_unimplemented(
    message = "already started: `config` and `ready` open a plan, and only one of them does",
    label = "this plan is at `{Self}`",
    note = "a second file is a `.read()` of a value with `impl file::Paths`"
)]
pub trait Unstarted: Stage + marks::Unstarted {}

/// The stages `read`, `list`, `then` and `report` may follow: the
/// plan holds a value, and the answer of the last effect is used.
#[diagnostic::on_unimplemented(
    message = "no `read`, `list`, `then` or `report` at `{Self}`",
    label = "this plan is at `{Self}`",
    note = "after `read` or `list` a pure step (`map`, `try_map`) uses the answer first; a plan at `Start` is opened by `config` or `ready`; after `report` or `then` it is over"
)]
pub trait Settled: Stage + marks::Settled {}

#[cfg(test)]
mod tests {
    use crate::plan::stage::{EFFECTS, ORDER};

    #[test]
    fn the_order_every_diagnostic_shows_is_the_effects_as_they_are_declared() {
        let chain = EFFECTS.iter().flat_map(|effect| [".", effect, "()"]).collect::<String>();

        assert_eq!(
            ORDER,
            format!(
                "the order is `{chain}`, each at most once, pure steps between. The generator step can also be `.generate()` or `.lint()`"
            )
        );
    }
}
