use sofi_core::{plan::answer::Resolved, resolve::Resolution};

fn by_literal<R>(roots: R, found: Resolution) -> Resolved<R> {
    Resolved { value: roots, resolution: found }
}

fn main() {}
