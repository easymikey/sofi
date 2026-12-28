# Building through Cargo without the embedded generator

Build the CLI from the same repository checkout as the `sofi` library. From the repository root, run:

```sh
cargo build --locked -p sofi-cli
export SOFI_BIN="${CARGO_TARGET_DIR:-$PWD/target}/debug/sofi"
cd examples/cli-build
cargo run --offline --locked
cargo tree --offline --locked --edges normal,build
```

If you changed the target directory, set `SOFI_BIN` to an absolute path. The program prints the `head` markup and a typed notice without starting a server. The build includes the local component set from the starter project. No npm registry or Node.js is required. Only Sofi's standard-library adapter remains in the application's dependency graph; HTML generation does not require Maud or Axum.

For an Axum 0.8 application, replace `sync_out_dir` with `sync_out_dir_axum` in `build.rs`, add Axum to the application dependencies, and mount `ui::assets_router()`. Leave the build dependency unchanged.
