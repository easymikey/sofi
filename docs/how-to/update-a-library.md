# Update a library and see what changed

Goal: move a registry library to a newer version and see which changes break your code.

covers: `sofi update`, `sofi diff`, `sofi gen --check`

## Before you start

The library is a registry dependency in `sofi.toml`. `sofi update` stays within the entry's range (`^1.2.0` allows every `1.x` from `1.2.0`) and never rewrites it. To leave the range, run `sofi add @acme/ui-kit@^2`.

## Steps

1. Update the pins:

   ```sh
   sofi update @acme/ui-kit
   ```

   Without a name, every pin moves. For each pin that moved, sofi prints `~ name old -> new`, then the element changes of the libraries that moved, as `sofi diff` prints them. Each change is marked `major` or `minor`.

2. Regenerate the code:

   ```sh
   sofi gen
   ```

3. Build your crate. A breaking change, such as a removed attribute or a renamed enum variant, shows up as a compile error where your code uses it.

To compare two manifests without updating, for example a folder library before and after a rebuild, pass both to `sofi diff`:

```sh
sofi diff old/custom-elements.json new/custom-elements.json
```

It exits 1 when a change is major. Removing a writable component property setter is major, and adding one is minor. Changing a mounted getter between `T` and `Option<T>` is major in either direction.

## Check

`sofi update` prints `everything is current` when no pin can move, and `sofi gen --check` exits 0.
