use sofi_core::{Plan, config::Config, plan::stage};

fn used_twice(plan: Plan<Config, stage::Loaded>) {
    let _first = plan.resolve();
    let _second = plan.resolve();
}

fn main() {}
