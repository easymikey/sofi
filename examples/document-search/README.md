# Document search

Search six fictional documents by title, collection or file format. Try `bird`,
`wildlife` or `csv`, then clear the field to see everything again.

## Run

From this directory, use the Sofi CLI to fetch and verify the htmx version
pinned in `sofi.lock`. The browser only requests local assets.

```sh
sofi fetch
cargo run --locked
```

Open <http://127.0.0.1:3000/>. On subsequent runs, run `cargo run --locked`.
Run `cargo test --locked` to check the search rules.

## How it works

- Axum serves `GET /?q=bird` as a complete page. The form works without JavaScript.
- After 250 ms of idle typing, htmx requests `GET /results?q=bird` and replaces
  only the results. Both routes use the same Rust search and Maud table.
- In `src/main.rs`, `DocumentTableProps` derives `sofi::Props`. The
  `#[sofi::component]` table destructures `DocumentTableProps` to accept a borrowed
  `rows` slice, a `title` (“All documents” or “Search results”) and an
  `empty-message` for zero matches. Sofi checks all three at the `document-table`
  call site. Maud escapes text and attributes.
- `build.rs` generates bindings from `ui/custom-elements.json`. The table passes
  a `FileBadgeFormat` to `file-badge` via `slay::html!`. The native Web
  Component in `ui/file-badge.js` styles the server-rendered format label in an
  open shadow root. Without JavaScript the label remains readable.
