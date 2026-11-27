# From a web components library to maud markup

Goal: render a web component from a maud page that loads the library's JavaScript from your own server.

covers: `sofi init`, `sofi gen`, `sofi vendor`, the generated `import_map_markup()` and `script_tags_markup()`

## Before you start

You need Rust 1.88 or newer and `sofi` (`cargo install sofi-cli`). The library here is `ui-kit`, a small Lit library in a folder next to the project: `tests/fixtures/ui-kit` of the sofi repository. Any library that ships a `custom-elements.json` works the same way.

## Steps

1. Create the project and add maud:

   ```sh
   cargo new shop
   cd shop
   cargo add maud@0.27
   ```

2. Run `sofi init` with the library folder and the maud backend:

   ```sh
   sofi init ../ui-kit --backend maud
   ```

   It adds the library to `sofi.toml`, pins the packages the library needs (`lit` and its dependencies) and fetches them into the cache. The code goes to `src/ui_kit.rs`, committed with the project. It prints a line per package it looks up, installs and fetches, then the pins and three hints; the end of the output is:

   ```text
   [pins]: 6 fetched, 0 already cached
   + @lit-labs/ssr-dom-shim 1.6.0
   + @lit/reactive-element 2.1.2
   + @types/trusted-types 2.0.7
   + lit 3.3.1
   + lit-element 4.2.2
   + lit-html 3.3.3
   + @sofi-fixtures/ui-kit (path ../ui-kit)
   Run `sofi gen` to write src/ui_kit.rs.
   Put `import_map_markup()` in the page head, before the module scripts.
   Run `sofi vendor <dir>` to copy the scripts it names where the server serves them.
   ```

3. Generate the code:

   ```sh
   sofi gen
   ```

   It warns `⚠ in ../ui-kit/dist/custom-elements.json, <ui-card> header typed Unknown` and writes the file anyway. `src/ui_kit.rs` now holds a struct per element (`UiButton`, `UiCard`, ...), an enum per literal union (`Variant`), the `Tag` enum and the import map helpers.

4. Copy the JavaScript and CSS of the library and its dependencies into the directory your server serves:

   ```sh
   sofi vendor static/vendor
   ```

   It prints one `wrote` line per file, then a summary per package, such as `lit@3.3.1: 78 files written to static/vendor`. Each package lands in `static/vendor/<name>@<version>/`. The generated import map points at `/vendor`, so serve `static/vendor` under that URL.

5. Replace `src/main.rs` with a page that loads the import map and the button's module, then renders a button:

   ```rust
   #[allow(dead_code)]
   mod ui_kit;

   use maud::{DOCTYPE, Markup, html};
   use ui_kit::{Tag, UiButton, Variant, import_map_markup, script_tags_markup};

   fn page() -> Markup {
       html! {
           (DOCTYPE)
           html {
               head {
                   (import_map_markup())
                   (script_tags_markup(&[Tag::UiButton]))
               }
               body {
                   (UiButton::new().variant(Variant::Danger).children(html! { "Delete" }))
               }
           }
       }
   }

   fn main() {
       println!("{}", page().into_string());
   }
   ```

   `#[allow(dead_code)]` keeps the elements the page does not use quiet.

   A library with a stylesheet, such as Web Awesome, adds `<link rel="stylesheet" href="/vendor/<package>@<version>/<path to the .css file>">` to the head, next to `import_map_markup()`.

6. Run it:

   ```sh
   cargo run
   ```

   The output ends with the module script and the element:

   ```html
   <script type="module">import "@sofi-fixtures/ui-kit/ui-button.js";</script></head><body><ui-button variant="danger">Delete</ui-button></body></html>
   ```

## Result

The page renders `ui-button` on the server, and the browser upgrades it with the Lit module from `/vendor`. A misspelled variant or attribute is now a compile error. `examples/lit` in the sofi repository serves such a page with two Lit elements, and `examples/lit-htmx` adds htmx. Next: [regenerate from build.rs](../how-to/regenerate-from-build-rs.md) instead of committing the file, or [update a library](../how-to/update-a-library.md).
