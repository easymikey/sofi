use sofi_core::{
    registries::Registries,
    plan::answer::{
        Audited, Cached, ComparedManifests, Fetched, Generated, Linted, Listed, Read, Resolved,
    },
    resolve::Resolution,
};

fn forged_resolved<T>(value: T, resolution: Resolution) -> Resolved<T> {
    Resolved { value, resolution }
}

fn forged_audited<T>(value: T) -> Audited<T> {
    Audited { value, advisories: Vec::new() }
}

fn forged_read<T>(value: T) -> Read<T> {
    Read { value, config: None, files: Vec::new(), registries: Registries::default() }
}

fn forged_listed<T>(value: T) -> Listed<T> {
    Listed { value, dirs: Vec::new() }
}

fn forged_cached<T>(value: T) -> Cached<T> {
    Cached { value, found: Vec::new() }
}

fn forged_fetched<T>(value: T) -> Fetched<T> {
    Fetched { value, outcomes: Vec::new() }
}

fn forged_compared_manifests<T>(value: T) -> ComparedManifests<T> {
    ComparedManifests { value, diffs: Vec::new() }
}

fn forged_generated<T>(value: T) -> Generated<T> {
    Generated { value, response: Err(Vec::new()) }
}

fn forged_linted() -> Linted {
    Linted { findings: Vec::new() }
}

fn main() {}
