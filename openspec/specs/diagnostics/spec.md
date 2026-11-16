# diagnostics Specification

## Purpose
`Errors` are failures that stop generation; `Diagnostic`s are warnings that do not. Both are data; the CLI decides output format.

## Requirements

### Requirement: Errors is non-empty and accumulates
`Errors` SHALL hold at least one `Error` and SHALL NOT implement `Default`. `From<Error>` SHALL build one; `IntoIterator<Item = Error>` SHALL yield every error in order. Independent failures (settings, inputs, placements, per-placement generation) SHALL be combined, not short-circuited.

#### Scenario: Several errors in order
- **WHEN** two independent results fail and are combined
- **THEN** both errors are kept in order (unit test `all_keeps_every_error_in_order` in crates/sofi-codegen/src/error.rs)

### Requirement: Errors display forms
A single-error `Errors` SHALL `Display` as the error text. Several SHALL display as `N errors:` followed by `\n  <error>` per error. `Debug` SHALL equal `Display`. `Errors` SHALL implement `std::error::Error`.

#### Scenario: Two errors
- **WHEN** two `RenamedTag` errors are combined
- **THEN** the text is `2 errors:\n  renaming <x-a> with "x-*" = "y-*" gives "a", which is not a custom element name\n  renaming <x-a> with "x-*" = "y-*" gives "b", which is not a custom element name` (crates/sofi-codegen/src/error.rs `all_keeps_every_error_in_order`)

### Requirement: Error variants and triggers
`Error` SHALL be `#[non_exhaustive]`. Each variant SHALL be raised by the trigger in the first scenario.

#### Scenario: Triggers
- **WHEN** each failure occurs
- **THEN** the variant is: `Read` (manifest unreadable), `Write` (output unwritable), `Json` (manifest not valid JSON of the expected shape), `In { manifest, error }` (wraps placement-level errors with the manifest; `Read` and `Json` are not wrapped), `Emit` (a name yields invalid Rust), `OutDir` (`OUT_DIR` unset), `Glob`, `Rename`, `RenamedTag { tag, from, to, renamed }`, `NothingSelected { manifest, hint }` (`only` and `except` keep no element), `Placement` (`Absolute`, `Parent`, `Empty`, `Overlaps`, `NotGenerated`), `SharedNamesElement` (features placement where a shared item names an element struct), `DuplicateBody`, `PlaceholderInText`, `UnmatchedPlaceholder` (port markup-body placeholder violations) (crates/sofi-codegen/src/error.rs)

#### Scenario: Error texts quote their input and suggest a fix
- **WHEN** an error is displayed
- **THEN** the text is: `Placement` `cannot place "<path>": <problem>`; `RenamedTag` `renaming <t> with "<from>" = "<to>" gives "<renamed>", which is not a custom element name`; `Glob` `tag glob "<g>" <problem>`, then `; did you mean "<lower>"?` when the glob has an upper-case letter and the lower-case glob matches a tag of the manifest; `NothingSelected` `nothing to generate: no element of "<manifest>" is left after only and except`, then `; did you mean "<t>"?` when the first unused glob has a closest tag (crates/sofi-codegen/tests/texts.rs)

#### Scenario: Empty selection
- **WHEN** `Elements::generate` is given `only` and `except` that keep no element
- **THEN** the error is `NothingSelected`, not an empty module; `diff` takes `None` for a side without elements, which `sofi diff` uses for a side with only that error (crates/sofi-codegen/tests/texts.rs, crates/sofi/src/bin/sofi/main.rs)

#### Scenario: Malformed JSON
- **WHEN** the manifest is not valid JSON
- **THEN** `Error::Json` names the path (crates/sofi-codegen/tests/generate.rs, crates/sofi/tests/cli.rs `bad_input_fails_in_one_line`)

#### Scenario: Placeholder in text
- **WHEN** a description contains the text of a markup placeholder
- **THEN** the error is `a doc, a string or a body contains the markup placeholder __sofi_body_XA_view` (crates/sofi-leptos/tests/leptos_backend.rs `placeholder_text_in_a_description_is_an_error_not_a_miscompile`)

### Requirement: Diagnostics are data
`Diagnostic` SHALL be `#[non_exhaustive]`, `Serialize` with `{"kind":"snake_case",..}`, `Display` as one line, and SHALL NOT stop generation; the code is still produced.

#### Scenario: Diagnostic kind in JSON
- **WHEN** a diagnostic is serialized
- **THEN** it has a `kind` such as `duplicate_tag` (crates/sofi/tests/cli.rs `json_markup_diagnostics_name_their_backend`)

### Requirement: Diagnostic variants and triggers
Core SHALL emit the ten `Diagnostic` variants of the first scenario, each on its trigger.

#### Scenario: Triggers
- **WHEN** each condition occurs
- **THEN** the diagnostic is: `InvalidPackageJson { path, problem }` (package.json not valid JSON, its `name`/`customElements`/`exports` ignored); `DuplicateTag { tag, module }` (later declaration skipped, first kept); `InvalidTag { tag, module }` (tag is no `TagName`, element skipped); `InvalidName { tag, name }` (attribute or slot name empty or with whitespace, control character or `"'<>/=`, skipped); `Unsupported { backend, tag, what }` (a backend returns `Unsupported::Tag` or `Unsupported::Name(n)`; core adds tag and backend name); `InvalidDependency { tag, dependency }` (dependency is no custom element name, skipped); `UnknownDependency { tag, dependency }` (dependency not declared, so `script_tags` cannot load it); `Unresolved { tag, names }` (one per element: attributes and properties typed `Unknown`); `UnusedRename { from }`; `UnusedGlob { glob, closest }` (closest: the manifest tag within edit distance 2 of the glob without `*`s) (crates/sofi-codegen/src/error.rs)

#### Scenario: Duplicate tag and unresolved for every backend
- **WHEN** a manifest declares a tag twice and has unresolvable types
- **THEN** `DuplicateTag` and `Unresolved` appear for html, maud, leptos and dioxus (crates/sofi-codegen/tests/diagnostics.rs `duplicate_tag_and_unresolved_for_every_backend`)

#### Scenario: Package.json that is not JSON
- **WHEN** the sibling package.json is malformed
- **THEN** `InvalidPackageJson` is reported and generation continues (crates/sofi-codegen/tests/diagnostics.rs `a_package_json_that_is_not_json_is_a_diagnostic`)

#### Scenario: Names that break markup
- **WHEN** an attribute or slot name holds a space or `>`
- **THEN** `InvalidName` is reported and the name is skipped (crates/sofi-codegen/tests/diagnostics.rs `attribute_and_slot_names_that_can_break_markup_are_reported_and_skipped`)

#### Scenario: Dependencies
- **WHEN** a dependency is undeclared or not an element name
- **THEN** `UnknownDependency` or `InvalidDependency` is reported (crates/sofi-codegen/tests/scripts.rs `unknown_dependency_is_a_diagnostic`, `invalid_dependency_is_a_diagnostic`)

### Requirement: Diagnostic display texts
`Display` SHALL give one line per diagnostic in the forms of the first scenario.

#### Scenario: Forms
- **WHEN** a diagnostic is displayed
- **THEN** the text is: `UnusedRename` `rename "<from>" renames no kept tag`; `UnusedGlob` `tag glob "<g>" matches no tag`, then `; did you mean "<t>"?` when `closest` is set; `DuplicateTag` `duplicate tag <t> in "<m>", keeping the first`; `InvalidTag` `tag "<t>" in "<m>" is not a custom element name, skipping it`; `InvalidName` `<t> name "<n>" is not a markup name, skipping it`; `Unsupported::Name` `<t> "<n>" is not a <backend> markup name, no prop`; `Unsupported::Tag` `<t> is not a valid <Backend> tag, no component markup`; `InvalidDependency` `<t> depends on "<d>", which is not a custom element name`; `UnknownDependency` `<t> depends on <d>, which the manifest does not declare`; `Unresolved` `<t> a, b typed Unknown` (crates/sofi-codegen/src/error.rs)

#### Scenario: Messages name the backend
- **WHEN** a markup-name diagnostic is shown for each backend
- **THEN** the message names that backend (crates/sofi-codegen/tests/diagnostics.rs `messages_name_the_backend_as_they_did_before_the_trait`)

### Requirement: Backends cannot forge diagnostics
A `Backend` SHALL return only `Vec<Unsupported>` from `unsupported(&Element)`; core SHALL add the tag and the backend name.

#### Scenario: Invalid tag only
- **WHEN** a manifest has `x-a` with a bad attribute name and an invalid tag
- **THEN** leptos and dioxus report only the unsupported items (crates/sofi-dioxus/tests/dioxus_backend.rs `reports_invalid_tags_only`; crates/sofi-leptos/tests/leptos_backend.rs `reports_skipped_names_and_invalid_tags`)
