Generated code must not offer what it promises to withhold.

An element that is only a dependency of the selection (`--only sl-dialog` pulls
in `sl-icon`) gets a `Tag` variant but no struct.

```compile_fail,E0433
mod generated {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/scripts_dialog.rs"));
}
let _ = generated::SlIcon::new();
```

The same path with the struct that is kept compiles, so a broken path cannot
make the block above pass; inside the generated module the `__sofi_globals!`
call of the last block compiles, so only its scope makes that block fail.

```rust
mod generated {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/scripts_dialog.rs"));
    struct Nothing;
    __sofi_globals!(Nothing; text: ; flag: ; pairs: );
}
let _ = generated::SlDialog::new();
let _ = generated::Tag::SlIcon;
```

Internal helpers named `__sofi_*` cannot be used outside the generated file.

```compile_fail
mod generated {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/scripts_dialog.rs"));
}
mod user {
    struct Nothing;
    __sofi_globals!(Nothing; text: ; flag: ; pairs: );
}
```
