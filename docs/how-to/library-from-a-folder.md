# Use your own library from a folder

Goal: generate code for a web components library you build next to the Rust project.

covers: `sofi add <dir>`, path dependencies, `sofi vendor`

## Before you start

The library folder has a `package.json` and a built `custom-elements.json` (for example from `@custom-elements-manifest/analyzer`). sofi reads the manifest and the JavaScript the library already built; it does not build the library.

## Steps

1. Add the folder as a path dependency:

   ```sh
   sofi add ../ui-kit
   ```

   A spec that starts with `.`, `/` or `~`, or names an existing folder next to `sofi.toml`, is a folder. sofi writes `path = "../ui-kit"` to `sofi.toml`, resolves the library's `dependencies` and `peerDependencies` from the registry, pins them and fetches them. It never reads the library's lock file.

2. Generate the code:

   ```sh
   sofi gen
   ```

3. Copy the library's built files and its dependencies where the server serves them:

   ```sh
   sofi vendor static/vendor
   ```

4. After you rebuild the library, run `sofi gen` and `sofi vendor static/vendor` again. `sofi vendor` leaves files that are already up to date alone.

## Check

`sofi gen --check` exits 0 when the generated code matches the library's current manifest, and 1 with a diff when it does not.
