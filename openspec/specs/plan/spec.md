# plan Specification

## Purpose
`Codegen` says where each `Elements` module lands, relative to a root it does not know. `run`, `write_to` and `check` are the effects. A plan is pure and cheap; building it reads nothing.

## Requirements

### Requirement: Placement constructors
`Codegen::file(path, e)` SHALL place one file. `Codegen::modules(dir, e)` SHALL place `dir/mod.rs` plus one file per element, with what several elements share in `mod.rs`. `Codegen::features(dir, e)` SHALL be as `modules` with each element module behind the cargo feature named after its tag, and SHALL add `Effect::Features` with the `[features]` table. A plan SHALL be able to mix backends.

#### Scenario: File placement is the Display text
- **WHEN** `Codegen::file("a.rs", e).write_to(root)` runs
- **THEN** `root/a.rs` equals `e.generate()?.to_string()` (crates/sofi-codegen/tests/build.rs `a_file_placement_is_the_display_text`)

#### Scenario: Features table
- **WHEN** `Codegen::features("elements", e)` is checked
- **THEN** one `Effect::Features` lists each element feature and the features it enables (crates/sofi-codegen/tests/build.rs `features_list_each_element`; crates/sofi-maud/tests/split.rs `features_gate_modules_and_follow_dependencies`)

### Requirement: Codegen is a monoid
`Codegen::default()` SHALL be empty (interpreters return `Ok` and do nothing). `FromIterator<Codegen>` and `From<[Codegen; N]>` SHALL concatenate placements in order. There SHALL be no `Add`.

#### Scenario: Two libraries in one plan
- **WHEN** `Codegen::from([Codegen::file("a.rs", ..), Codegen::file("b.rs", ..)])` is run
- **THEN** both files are written (crates/sofi-codegen/tests/build.rs `two_libraries_in_one_crate`)

### Requirement: Placement problems are all reported
Placement paths SHALL be relative with only normal components and SHALL be disjoint (no path equals or contains another). Each violation SHALL be `Error::Placement { path, problem }` with `Absolute`, `Parent`, `Empty` or `Overlaps(other)`; all violations SHALL be reported together, each naming its manifest via `Error::In`.

#### Scenario: Every bad placement at once
- **WHEN** a plan holds `/abs.rs`, `../up.rs`, `""`, and `lib` plus `lib/x.rs`
- **THEN** one `Errors` lists all four problems (crates/sofi-codegen/tests/build.rs `every_bad_placement_is_reported_together`, `each_error_names_its_manifest`)

### Requirement: Failure writes nothing
Every interpreter SHALL, in order: check placements, generate every placement, and if anything failed return all errors and write nothing; otherwise compute effects against disk and apply them.

#### Scenario: Rejected plan
- **WHEN** one of two placements has a missing manifest
- **THEN** the other is not written (crates/sofi-codegen/tests/build.rs `a_rejected_plan_writes_nothing`, `placement_generation_and_hand_written_errors_come_together`)

### Requirement: Header check protects hand-written files
A file a placement writes that exists without the `GENERATED_HEADER` prefix SHALL give `Error::Placement` with `PlacementProblem::NotGenerated(path)` and SHALL NOT be overwritten. In a module directory, a `.rs` file no longer part of the module SHALL be `Effect::Remove` when it starts with the header and `Effect::Keep` otherwise.

#### Scenario: Hand-written file
- **WHEN** `a.rs` holds `// mine` and `Codegen::file("a.rs", ..).write_to(root)` runs
- **THEN** the error says `was not written by sofi` and the file is unchanged (crates/sofi-codegen/tests/build.rs `a_hand_written_file_is_not_overwritten`; crates/sofi/tests/cli.rs `split_keeps_files_sofi_did_not_generate`)

#### Scenario: Stale generated file removed
- **WHEN** an element is dropped from a modules placement and `write_to` runs again
- **THEN** its file is removed (crates/sofi-codegen/tests/build.rs `modules_are_written_checked_and_cleaned`)

### Requirement: Effects
`write_to(root)` SHALL write files that differ and return `Vec<Effect>`: `Write { path, old, new }`, `Remove { path, old }`, `Keep { path }`, `Warn { manifest, diagnostic }`, `Features { dir, table }`, and first `Input { path }` for each manifest, package.json and `.d.ts` file the run read, once each. `Effect` SHALL be `#[non_exhaustive]`. Unchanged files SHALL NOT be rewritten, so mtimes stay. `Effect::changes_disk()` SHALL be true for `Write` and `Remove` only.

#### Scenario: Unchanged files keep mtime
- **WHEN** `write_to` runs twice
- **THEN** the second run returns no `Write` and file mtimes are unchanged (crates/sofi-codegen/tests/build.rs `unchanged_files_keep_their_mtime`)

### Requirement: check mirrors write_to without writing
`check(root)` SHALL return what `write_to(root)` would return on an unchanged disk and SHALL write nothing. After `write_to(root)`, `check(root)` SHALL contain no `Write` or `Remove`.

#### Scenario: Check equals write
- **WHEN** `check` then `write_to` run on an empty root
- **THEN** the effect lists are equal and `check` wrote nothing (crates/sofi-codegen/tests/build.rs `check_returns_what_write_to_would_and_writes_nothing`)

### Requirement: write_to links split modules with mod items
`write_to` / `check` SHALL link element files in `mod.rs` as `pub mod name;`. `run` SHALL link them with `pub mod name { include!(concat!(env!("OUT_DIR"), "/dir/name.rs")); }`.

#### Scenario: Include from OUT_DIR
- **WHEN** a crate `include!`s `OUT_DIR/elements/mod.rs` written by `run`
- **THEN** the crate compiles (crates/sofi-codegen/tests/build.rs `a_crate_includes_the_modules_from_out_dir`, `write_to_links_the_modules_with_mod_items`)

### Requirement: run is the build-script effect
`run()` SHALL use `OUT_DIR` as root; when unset it SHALL return `Error::OutDir` together with other errors. It SHALL print `cargo::rerun-if-changed=<file>` once per manifest (also of a failed placement) and per file read, then, only when nothing failed, `cargo::warning=` per diagnostic and the `[features]` table for `features` placements. `build(m)` of core and of each port SHALL equal `Codegen::file("elements.rs", Elements::new(m)).run()`.

#### Scenario: Failed build still watches
- **WHEN** the manifest is missing
- **THEN** stdout has `cargo::rerun-if-changed=tests/fixtures/missing.json` and the run fails with `cannot read` (crates/sofi-codegen/tests/build.rs `a_failed_build_still_watches_the_manifest`)

#### Scenario: Missing OUT_DIR
- **WHEN** `OUT_DIR` is unset
- **THEN** the result is `Error::OutDir` (crates/sofi-codegen/tests/build.rs `a_missing_out_dir_is_an_error`)

### Requirement: inputs for watchers
A successful `write_to`, `check` or `run` SHALL report the manifests and the package.json and `.d.ts` files generation read as `Effect::Input`, each once: `Input::Project { path }` for a file of the project, relative to the manifest's directory as the manifest's path was given, and `Input::Cached { name, version }` for a file of a cached package, which does not change under one name and version. `run` SHALL print `cargo::rerun-if-changed=` for the manifests, also of failed placements, and for every `Input::Project`; an `Input::Cached` has none. There is no separate `Codegen::inputs`.

#### Scenario: Inputs include d.ts files
- **WHEN** a placement resolves named types
- **THEN** the effects include `Input` for the `.d.ts` files (crates/sofi-codegen/tests/named.rs `a_run_reports_the_d_ts_files_generation_reads_as_inputs`)
