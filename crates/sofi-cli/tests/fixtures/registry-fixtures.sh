#!/bin/sh
# Rebuilds crates/sofi-cli/tests/fixtures/registry: the tarballs and packuments the
# test registry (tests/support.rs) serves. `{registry}` in a tarball URL
# is replaced by the server's address. Needs jq, openssl, tar, gzip.
set -eu
root=$(cd "$(dirname "$0")/../../../.." && pwd)
out=$root/crates/sofi-cli/tests/fixtures/registry
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
rm -rf "$out"
mkdir -p "$out"
export COPYFILE_DISABLE=1

# release NAME VERSION DEPENDENCIES-JSON: a tarball, and a line for NAME's packument.
release() {
  name=$1 version=$2 deps=$3
  key=$(printf '%s' "$name" | tr / _)
  base=${name##*/}
  pkg=$tmp/$key-$version/package
  mkdir -p "$pkg" "$out/tarballs/$name"
  case $name in
    @acme/ui-kit)
      jq --arg n "$name" --arg v "$version" --argjson d "$deps" \
        '.name = $n | .version = $v | .dependencies = $d | del(.private, .devDependencies)' \
        "$root/tests/fixtures/ui-kit/package.json" >"$pkg/package.json"
      cp -R "$root/tests/fixtures/ui-kit/dist" "$pkg/dist"
      # The declarations import the library by its own name.
      find "$pkg/dist" -type f -exec sed -i.bak "s|@sofi-fixtures/ui-kit|$name|g" {} +
      find "$pkg/dist" -name '*.bak' -delete
      ;;
    @types/*)
      # Declarations only: no JavaScript for a browser to load.
      jq -n --arg n "$name" --arg v "$version" --argjson d "$deps" \
        '{name: $n, version: $v, types: "index.d.ts", dependencies: $d}' >"$pkg/package.json"
      echo 'export declare const tiny: number;' >"$pkg/index.d.ts"
      ;;
    *)
      jq -n --arg n "$name" --arg v "$version" --argjson d "$deps" \
        '{name: $n, version: $v, main: "index.js", dependencies: $d}' >"$pkg/package.json"
      echo 'export {};' >"$pkg/index.js"
      ;;
  esac
  find "$pkg" -exec touch -t 200001010000 {} +
  tgz=$out/tarballs/$name/$base-$version.tgz
  tar -C "$tmp/$key-$version" --uid 0 --gid 0 -cf - package | gzip -n -9 >"$tgz"
  integrity=sha512-$(openssl dgst -sha512 -binary "$tgz" | base64 | tr -d '\n')
  jq -nc --arg n "$name" --arg v "$version" --argjson d "$deps" --arg i "$integrity" \
    --arg t "{registry}/tarballs/$name/$base-$version.tgz" \
    '{($v): {name: $n, version: $v, dependencies: $d, dist: {tarball: $t, integrity: $i}}}' \
    >>"$tmp/$key.versions"
}

# packument NAME LATEST: NAME's packument from its releases.
packument() {
  key=$(printf '%s' "$1" | tr / _)
  mkdir -p "$out/packuments/$(dirname "$1")"
  jq -s --arg n "$1" --arg l "$2" '{name: $n, "dist-tags": {latest: $l}, versions: add}' \
    "$tmp/$key.versions" >"$out/packuments/$1.json"
}

release lit 2.8.0 '{}'
release lit 3.0.0 '{}'
release lit 3.1.0 '{}'
release lit 3.3.1 '{}'
# A legacy alias must not hide the usable 3.0.0 release during fetch.
printf '%s\n' '{"v3.0.0":{"dist":{"tarball":"{registry}/unused","shasum":"0000000000000000000000000000000000000000"}}}' >>"$tmp/lit.versions"
packument lit 3.3.1

# 2.0.0 is not the latest tag: `>=1` must keep 1.2.0.
release @acme/icons 1.0.0 '{}'
release @acme/icons 1.2.0 '{}'
release @acme/icons 2.0.0 '{}'
packument @acme/icons 1.2.0

release @acme/ui-kit 1.0.0 '{"@acme/icons": "^1.0.0", "lit": "^3.0.0"}'
release @acme/ui-kit 1.1.0 '{"@acme/icons": "^1.0.0", "lit": "^3.1.0"}'
packument @acme/ui-kit 1.1.0

release @acme/legacy 1.0.0 '{"lit": "^2.0.0"}'
packument @acme/legacy 1.0.0

release @types/acme-tiny 1.0.0 '{}'
packument @types/acme-tiny 1.0.0
