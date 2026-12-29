# Lazy Maud 0.28 fragments

Run `cargo run --locked` here to print a page and an SSE frame from the same
typed `x-button` fragment. `cargo test --locked` checks deferred rendering and
escaping. The component manifest and JavaScript live in `kit/`.

Use the dependency name `maud` for Maud's macros. Disable Sofi's default
features and enable `maud-0-28` on **both** Sofi dependencies. The build
dependency also needs `maud` for generation and `build` for bundling.
`build.rs` generates the matching bindings in process. To generate the same
bindings with the installed CLI, run `sofi build --offline --out-dir target/ui`
from this directory. The CLI detects Maud 0.28 from the project.

`maud-0-28` includes HTMX validation. `sofi::slay!(pub)` enables strict mode
automatically; add `use slay::*;` to check both `html!` and `html_lazy!`. The legacy
Cargo features `htmx` and `maud-macro` also pull in Maud 0.27. If both version
features are enabled, including by `--all-features`, Sofi uses the 0.27 API.
