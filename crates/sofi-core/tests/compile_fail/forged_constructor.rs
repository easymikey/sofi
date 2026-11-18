use sofi_core::{plan::answer::Resolved, resolve::Resolution};

fn by_constructor<R>(roots: R, found: Resolution) -> Resolved<R> {
    Resolved::of(roots, found)
}

fn main() {}
