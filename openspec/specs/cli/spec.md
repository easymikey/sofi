# cli Specification

## Purpose
`sofi` is the command-line shell around `Elements` and `Plan`: `gen`, `check` (as `gen --check`), `diff`, `lint`, `init`. `config.rs` is pure (flags and `sofi.toml` to jobs to plans); `main.rs` reads, writes and prints.

## Requirements

### Requirement: Exit codes
Every subcommand SHALL exit 0 when clean, 1 for drift under `gen --check`, a breaking change from `diff`, or a `lint` finding, and 2 on error. A run of several jobs SHALL exit with the worst outcome.

#### Scenario: Drift
- **WHEN** `sofi gen --check` finds a file that would change
- **THEN** exit status is 1 and nothing is written (crates/sofi-cli/tests/cli.rs `check_reports_drift_and_writes_nothing`)

#### Scenario: Breaking diff and lint finding
- **WHEN** `sofi diff` finds a breaking change, or `sofi lint` finds a finding
- **THEN** exit status is 1 (crates/sofi-cli/tests/cli.rs `diff_classifies_changes_and_fails_on_breaking`, `lint_prints_findings_and_fails`)

#### Scenario: Error
- **WHEN** a manifest is unreadable
- **THEN** exit status is 2 with one error line (crates/sofi-cli/tests/cli.rs `bad_input_fails_in_one_line`)

### Requirement: gen flags
`sofi gen [MANIFESTS..] -o PATH` SHALL accept the flags listed in the first scenario. `-o` SHALL be a directory, or a `.rs` file for one manifest. `--backend core` SHALL be rejected.

#### Scenario: Flag list
- **WHEN** `sofi gen --help` is read
- **THEN** it lists `--config PATH` (default `sofi.toml`), `--types DIR`, `--only GLOBS` and `--except GLOBS` (repeatable, comma-separated), `--rename FROM=TO` (repeatable, first match wins), `--check`, `--layout file|modules|features` (default `file`), `--print-features`, `--backend html|maud|dioxus|leptos` (default `html`), `--format text|json`, `--watch`, `-q/--quiet`, `--vscode-data PATH`, `--css-data PATH` (crates/sofi-cli/src/main.rs `struct Gen`)

#### Scenario: Several manifests
- **WHEN** two manifests are given with `-o dir/`
- **THEN** one file per manifest is written (crates/sofi-cli/tests/cli.rs `several_manifests_write_one_file_each`)

#### Scenario: File output with several manifests
- **WHEN** `-o x.rs` and two manifests are given
- **THEN** it fails in one line (crates/sofi-cli/tests/cli.rs `file_output_with_several_manifests_fails_in_one_line`)

#### Scenario: Backend core is rejected
- **WHEN** `--backend core` is given
- **THEN** the run fails (crates/sofi-cli/tests/cli.rs `backend_core_is_rejected`)

#### Scenario: Filtering and renaming
- **WHEN** `--only` and `--rename` are given
- **THEN** only matching elements are written, renamed; rules do not stack (crates/sofi-cli/tests/cli.rs `tags_filter_elements`, `rename_flag_renames_tags_and_rules_do_not_stack`)

### Requirement: Flag problems are reported together
Flag and config problems (file output with many manifests, a layout needing a directory, many manifests for a module directory, no directory name, `--print-features` without `features` layout, bad glob, bad rename) SHALL be collected and reported together; nothing SHALL be written when any fails. A `--rename` without `=` SHALL be an error naming the rule and `FROM=TO`.

#### Scenario: Together
- **WHEN** several bad flags are given
- **THEN** all problems are printed (crates/sofi-cli/tests/cli.rs `bad_flags_are_reported_together`, `bad_glob_and_bad_rename_pattern_arrive_together`, `print_features_needs_the_features_layout`)

### Requirement: Layouts
`--layout file` SHALL write a file per manifest (`-o` a `.rs` file, or a directory with files named after the package); `modules` and `features` SHALL write `-o` as a module directory (`mod.rs` plus a file per element) for exactly one manifest. With `--print-features` the `[features]` table SHALL go to stdout.

#### Scenario: Print features
- **WHEN** `--layout features --print-features` runs
- **THEN** the table is on stdout (crates/sofi-cli/tests/cli.rs `print_features_prints_the_table_on_stdout`)

### Requirement: sofi.toml
With no manifests, `gen` SHALL run every `[[gen]]` of the config file. Keys SHALL be `manifests` (required, non-empty), `output` (required), `types`, `backend`, `layout`, `only`, `except`, `rename` (list of `"from=to"`, first match wins). Unknown keys SHALL be an error naming key and file. Paths SHALL be relative to the config file's directory. Entry problems SHALL be named `sofi.toml [[gen]] #N: ...`.

#### Scenario: Keys mirror flags
- **WHEN** a `[[gen]]` uses the keys above
- **THEN** it produces the same output as the flags (crates/sofi-cli/tests/cli.rs `config_keys_mirror_the_flags`, `gen_without_manifests_runs_every_config_entry`)

#### Scenario: Unknown key and entry problems
- **WHEN** a key is unknown, or an entry is invalid
- **THEN** the message names the key and file, or the entry (crates/sofi-cli/tests/cli.rs `unknown_config_key_names_key_and_file`, `config_problems_name_their_entry`)

### Requirement: Output and JSON lines
Diagnostics and drift SHALL go to stderr (`diff` and `lint` results to stdout). `--format json` SHALL print one object per line. Text warnings SHALL be one line each unless `--quiet`. Under `--check`, each file to be written or removed SHALL be listed with the first 40 lines of its unified diff. Control characters SHALL be dropped from text output.

#### Scenario: JSON line kinds
- **WHEN** `--format json` is given
- **THEN** lines are `{"kind":"write","path","diff"}`, `{"kind":"remove","path"}`, `{"kind":"keep","path"}`, `{"kind":"warn","manifest","diagnostic":{..}}`, `{"kind":"error","message"}`; `diff` prints `{"kind":"change","impact":"breaking"|"additive","tag","change"}` and `lint` prints `{"kind":"finding","file","line","tag","message"}`, so every JSON line carries a `kind` (crates/sofi-cli/src/report.rs `Line`)

#### Scenario: Text warning form
- **WHEN** a diagnostic is printed as text
- **THEN** the line is `sofi: warning: <manifest>: <text>` (crates/sofi-cli/src/report.rs)

#### Scenario: Check as JSON
- **WHEN** `gen --check --format json` finds drift
- **THEN** each effect is one JSON line (crates/sofi-cli/tests/cli.rs `check_json_lines_are_the_effects`, `json_errors_are_one_object_each`)

#### Scenario: Warnings
- **WHEN** a diagnostic occurs
- **THEN** one stderr line per diagnostic, none with `--quiet` (crates/sofi-cli/tests/cli.rs `warnings_one_line_each_unless_quiet`)

### Requirement: Hand-written files are kept
`gen` SHALL keep `.rs` files in a module directory that sofi did not generate and warn `not generated by sofi, kept`.

#### Scenario: Kept
- **WHEN** a foreign `.rs` file sits in the output directory
- **THEN** it remains (crates/sofi-cli/tests/cli.rs `split_keeps_files_sofi_did_not_generate`)

### Requirement: --watch
With `--watch`, `gen` SHALL rerun after the first run whenever the mtime of an input (config, manifests, package.json, files read) changes, polling every 500 ms, until interrupted.

#### Scenario: Inputs
- **WHEN** `--watch` is given
- **THEN** the inputs are the config file, manifests, sibling package.json and the `Effect::Input`s of each job, from the same run that generated (crates/sofi-cli/src/main.rs `run_job`). Each rerun prints a `regenerated` line first (crates/sofi-cli/src/report.rs `watch_says_when_it_generates_again`)

### Requirement: Editor data
`--vscode-data` SHALL write VS Code `html.customData` JSON and `--css-data` `css.customData` JSON for the elements under their renamed tags.

#### Scenario: Custom data
- **WHEN** `--vscode-data` is given with `--rename`
- **THEN** the data uses the renamed tags (crates/sofi-cli/tests/cli.rs `editor_custom_data_for_vscode`, `editor_custom_data_uses_renamed_tags`)

### Requirement: diff
`sofi diff OLD NEW [--types DIR] [--only] [--except] [--format text|json]` SHALL print each change as `breaking <tag> <what>` or `additive <tag> <what>` and exit 1 when any is breaking.

#### Scenario: Classified
- **WHEN** two manifests differ
- **THEN** changes are classified (crates/sofi-cli/tests/cli.rs `diff_classifies_changes_and_fails_on_breaking`)

### Requirement: lint
`sofi lint --manifest FILE [--types DIR] [--rename FROM=TO] [--format text|json] FILES..` SHALL check custom elements in HTML files and maud `html!` blocks of `.rs` files and print findings (`{"kind":"finding","file","line","tag","message"}` in JSON). `--rename` without `=` SHALL be an error.

#### Scenario: Findings
- **WHEN** a file uses an unknown attribute
- **THEN** a finding is printed and exit is 1 (crates/sofi-cli/tests/cli.rs `lint_prints_findings_and_fails`, `lint_rejects_a_rename_without_to`)

### Requirement: init
`sofi init [--backend B]` SHALL write `sofi.toml` with a `[[gen]]` per package in `node_modules` (scoped ones included, sorted) that has a custom-elements.json (package.json `customElements` or the default name), `output = "src/elements/<module>.rs"`. It SHALL refuse to overwrite an existing `sofi.toml` and fail when no manifest is found.

#### Scenario: Once per package
- **WHEN** `init` runs twice
- **THEN** the second fails because the file exists (crates/sofi-cli/tests/cli.rs `init_writes_an_entry_per_package_once`)
