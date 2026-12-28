use rstest::rstest;
use sofi_types::registry_url::RegistryUrl;

use crate::{
    config,
    diagnostics::{Entry, SECTIONS, entries, lookup},
    file,
};

// Keep every allocation forever. On retirement replace only the title with None.
const ALLOCATIONS: &[(&str, Option<&str>)] = &[
    ("SOFI0001", Some("Invalid command arguments")),
    ("SOFI0002", Some("Unknown diagnostic code")),
    ("SOFI0003", Some("Command execution failed")),
    ("SOFI0100", Some("File read failed")),
    ("SOFI0101", Some("File write failed")),
    ("SOFI0102", Some("Configuration changed during edit")),
    ("SOFI0103", Some("Configuration edit locked")),
    ("SOFI0104", Some("Symbolic link in output path")),
    ("SOFI0105", Some("Required file missing")),
    ("SOFI0106", Some("Input is not UTF-8")),
    ("SOFI0107", Some("Invalid Cargo manifest during config selection")),
    ("SOFI0108", Some("Two configuration files found")),
    ("SOFI0109", Some("Package missing from cache")),
    ("SOFI0200", Some("Invalid TOML configuration")),
    ("SOFI0201", Some("Cannot parse TOML for editing")),
    ("SOFI0202", Some("Missing dependencies table")),
    ("SOFI0203", Some("Generation setting without output")),
    ("SOFI0204", Some("Incompatible bundle settings")),
    ("SOFI0205", Some("Invalid bundle filename")),
    ("SOFI0206", Some("Output path is not UTF-8")),
    ("SOFI0207", Some("Empty vendor directory")),
    ("SOFI0208", Some("Vendor directory path is not UTF-8")),
    ("SOFI0209", Some("Vendor settings are not a table")),
    ("SOFI0210", Some("Invalid vendor scan pattern")),
    ("SOFI0211", Some("Dependency source missing")),
    ("SOFI0212", Some("Expected a string setting")),
    ("SOFI0213", Some("Conflicting dependency sources")),
    ("SOFI0214", Some("Registry override without scoped version")),
    ("SOFI0215", Some("Conflicting registry routes")),
    ("SOFI0216", Some("Invalid named registry scope")),
    ("SOFI0217", Some("Invalid package scope argument")),
    ("SOFI0218", Some("Conflicting registry TLS policies")),
    ("SOFI0219", Some("Dependencies value is not a table")),
    ("SOFI0220", Some("Settings path blocked by a value")),
    ("SOFI0221", Some("Configuration validation failed")),
    ("SOFI0230", Some("Empty asset path")),
    ("SOFI0231", Some("Absolute asset path")),
    ("SOFI0232", Some("Parent step in asset path")),
    ("SOFI0240", Some("Empty import base")),
    ("SOFI0241", Some("Relative or malformed import base")),
    ("SOFI0242", Some("Import base is the site root")),
    ("SOFI0243", Some("Invalid import base character")),
    ("SOFI0250", Some("Invalid npm package name")),
    ("SOFI0251", Some("Invalid npm version range")),
    ("SOFI0252", Some("No supported integrity digest")),
    ("SOFI0253", Some("Incorrect integrity digest length")),
    ("SOFI0254", Some("Conflicting integrity digests")),
    ("SOFI0255", Some("Malformed package URL")),
    ("SOFI0256", Some("Unsupported package URL origin")),
    ("SOFI0257", Some("Unencrypted remote package URL")),
    ("SOFI0258", Some("Registry URL contains a query or fragment")),
    ("SOFI0259", Some("Credentials in package URL")),
    ("SOFI0300", Some("Missing .npmrc variable")),
    ("SOFI0301", Some("Unclosed .npmrc variable")),
    ("SOFI0302", Some("Invalid expanded registry URL")),
    ("SOFI0303", Some("Invalid .npmrc registry URL")),
    ("SOFI0304", Some("Multiple .npmrc problems")),
    ("SOFI0310", Some("Registry unreachable")),
    ("SOFI0311", Some("Unknown registry certificate issuer")),
    ("SOFI0312", Some("Registry certificate rejected")),
    ("SOFI0313", Some("Package not found")),
    ("SOFI0314", Some("Scoped package missing without a registry route")),
    ("SOFI0315", Some("Registry access denied")),
    ("SOFI0316", Some("Invalid registry package metadata")),
    ("SOFI0317", Some("Pinned release unavailable")),
    ("SOFI0318", Some("Legacy shasum without supported integrity")),
    ("SOFI0319", Some("Tarball integrity mismatch")),
    ("SOFI0320", Some("Unreadable package archive")),
    ("SOFI0321", Some("Cache write failed")),
    ("SOFI0322", Some("Cache directory unavailable")),
    ("SOFI0323", Some("Tarball changed for a pinned version")),
    ("SOFI0400", Some("No matching package version")),
    ("SOFI0401", Some("Unreadable dependency requirement")),
    ("SOFI0402", Some("Resolution search limit reached")),
    ("SOFI0410", Some("Malformed advisory line")),
    ("SOFI0411", Some("Security advisory for a resolved release")),
    ("SOFI0500", Some("Generator input is unreadable")),
    ("SOFI0501", Some("Generator cannot load pins")),
    ("SOFI0502", Some("Two generator configurations")),
    ("SOFI0503", Some("Generated output cannot be written")),
    ("SOFI0504", Some("Symbolic link in generated output")),
    ("SOFI0505", Some("Build script output failed")),
    ("SOFI0506", Some("Invalid custom elements manifest")),
    ("SOFI0507", Some("Missing Cargo output directory")),
    ("SOFI0508", Some("Rename produces an invalid tag")),
    ("SOFI0509", Some("Renamed tags collide")),
    ("SOFI0510", Some("No custom elements in manifest")),
    ("SOFI0511", Some("Element selection is empty")),
    ("SOFI0512", Some("Generated code failed an internal check")),
    ("SOFI0513", Some("Absolute placement path")),
    ("SOFI0514", Some("Placement path is not UTF-8")),
    ("SOFI0515", Some("Parent component in placement")),
    ("SOFI0516", Some("Empty placement path")),
    ("SOFI0517", Some("Overlapping output placements")),
    ("SOFI0518", Some("Existing file is not generated")),
    ("SOFI0519", Some("Conflicting Cargo feature definitions")),
    ("SOFI0520", Some("Conflicting file operations")),
    ("SOFI0521", Some("Manifest description failed")),
    ("SOFI0522", Some("Missing generation dependency pin")),
    ("SOFI0523", Some("Generation pin outside requested range")),
    ("SOFI0524", Some("Generation cache directory unavailable")),
    ("SOFI0525", Some("Generation package missing from cache")),
    ("SOFI0526", Some("Invalid library package JSON")),
    ("SOFI0527", Some("Library package name mismatch")),
    ("SOFI0528", Some("Missing in-package custom elements path")),
    ("SOFI0529", Some("Feature printing requires the features layout")),
    ("SOFI0530", Some("Module layout targets a Rust file")),
    ("SOFI0531", Some("Module output has no directory name")),
    ("SOFI0532", Some("Invalid generation configuration")),
    ("SOFI0533", Some("Generation entries cannot be planned")),
    ("SOFI0601", Some("Invalid generator package metadata")),
    ("SOFI0602", Some("Duplicate element declaration")),
    ("SOFI0603", Some("Invalid element tag")),
    ("SOFI0604", Some("Invalid markup name")),
    ("SOFI0605", Some("Tag unsupported by backend")),
    ("SOFI0606", Some("Member name unsupported by backend")),
    ("SOFI0607", Some("Invalid element dependency name")),
    ("SOFI0608", Some("Undeclared element dependency")),
    ("SOFI0609", Some("Unresolved member type")),
    ("SOFI0610", Some("Dependency missing from package cache")),
    ("SOFI0611", Some("Unused tag rename")),
    ("SOFI0612", Some("Conflicting shortened Rust name")),
    ("SOFI0613", Some("Unmatched tag glob")),
    ("SOFI0614", Some("Non-generated output file retained")),
    ("SOFI0615", Some("Empty tag glob")),
    ("SOFI0616", Some("Invalid character in tag glob")),
    ("SOFI0617", Some("Uppercase tag glob")),
    ("SOFI0618", Some("Missing rename separator")),
    ("SOFI0619", Some("Multiple rename wildcards")),
    ("SOFI0620", Some("Unpaired rename wildcard")),
    ("SOFI0621", Some("Question mark in rename pattern")),
    ("SOFI0622", Some("Unused build data-attribute")),
    ("SOFI0701", Some("Unknown custom element")),
    ("SOFI0702", Some("Unknown element attribute")),
    ("SOFI0703", Some("Invalid attribute value")),
    ("SOFI0704", Some("Unknown element slot")),
    ("SOFI0705", Some("No element libraries to lint")),
    ("SOFI0800", Some("Vendor destination missing")),
    ("SOFI0801", Some("Invalid vendor package version")),
    ("SOFI0802", Some("Vendor asset not found")),
    ("SOFI0803", Some("Bundle package identity missing")),
    ("SOFI0804", Some("Configured vendor bundle missing")),
    ("SOFI0805", Some("Unexpected file in vendor destination")),
    ("SOFI0806", Some("Module dependency configured as bundle only")),
    ("SOFI0807", Some("Vendor dependency metadata unavailable")),
    ("SOFI0808", Some("Vendor paths differ only in case")),
    ("SOFI0809", Some("Sync bundle destination missing")),
    ("SOFI0810", Some("Browser package registry construction failed")),
    ("SOFI0811", Some("Browser module tracing failed")),
    ("SOFI0812", Some("Vendor destination cannot be resolved")),
    ("SOFI0820", Some("Cargo build environment missing")),
    ("SOFI0821", Some("Build library cannot be loaded")),
    ("SOFI0822", Some("Browser module bundling failed")),
    ("SOFI0823", Some("Invalid bundle build inputs")),
    ("SOFI0824", Some("Bundle build path inaccessible")),
    ("SOFI0825", Some("Bundle build I/O failed")),
    ("SOFI0826", Some("Bundle fingerprint serialization failed")),
    ("SOFI0900", Some("Registry override for a local folder")),
    ("SOFI0901", Some("Registry override for an unscoped package")),
    ("SOFI0902", Some("Missing library package name")),
    ("SOFI0903", Some("Generation flags for a script package")),
    ("SOFI0904", Some("Stored output for a script package")),
    ("SOFI0905", Some("Added package absent from the resolution")),
    ("SOFI0906", Some("Path libraries failed validation before fetch")),
    ("SOFI0907", Some("No dependency entries to query or remove")),
    ("SOFI0908", Some("No registry dependencies to check for updates")),
    ("SOFI0909", Some("Removal target is not a dependency entry")),
    ("SOFI0910", Some("Package not reachable from project dependencies")),
    ("SOFI0911", Some("Update target is neither a dependency nor a pin")),
    ("SOFI0912", Some("Remaining dependencies need an unpinned release")),
    ("SOFI0913", Some("Invalid Cargo manifest during build script setup")),
    ("SOFI0914", Some("Cargo build dependencies are not a table")),
    ("SOFI0915", Some("Invalid Sofi build dependency declaration")),
    ("SOFI0916", Some("Sofi build dependency name already in use")),
    ("SOFI0917", Some("Sofi build dependency features are not an array")),
    ("SOFI0918", Some("Unsupported config filename for build script setup")),
    ("SOFI0950", Some("Generation job has no manifests")),
    ("SOFI0951", Some("Missing generation output")),
    ("SOFI0952", Some("Several manifests target one Rust file")),
    ("SOFI0953", Some("Several manifests target one module directory")),
    ("SOFI0954", Some("Manifest filename is not UTF-8")),
    ("SOFI0955", Some("Unresolvable symbolic link in output")),
    ("SOFI0956", Some("Editor data overlaps another output")),
    ("SOFI0957", Some("Generation flag requires explicit manifests")),
    ("SOFI0958", Some("Invalid starter package name")),
    ("SOFI0959", Some("Multiple build generation failures")),
];

fn is_valid_code(code: &str) -> bool {
    code.strip_prefix("SOFI")
        .is_some_and(|digits| digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit()))
}

fn is_valid_explanation(entry: &Entry) -> bool {
    let fields = [entry.title, entry.help, entry.explanation, entry.incorrect, entry.correct];
    fields.iter().all(|text| !text.trim().is_empty() && !text.contains("```"))
        && entry.incorrect.trim() != entry.correct.trim()
}

fn has_valid_related_links(entry: &Entry) -> bool {
    let links = entry.related;
    !links.contains(&entry.code)
        && links.iter().all(|code| lookup(code).is_some())
        && links.iter().enumerate().all(|(i, code)| !links[..i].contains(code))
}

#[test]
fn allocations_are_unique_sorted_and_never_reused() {
    assert!(SECTIONS.iter().all(|section| !section.is_empty()));
    assert!(ALLOCATIONS.iter().is_sorted_by(|a, b| a.0 < b.0));
    let invalid_codes: Vec<_> = ALLOCATIONS
        .iter()
        .filter(|&&(code, _)| !is_valid_code(code))
        .map(|&(code, _)| code)
        .collect();
    assert!(invalid_codes.is_empty(), "invalid codes: {invalid_codes:?}");
    let mismatches: Vec<_> = ALLOCATIONS
        .iter()
        .filter(|&&(code, title)| lookup(code).map(|entry| entry.title) != title)
        .collect();
    assert!(mismatches.is_empty(), "title mismatches: {mismatches:?}");
    let active: Vec<_> =
        ALLOCATIONS.iter().filter_map(|&(code, title)| title.map(|_| code)).collect();
    assert_eq!(entries().map(|entry| entry.code).collect::<Vec<_>>(), active);
}

#[rstest]
#[case::edit(file::Error::ConfigChanged { path: "sofi.toml".into() })]
#[case::lock(file::Error::ConfigLocked { lock: "sofi.toml.lock".into() })]
#[case::both(file::Error::BothConfigs {
    sofi_toml: "sofi.toml".into(), cargo_toml: "Cargo.toml".into(),
})]
#[case::vendor(config::Error::EmptyVendorDir)]
#[case::missing(config::Error::NoSource)]
#[case::conflict(config::Error::TwoSources)]
#[case::registry(config::Error::RegistryScope { name: "corp".into(), scope: "ui".into() })]
#[case::scope(config::Error::InvalidPackageScope)]
#[case::tls(config::Error::RegistryTlsConflict {
    name: "corp".into(), url: RegistryUrl::npmjs(),
})]
fn file_and_config_errors_keep_native_help(#[case] error: impl crate::diagnostics::Diagnostic) {
    let code = error.code().unwrap();
    assert_eq!(error.help().unwrap().to_string(), lookup(code).unwrap().help);
}

#[rstest]
fn lookup_does_not_normalize_input(
    #[values("sofi0001", "SOFI1", "SOFI0001 ", "SOFI00010", "SOFI0000", "SOFI9999", "")] code: &str,
) {
    assert!(lookup(code).is_none(), "{code}");
}

#[test]
fn explanations_show_a_concrete_change_in_plain_text() {
    let invalid: Vec<_> =
        entries().filter(|entry| !is_valid_explanation(entry)).map(|entry| entry.code).collect();
    assert!(invalid.is_empty(), "invalid diagnostic explanations: {invalid:?}");
}

#[test]
fn related_codes_link_to_distinct_other_entries() {
    let invalid: Vec<_> =
        entries().filter(|entry| !has_valid_related_links(entry)).map(|entry| entry.code).collect();
    assert!(invalid.is_empty(), "invalid related links: {invalid:?}");
}
