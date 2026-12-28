# Document search

Search six fictional documents by title, collection or file format. Try `bird`,
`wildlife` or `csv`, then clear the field to see everything again.

## Run

From this directory in a Sofi checkout, use Rust 1.100, `curl` and `shasum`.
Fetch and verify htmx once. The browser only requests local assets; no Node.js
or JavaScript build step is needed.

```sh
curl -fsSL https://cdn.jsdelivr.net/npm/htmx.org@2.0.11/dist/htmx.min.js -o ui/htmx.min.js &&
echo 'd6fdc75f204e6bdefa99b69bf1e6d4ac69b8a364f77929f45c13476b4000f717  ui/htmx.min.js' | shasum -a 256 -c - &&
cargo run --locked
```

Open <http://127.0.0.1:3000/>. On subsequent runs, just use `cargo run --locked`.
Run `cargo test --locked` to check the search rules without downloading htmx.

## How it works

- Axum serves `GET /?q=bird` as a complete page. The form works without JavaScript.
- After 250 ms of idle typing, htmx requests `GET /results?q=bird` and replaces
  only the results. Both routes use the same Rust search and Maud table.
- In `src/main.rs`, `DocumentTableProps` derives `sofi::Props`. The
  `#[sofi::component(props)]` table accepts a borrowed `rows` slice, a `title`
  (“All documents” or “Search results”) and an `empty-message` for zero matches.
  Sofi checks all three at the `kit-document-table` call site. Maud escapes text
  and attributes.
- `build.rs` generates bindings from `ui/custom-elements.json`. The table passes
  a `FileBadgeFormat` to `file-badge` via `ui::prelude::html!`. The native Web
  Component in `ui/file-badge.js` styles the server-rendered format label in an
  open shadow root. Without JavaScript the label remains readable.
