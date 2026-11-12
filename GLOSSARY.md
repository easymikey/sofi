# Glossary
- dependency: an entry of `[dependencies]` in `sofi.toml`, keyed by the npm package name, that generates one library's elements.
- registry dependency: a dependency whose library is a package of an npm registry (`version = "^1.2.0"`), read from the cache at its pin.
- pin: an entry of `[pins]` in `sofi.toml`: the exact version and tarball integrity of one package of the resolved tree. Written by `sofi add`.
- path dependency: a dependency whose library is a directory on disk (`path = "../ui"`), read through its package.json.
