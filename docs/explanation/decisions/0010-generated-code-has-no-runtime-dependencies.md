# 0010: Generated code has no runtime dependencies

- Status: accepted
- Date: 2026-11-12

## Context

The generated module escapes attribute values, writes JSON for `IMPORT_MAP` and prints numbers the way JavaScript's `String(n)` does. Crates do those jobs, and the generator itself uses `serde_json` for the same formatting. A dependency review asked whether the generated code should use them too.

## Options

- Generated code calls `serde_json` and an escaping crate: shorter output, but every user adds those crates to `[dependencies]` and keeps their versions in step with sofi's output.
- Generated code carries its own `write_escaped`, `write_json_str` and `js_number`: a few dozen lines repeated in every output file, owned by sofi's tests.

## Decision

Generated code depends on nothing beyond the chosen UI crate (`maud`, `leptos` or `dioxus`) and `core`. The helpers stay in the output. A build.rs user's `cargo tree -e normal` shows one line, their own crate; sofi appears only under `build`.

## Consequences

The output is a self-contained file a user can commit and read without sofi installed. A bug in a helper reaches users only through regeneration, so the helpers' JavaScript edge cases (`1e21` prints `1e+21`, `-0.0` prints `0`) belong in sofi's tests. The generator may use any crate; only the text it emits is constrained.
