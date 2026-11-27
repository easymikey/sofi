# Load a library through its own bundle

Goal: register custom elements with the library’s published JavaScript bundle.

covers: `sofi gen --loader bundle`, `sofi vendor`, `sofi::Loader::Bundle`

## Generate the bindings

Set `loader = "bundle"` on the library’s dependency entry and run `sofi gen`. Bundle mode generates the element bindings and omits the import map and script helpers. The default loader is `import-map`.

For a manifest passed directly to the CLI, use `sofi gen --manifest custom-elements.json --loader bundle -o src/elements.rs`. In a build script, call `.loader(sofi::Loader::Bundle)` on the elements generator.

## Serve a standalone minified bundle

If the library ships a standalone `.min.js` file that registers its elements, set `bundle` to its path inside the package. For a local package named `@acme/ui`, add the entry to your application’s `sofi.toml`.

```toml
[dependencies]
"@acme/ui" = { path = "../ui", output = "src/elements.rs", loader = "bundle", bundle = "dist/ui.min.js" }
```

Run `sofi vendor static/vendor`. For version `1.2.3` of this package, serve the `static` directory at the site root and load the file once in the page head. For an ES module, use this tag.

```html
<script type="module" src="/vendor/@acme/ui@1.2.3/dist/ui.min.js"></script>
```

By default, sofi copies only the selected JavaScript file for this library. If the package ships its source map, add `assets = ["dist/ui.min.js.map"]` to the same entry and run `sofi vendor static/vendor` again. Check that `ui.min.js.map` sits beside the bundle. Sofi copies both files unchanged.

When dropping the map or switching from a full package copy, use a fresh destination or move any unexpected files out of the versioned package directory.

## Serve an autoloader with its supporting files

For a loader that imports other files, set `loader = "bundle"` and omit the `bundle` key. Run `sofi vendor static/vendor` and load the autoloader from the versioned package directory. Web Awesome ships its module loader at `dist-cdn/webawesome.loader.js`. Serve stylesheets as `text/css`.

Render an element on the page and check that the browser upgrades it. In the network panel, verify that the browser fetched the bundle or autoloader once.

## A page script that has no elements

htmx or Alpine have no `customElements` manifest, so there is nothing to generate. Run `sofi add htmx.org`: the entry is written as `"htmx.org" = "^2.0.0"` and pinned, and `sofi gen` skips it. Run `sofi vendor static/vendor` and point a script at the copy, for example `<script src="/vendor/htmx.org@2.0.4/dist/htmx.min.js"></script>`; the path is the one `sofi vendor` printed.
