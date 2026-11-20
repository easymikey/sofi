# Use a library from a private registry

Goal: add a scoped package from a private npm registry that needs a token.

covers: `sofi add --registry`, `.npmrc`, `sofi fetch`

## Before you start

You know the registry URL and have a token for it. sofi reads registries and tokens only from `.npmrc`: the project's, then the one in your home directory. It never writes or asks for a token.

## Steps

1. Add the library and route its scope to the registry:

   ```sh
   sofi add @acme/ui-kit --registry https://npm.acme.dev/
   ```

   `--registry` appends `@acme:registry=https://npm.acme.dev/` to the `.npmrc` next to `sofi.toml`. `sofi init @acme/ui-kit --registry https://npm.acme.dev/` does the same.

2. Add the token line to `.npmrc`, with the token in an environment variable:

   ```sh
   echo '//npm.acme.dev/:_authToken=${NPM_TOKEN}' >> .npmrc
   ```

   sofi replaces `${NPM_TOKEN}` with the variable's value. When the token is missing, the error names the line to add.

   As in npm, `${NAME}` in a project `.npmrc` is expanded from the environment for any `NAME`, so a project file can name any variable as the token for its own registry. Do not run `sofi fetch`, `add`, `update` or `audit` on an untrusted branch with secrets in the environment.

3. Set `NPM_TOKEN` in the environment and run the command again if step 1 failed for lack of a token.

4. On a fresh checkout or in CI, fetch the pinned packages into the cache before `sofi gen`:

   ```sh
   sofi fetch
   ```

## Check

`sofi.toml` has an `"@acme/ui-kit"` entry under `[dependencies]` and its packages under `[pins]`, and `sofi gen` writes the code without touching the network.
