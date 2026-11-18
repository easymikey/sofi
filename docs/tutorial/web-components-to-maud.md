# From a web components library to maud markup

Goal: render a web component from a maud page that loads the library's JavaScript from your own server.

covers: `sofi init`, `sofi gen`, `sofi vendor`, the generated `importmap_markup()` and `script_markup()`

## Before you start

You need Rust 1.88 or newer and `sofi` (`cargo install sofi`). The library here is `ui-kit`, a small Lit library in a folder next to the project: `tests/fixtures/ui-kit` of the sofi repository. Any library that ships a `custom-elements.json` works the same way.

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

   It asks where to put the code (`src/ui_kit.rs`) and how the project uses it (commit the generated file). Then it adds the library to `sofi.toml`, pins the packages the library needs (`lit` and its dependencies) and fetches them into the cache. The last line says where the import map goes:

   ```text
   + @sofi-fixtures/ui-kit (path ../ui-kit)
   Put `importmap_markup()` in the page head, before the module scripts.
   ```

3. Generate the code:

   ```sh
   sofi gen
   ```

   `src/ui_kit.rs` now holds a struct per element (`UiButton`, `UiCard`, ...), an enum per literal union (`Variant`), the `Tag` enum and the import map helpers.

4. Copy the JavaScript and CSS of the library and its dependencies into the directory your server serves:

   ```sh
   sofi vendor static/vendor
   ```

   Each package lands in `static/vendor/<name>@<version>/`. The generated import map points at `/vendor`, so serve `static/vendor` under that URL.

5. Replace `src/main.rs` with a page that loads the import map and the button's module, then renders a button:

   ```rust
   #[allow(dead_code)]
   mod ui_kit;

   use maud::{DOCTYPE, Markup, html};
   use ui_kit::{Tag, UiButton, Variant, importmap_markup, script_markup};

   fn page() -> Markup {
       html! {
           (DOCTYPE)
           html {
               head {
                   (importmap_markup())
                   (script_markup(&[Tag::UiButton]))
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

   A library with a stylesheet, such as Web Awesome, adds `<link rel="stylesheet" href="/vendor/<package>@<version>/<path to the .css file>">` to the head, next to `importmap_markup()`.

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
