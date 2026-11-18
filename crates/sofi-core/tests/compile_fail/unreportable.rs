use sofi_core::{Plan, config::Config, plan::stage};

fn silent(removal: Plan<Config, stage::Loaded>) {
    let _plan = removal.report();
}

fn main() {}
