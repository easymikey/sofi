use sofi_core::plan::stage::{Configured, Stage};

struct ForgedStage;

impl Stage for ForgedStage {
    type Settled = Self;
}

fn forged_configured() -> Configured {
    Configured {}
}

fn main() {}
