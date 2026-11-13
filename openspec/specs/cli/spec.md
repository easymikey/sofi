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
- **THEN** it lists `--config PATH` (default `sofi.toml`), `--types DIR`, `--only GLOBS` and `--except GLOBS` (repeatable, comma-separated), `--rename FROM=TO` (repeatable, first match wins), `--check`, `--layout file|modules|features` (default `file`), `--print-features`, `--backend html|maud|dioxus|leptos` (default `html`), `--format text|json`, `-q/--quiet`, `--vscode-data PATH`, `--css-data PATH` (crates/sofi-cli/src/main.rs `struct Gen`)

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
With no manifests, `gen` SHALL run every `[dependencies]` entry of the config file, keyed by the library's npm package name. Keys SHALL be `path` (required: the library directory; its package.json `name` SHALL equal the key and its `customElements` names the manifest), `output` (required), `version` (an npm range, exclusive with `path`: a registry dependency), `types`, `backend`, `layout`, `only`, `except`, `rename` (list of `"from=to"`, first match wins). Unknown keys SHALL be an error naming key and file. Paths SHALL be relative to the config file's directory. Entry problems SHALL be named `sofi.toml [dependencies] "<name>": ...`. A registry dependency SHALL read its library from `<cache>/npm/<name>@<pinned version>`, the version of its `[pins]` entry (written only by sofi: exact `version` and `integrity` of every package of the tree), and SHALL be a problem when it has no pin, the pin does not satisfy the range, or the package is not in the cache; `gen` SHALL NOT use the network. `sofi fetch` SHALL download each pin missing from the cache from the registry `.npmrc` routes its name to and SHALL refuse a tarball that does not match the pin's integrity, installing nothing of it. Tarball URLs SHALL be `https`, or `http` for `127.0.0.1` and `localhost`.

`sofi add <name>[@range]` SHALL resolve the package with the range of every registry dependency of the config file through `.npmrc`, fetch the packages, write the entry `"<name>" = { version, backend, output }` (`^<picked version>` unless a range was given, `output` defaulting to `src/<module name>.rs`) and replace `[pins]` with every package of the tree, keeping the rest of the file as written, and create the file when missing. An existing entry SHALL change only where a flag or a range is given. `--registry URL` SHALL append `@scope:registry=URL` to the project `.npmrc` unless it has the line, SHALL write no token, and SHALL be an error for an unscoped name. It SHALL print `+ <name> <version>` or `~ <name> <old> -> <new>` for each pin that is new or changed, and a resolution error SHALL keep its `.npmrc` help line.

#### Scenario: Add
- **WHEN** `sofi add @acme/ui-kit` runs in an empty project
- **THEN** `sofi.toml` has the entry with `^<latest>` and the pins of the whole tree with integrity, the cache holds them, and `sofi gen` works (crates/sofi/tests/add.rs `adding_a_package_to_an_empty_project_pins_its_tree_and_generates`)

`sofi add <dir>` (an argument starting with `.`, `/` or `~`, or naming an existing directory beside the config file) SHALL write the path dependency `"<name>" = { path = "<dir as given>", backend, output }` with `name` from the directory's package.json, SHALL re-resolve every root so `[pins]` stays right (the registry ranges, and the `dependencies` and `peerDependencies` of the package.json of every path library, each asked by `<name>@<version> (path <dir>)`), SHALL fetch the pinned packages into the cache, SHALL NOT read the library's package-lock.json, and SHALL fail naming both askers when two roots ask incompatible ranges of one package; a path library's dependency without a pin or a cached package SHALL be a problem of `gen` that names it and says to run `sofi add` or `sofi fetch`; `sofi fetch` and `sofi vendor` without `--manifest` SHALL use the pins (assets also the path libraries), and SHALL print `+ <name> (path <dir>)`. A directory whose package.json is unreadable or has no `name` or no `customElements` SHALL be an error naming the file that writes nothing, and `--registry` with a directory SHALL be an error.

#### Scenario: Add a library directory
- **WHEN** `sofi add ../ui-kit` runs next to a library directory
- **THEN** the entry has `path` and `sofi gen` writes what the manifest generates (crates/sofi/tests/add.rs `adding_a_library_directory_pins_its_dependencies_without_a_lock_file`)

#### Scenario: A path library and a registry entry disagree
- **WHEN** a path library asks a range of a package that a registry entry's tree excludes
- **THEN** `sofi add` fails naming both askers (`a_registry_entry_and_a_path_library_asking_incompatible_ranges_conflict`)

#### Scenario: A path library's dependency is not pinned
- **WHEN** `sofi gen` runs and `[pins]` lacks a package the library depends on
- **THEN** the problem names the package and says to run `sofi add` (`a_library_dependency_without_a_pin_says_to_add_it`)

#### Scenario: Add a directory that is not a library
- **WHEN** the directory has no `customElements`, or `--registry` is given with it
- **THEN** it is an error that writes nothing (`a_directory_without_custom_elements_is_an_error_that_writes_nothing`, `registry_with_a_directory_is_an_error_that_writes_nothing`)

#### Scenario: Add keeps the file
- **WHEN** `sofi add` runs on a file with comments and a path dependency
- **THEN** they are unchanged (`adding_keeps_the_comments_and_the_other_entries_of_the_file`)

#### Scenario: Add with a registry
- **WHEN** `sofi add --registry URL @acme/ui-kit` runs where `.npmrc` does not route `@acme`
- **THEN** `.npmrc` gains exactly the scope line, once (`registry_adds_the_scope_line_to_the_npmrc_and_nothing_else`)

#### Scenario: Add again
- **WHEN** `sofi add` names an entry already in the file with another range
- **THEN** the range and the pins change, the other keys stay, and the output lists the changed pins (`adding_a_name_again_changes_its_range_and_pins_and_says_so`)

`sofi remove <name>` SHALL delete the `[dependencies]` entry, keeping the rest of the file, resolve the remaining roots with every current pin held, replace `[pins]` and print `- <name> <version>` for each pin dropped. It SHALL NOT delete the generated output file and SHALL print one line naming it. A name that is not an entry SHALL be an error listing the entries and SHALL write nothing.

#### Scenario: Remove
- **WHEN** `sofi remove @acme/ui-kit` runs in a project with the kit and the icons
- **THEN** the entry and the pins nothing needs are gone, the icons and the comments stay, and each dropped pin is printed (crates/sofi/tests/remove.rs `removing_a_package_drops_its_entry_and_unused_pins_and_keeps_the_comments`)

#### Scenario: Remove an unknown name
- **WHEN** `sofi remove` names a package that is not an entry
- **THEN** it fails listing the entries and writes nothing (`removing_an_unknown_name_lists_the_dependencies_and_writes_nothing`)

`sofi update [<name>...]` SHALL resolve again ignoring the current pins of the named packages and of their trees (all pins when none is named), within the ranges of `[dependencies]`, SHALL NOT rewrite a range, SHALL fetch the new packages and replace `[pins]`, SHALL print `~ <name> <old> -> <new>` per pin moved, and for each dependency whose own version moved the element changes between its old and new manifest in the text `sofi diff` prints. With no pin moving it SHALL print that everything is current and write nothing. A name in neither `[dependencies]` nor `[pins]` SHALL be an error that writes nothing.

#### Scenario: Update
- **WHEN** `sofi update` runs with the kit pinned at 1.0.0 under `^1.0.0`
- **THEN** the pin is 1.1.0, the range is unchanged, and the version line and the element changes are printed (crates/sofi/tests/update.rs `updating_moves_a_pin_within_its_range_and_says_what_changed`)

#### Scenario: Update within a range that excludes the newer version
- **WHEN** the range is `~1.0.0`
- **THEN** nothing changes and it says everything is current (`updating_within_a_range_that_excludes_the_newer_version_changes_nothing`)

#### Scenario: Update one name
- **WHEN** `sofi update @acme/icons` runs
- **THEN** only the icons and their tree move (`updating_one_name_leaves_the_other_pins_alone`)

#### Scenario: Update an unknown name
- **WHEN** `sofi update` names a package in neither table
- **THEN** it is an error that writes nothing (`updating_an_unknown_name_is_an_error_that_writes_nothing`)

#### Scenario: Keys mirror flags
- **WHEN** a `[dependencies]` entry uses the keys above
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

### Requirement: no watch mode
`gen` SHALL NOT accept `--watch`; clap rejects it as an unknown argument with exit code 2.

#### Scenario: Unknown flag
- **WHEN** `sofi gen --watch` runs
- **THEN** it exits 2 and stderr names `--watch` (crates/sofi/tests/cli.rs `watch_is_an_unknown_argument`)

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
`sofi init [SPEC] [--backend B] [--output PATH] [--registry URL] [--build-rs|--commit] [--config PATH]` SHALL ask, through clacky, what to add (a registry package or a library folder), its name or path, the backend, the output path and whether `build.rs` regenerates the code or the generated file is committed, then run `sofi add` with the answers, print its lines and a hint naming `importmap()` (maud: `importmap_markup()`). A flag or `SPEC` answers its question. When the registry does not know a package of an unrouted scope it SHALL ask for the registry URL of the scope, which `sofi add` writes to `.npmrc`; a missing token SHALL print the `.npmrc` line with `${NPM_TOKEN}` and stop, and a token is never asked for or stored. A folder that is no library SHALL be refused under the prompt, which stays open. `--build-rs` SHALL write `build.rs` when there is none, else print the lines to add. An existing `sofi.toml` SHALL be added to. Esc or Ctrl-C SHALL end init with nothing written. When stdin is not a terminal no question SHALL be asked: unanswered questions take their defaults, and a missing `SPEC` is an error (exit 2).

#### Scenario: Questions
- **WHEN** init asks for a package, a backend, an output and a use
- **THEN** the answers are those of the person, the output defaulting to `src/<name>.rs` (crates/sofi/src/bin/sofi/init.rs `a_registry_package_is_asked_for_by_name_then_backend_output_and_use`, `a_folder_that_is_no_library_is_refused_and_asked_again`, `an_unknown_scope_asks_for_its_registry_and_writes_nothing_yet`, `ctrl_c_ends_the_questions_and_writes_nothing`)

#### Scenario: No terminal
- **WHEN** init runs with every flag and stdin is not a terminal
- **THEN** it writes what `sofi add` writes (crates/sofi/tests/init.rs `init_with_every_flag_and_no_terminal_does_what_sofi_add_does`, `init_without_a_package_and_without_a_terminal_says_what_to_run`)
