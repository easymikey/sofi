#![expect(
    missing_docs,
    reason = "the included generated modules carry only upstream docs"
)]
//! Real component library manifests: generation, compilation and type coverage.

use std::fmt::Write as _;

#[expect(
    clippy::doc_lazy_continuation,
    clippy::doc_link_with_quotes,
    clippy::doc_markdown,
    clippy::doc_overindented_list_items,
    clippy::struct_excessive_bools,
    clippy::too_many_lines,
    reason = "docs come from upstream manifests; element shapes come from upstream APIs"
)]
pub mod generated {
    #[path = "../generated/lion.rs"] pub mod lion;
    #[path = "../generated/material_web.rs"] pub mod material_web;
    #[path = "../generated/shoelace.rs"] pub mod shoelace;
    #[path = "../generated/webawesome.rs"] pub mod webawesome;
}

/// Name, fixture source path, fixture JSON, checked-in generated file,
/// package directory with the `.d.ts` files.
const FIXTURES: [(&str, &str, &str, &str, Option<&str>); 4] = [
    (
        "lion",
        "tests/fixtures/lion-0.26.0.json",
        include_str!("fixtures/lion-0.26.0.json"),
        include_str!("generated/lion.rs"),
        Some("tests/fixtures/lion/dist-types"),
    ),
    (
        "material_web",
        "tests/fixtures/material-web-2.5.0.json",
        include_str!("fixtures/material-web-2.5.0.json"),
        include_str!("generated/material_web.rs"),
        None,
    ),
    (
        "shoelace",
        "tests/fixtures/shoelace-2.20.1.json",
        include_str!("fixtures/shoelace-2.20.1.json"),
        include_str!("generated/shoelace.rs"),
        None,
    ),
    (
        "webawesome",
        "tests/fixtures/webawesome-3.14.0.json",
        include_str!("fixtures/webawesome-3.14.0.json"),
        include_str!("generated/webawesome.rs"),
        Some("tests/fixtures/webawesome"),
    ),
];

#[test]
fn checked_in_files_are_current() {
    for (name, source, json, checked_in, package) in FIXTURES {
        let fresh =
            sofi_core::generate(json, source, package.map(std::path::Path::new))
                .unwrap_or_else(|error| error.to_string());
        assert!(fresh == checked_in, "{name}: generated file is stale");
    }
}

#[test]
fn type_coverage() -> Result<(), Box<dyn std::error::Error>> {
    for (name, _, json, _, package) in FIXTURES {
        let coverage =
            sofi_core::type_coverage(json, package.map(std::path::Path::new))?;
        let unknown: usize = coverage.unknown.iter().map(|(_, count)| count).sum();
        let mut report = format!(
            "attributes: {}\nmapped: {}\nunknown: {unknown}\n\n",
            coverage.attributes,
            coverage.attributes - unknown
        );
        for (text, count) in &coverage.unknown {
            writeln!(report, "{count:>4}  {text}")?;
        }
        write!(
            report,
            "\nproperties: {}\nmapped: {}\nhost: {}\nunknown: {}\n",
            coverage.properties,
            coverage.properties
                - coverage.host_properties
                - coverage.unknown_properties,
            coverage.host_properties,
            coverage.unknown_properties
        )?;
        write!(
            report,
            "\nevents: {}\ndetail: {}\nhost: {}\nnone: {}\n",
            coverage.events,
            coverage.detail_events,
            coverage.host_events,
            coverage.events - coverage.detail_events - coverage.host_events
        )?;
        let [slots, parts, css_properties, states] = coverage.style;
        write!(
            report,
            "\nslots: {slots}\nparts: {parts}\ncss properties: {css_properties}\nstates: {states}\n"
        )?;
        insta::assert_snapshot!(format!("coverage_{name}"), report);
    }
    Ok(())
}
