use sofi_core::{Plan, plan::{Resolvable, stage}};

fn used_twice<R: Resolvable>(plan: Plan<R, stage::Loaded>) {
    let _first = plan.resolve();
    let _second = plan.resolve();
}

fn main() {}
