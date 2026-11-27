# Use a library through its own bundle

Goal: load a library with its prebuilt bundle or autoloader instead of sofi's import map.

covers: `sofi vendor`, `import_map_markup`, `script_tags_markup`

## Before you start

You have generated the library's module and run `sofi vendor`, which copies the package files, including a `dist-cdn/` folder, under the vendor directory. The library ships a loader that registers its elements itself; Web Awesome's is `dist-cdn/webawesome.loader.js`.

## Steps

1. In the page head, leave out both `import_map_markup()` and `script_tags_markup()`. `script_tags_markup` without the import map fails in the browser with `Failed to resolve module specifier`, and loading both sofi's scripts and the loader loads the library twice.
2. Add one module script that points at the vendored loader, for example `<script type="module" src="/vendor/@awesome.me/webawesome/dist-cdn/webawesome.loader.js"></script>`; the exact path is the one `sofi vendor` printed for the package.
3. Render the elements as before (`WaButton::new().children(html! { "Save" })`); only the script loading changed.
4. Serve the vendor directory with the right content types, in particular `text/css` for the library's stylesheets.

## Check

Open the page: the elements are upgraded, the browser console shows no `Failed to resolve module specifier`, and the network tab loads the library once.

## A page script that has no elements

htmx or Alpine have no `customElements` manifest, so there is nothing to generate. Run `sofi add htmx.org`: the entry is written as `"htmx.org" = "^2.0.0"` and pinned, and `sofi gen` skips it. Run `sofi vendor static/vendor` and point a script at the copy, for example `<script src="/vendor/htmx.org@2.0.4/dist/htmx.min.js"></script>`; the path is the one `sofi vendor` printed.
