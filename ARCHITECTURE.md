# Sofi architecture

Sofi turns a package's custom elements into typed Maud bindings and a browser bundle.
For local Rust components the application can use the template macros directly.

## Crate boundaries

| Crate | Responsibility |
| --- | --- |
| `sofi-types` | Shared values and validation, including package names, ordered exports, integrity and lockfile entries. The base crate uses `core` and `alloc`. |
| `sofi-core` | Pure configuration, package resolution and update decisions. Callers pass data and receive values or typed errors. |
| `sofi-cli` | Argument parsing, registry requests, cache and file operations, progress and diagnostics. |
| `sofi-codegen` | Emits one Maud module in memory, including rendering implementations and the template schema. |
| `sofi-macros` | Lowers templates, component props, slots and HTMX attributes to Rust checked by the compiler. |
| `sofi` | Runtime API and optional build support: reads packages, resolves declarations, selects elements, bundles assets and publishes outputs. |

`sofi-core` and `sofi-codegen` never open files, read the environment or clock, or access the network.
The [architecture tests](tests/architecture.rs) enforce these boundaries. File staging and
change tracking live in `sofi/src/files`; process access belongs to the build host.

## Package lifecycle

`init` creates `sofi.toml`; `add` and `remove` edit its dependencies. The sibling
`sofi.lock` records exact versions and integrity hashes. `update --dry-run` previews
changes, `update` applies them, and `fetch` populates the cache. `why` follows
registry metadata without downloading archives. `build` consumes the configuration
and pins to produce bindings and browser assets.

The CLI validates registry URLs with `http::Uri` and verifies TLS using the OS
certificate store and the Graviola provider. Archive integrity is checked before
installation. Only the CLI talks to the registry. When online, the Cargo host
can request missing pins with `sofi --quiet fetch --config <sofi.toml>`.

## From package to page

1. Read `package.json` in declaration order. Resolve `custom-elements.json` and
   TypeScript declarations; `HTMLElementTagNameMap` can supply elements when
   a package ships only declarations. Preserve the order of conditional exports.
2. Resolve properties, slots and events. Allocate names before usage filtering so
   scanning a smaller set of Rust and HTML sources cannot rename a selected builder.
   Include transitive JavaScript dependencies even if their Rust bindings are omitted.
3. Generate one Rust module with the typed schema. The macros check tags and
   attributes at expansion time. Rust checks the resulting setter arguments.
   Maud 0.27 uses `Render`; 0.28 uses `ToHtml` and `Output`.
4. Bundle reachable ES modules with Oxc. The CLI enables `minify-css`; embedded
   builds opt into Lightning CSS with that feature. Hash and budget the final
   bytes, then emit asset helpers. No Node.js process is required.
5. Cargo owns `OUT_DIR`. The build script tracks inputs and reuses matching
   outputs. The CLI-backed build invokes `sofi build --workspace <root>
   --out-dir <out> --emit-cargo-rerun` with `--axum` for the asset router.

## Build hosts and runtime

The CLI and in-process generators use Graviola. x86_64 hosts need AES, SSSE3,
AVX, AVX2, ADX, BMI2 and PCLMULQDQ; aarch64 hosts need AES, SHA2, PMULL and NEON.
Applications using only the Maud macros, HTMX and SSE do not link Graviola and
do not inherit these build-host requirements. Check the normal and build edges
of each product separately: the workspace lockfile also covers test consumers.
