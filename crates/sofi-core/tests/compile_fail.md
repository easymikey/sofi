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

A deprecated element, attribute or name warns where the user's code uses it and
nowhere in the generated code, which uses them all itself: with `deprecated`
denied, the module compiles and a use of a field that is not deprecated is clean.

```rust
mod generated {
    #![deny(deprecated)]
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/deprecated.rs"));
}
#[deny(deprecated)]
let _ = generated::XNew::new().variant(generated::XNewVariant::A);
```

The setter of a deprecated attribute is the use that warns.

```compile_fail
mod generated {
    #![deny(deprecated)]
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/generated/deprecated.rs"));
}
#[deny(deprecated)]
let _ = generated::XNew::new().tone(generated::XNewTone::A);
```
