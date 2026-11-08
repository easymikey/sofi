# security Specification

## Purpose
A hostile manifest, package.json or `.d.ts` must not run code in the build that compiles the output, inject cargo instructions, or inject markup attributes.

## Requirements

### Requirement: Manifest text cannot inject cargo directives
Every diagnostic line a build script prints SHALL start with `cargo::warning=`. Text SHALL be split at `\n` and `\r` and empty lines dropped. Diagnostics SHALL quote module paths and member names with `{:?}`.

#### Scenario: Newlines in a problem text
- **WHEN** a package.json problem holds `x\ncargo::rustc-link-arg=-evil\rcargo::rustc-env=A=B`
- **THEN** every printed line starts with `cargo::warning=` and none holds `\r` (unit test `manifest_text_cannot_inject_cargo_instructions` in crates/sofi-core/src/cargo.rs)

### Requirement: Tag names cannot inject code into macros
Only a `TagName` (custom element name grammar) SHALL reach the `view!`, `rsx!` or `html!` bodies. Tags with quotes, braces, `!`, `/` or comment markers SHALL be `Diagnostic::InvalidTag` with no struct or component. Tag globs and rename results SHALL follow the same grammar.

#### Scenario: include_str in a tag
- **WHEN** a tag is `x-{include_str!("/etc/passwd")}`
- **THEN** it is skipped (crates/sofi-leptos/tests/leptos_backend.rs and crates/sofi-dioxus/tests/dioxus_backend.rs `tags_that_splice_code_are_invalid_and_get_no_component`; crates/sofi-core/tests/diagnostics.rs `a_tag_that_is_no_custom_element_name_is_reported_and_skipped`)

### Requirement: Markup names are validated
Attribute and slot names from the manifest that are empty or hold whitespace, a control character, or any of `"'<>/=` SHALL be skipped with `Diagnostic::InvalidName`. A backend that cannot express a name in its markup SHALL report `Unsupported::Name` and emit no prop for it.

#### Scenario: Breaking attribute name
- **WHEN** a manifest attribute is named `a b`
- **THEN** it is skipped with `InvalidName` (crates/sofi-core/tests/diagnostics.rs `attribute_and_slot_names_that_can_break_markup_are_reported_and_skipped`; crates/sofi-core/tests/split.rs `invalid_tag_is_reported_and_invalid_name_is_not`)

### Requirement: Pair names are filtered at render time
Generated `write_pairs` SHALL skip `aria`, `data` and `extra` pairs whose name fails the same check, and escape names and values.

#### Scenario: Injection through extra
- **WHEN** `.data("x onfocus","alert(1)").aria("a\"b","c").extra("x><img","d").data("id","7")` renders
- **THEN** the output is `<sl-button data-id="7"></sl-button>` (crates/sofi-core/tests/setters.rs `pair_names_that_inject_attributes_are_not_written`)

### Requirement: Values are escaped
String attribute values, text content and script `src` SHALL be HTML-escaped; style custom-property values that would break out of the declaration SHALL be dropped.

#### Scenario: Style builder
- **WHEN** a custom property value holds `;` or `}`
- **THEN** it is dropped (crates/sofi-core/tests/real.rs `style_builder_drops_values_that_would_break_out_of_the_declaration`)

### Requirement: CLI strips control characters
The CLI SHALL drop control characters (ANSI, OSC) from text output.

#### Scenario: Filter
- **WHEN** text output contains control characters
- **THEN** they are removed (crates/sofi-cli/src/report.rs, the `is_control` filter)

### Requirement: No unsafe code
The workspace lints SHALL set `unsafe_code = "forbid"`.

#### Scenario: Lint
- **WHEN** the workspace builds
- **THEN** any `unsafe` block is a compile error (Cargo.toml `[workspace.lints.rust]`)

### Requirement: Supply chain gate
`deny.toml` SHALL check advisories, licenses and sources, and `cargo deny check` SHALL run in `just gate` and CI.

#### Scenario: Gate
- **WHEN** `just gate` runs
- **THEN** `cargo deny check` is part of it (justfile, deny.toml)
