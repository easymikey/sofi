#!/bin/sh
# End to end: a library on a private npm registry behind a token. Starts
# Verdaccio in Docker (no uplinks), publishes the fixture library and its
# dependencies from crates/sofi-cli/tests/fixtures/registry, then runs the built
# `sofi` (add, gen, vendor) against it and `cargo check`s the generated file.
# Needs docker, curl, jq, base64, cargo. Under Colima, DOCKER_HOST defaults to
# its socket.
set -eu
umask 077
root=$(cd "$(dirname "$0")/.." && pwd)
registry_fixtures=$root/crates/sofi-cli/tests/fixtures/registry
image=verdaccio/verdaccio@sha256:82f4decaf1c9eff885bf7a1227335f78581ff715288d5f38898e67e28b3bfbdd

if [ -z "${DOCKER_HOST:-}" ] && [ -S "$HOME/.colima/default/docker.sock" ]; then
  export DOCKER_HOST=unix://$HOME/.colima/default/docker.sock
fi
if ! docker info >/dev/null 2>&1; then
  echo "e2e-registry: docker is not reachable; under Colima run: colima start" >&2
  exit 2
fi

tmp=$(mktemp -d)
container=sofi-e2e-$$
cleanup() {
  docker rm -f "$container" >/dev/null 2>&1 || true
  rm -rf "$tmp"
}
trap cleanup EXIT INT TERM

# Auth for @acme/*; no uplinks, so nothing reaches npmjs.
cat >"$tmp/config.yaml" <<'EOF'
storage: /verdaccio/storage
auth:
  htpasswd:
    file: /verdaccio/storage/htpasswd
    max_users: 100
uplinks: {}
packages:
  '@acme/*':
    access: $authenticated
    publish: $authenticated
  '**':
    access: $all
    publish: $authenticated
log: { type: stdout, format: pretty, level: warn }
EOF
chmod 644 "$tmp/config.yaml"

# `cp` instead of a bind mount: the temp dir may be outside the Colima VM mounts.
docker create --name "$container" -p 127.0.0.1::4873 "$image" >/dev/null
docker cp "$tmp/config.yaml" "$container:/verdaccio/conf/config.yaml"
docker start "$container" >/dev/null
port=$(docker port "$container" 4873/tcp | head -n 1 | sed 's/.*://')
url=http://localhost:$port/

tries=0
until curl -fsS "${url}-/ping" >/dev/null 2>&1; do
  tries=$((tries + 1))
  if [ "$tries" -gt 60 ]; then
    echo "e2e-registry: verdaccio did not come up" >&2
    docker logs "$container" >&2 || true
    exit 1
  fi
  sleep 1
done

E2E_TOKEN=$(curl -fsS -X PUT -H 'content-type: application/json' \
  -d '{"name":"e2e","password":"e2e-password"}' \
  "${url}-/user/org.couchdb.user:e2e" | jq -r '.token // empty')
export E2E_TOKEN
[ -n "$E2E_TOKEN" ] || { echo "e2e-registry: no token from the registry" >&2; exit 1; }
# A header file keeps the token out of curl's argument list.
printf 'Authorization: Bearer %s\n' "$E2E_TOKEN" >"$tmp/auth"

# publish_fixture NAME VERSION: the npm publish wire format, from the test fixtures.
publish_fixture() {
  name=$1 version=$2 base=${name##*/}
  file=$base-$version.tgz
  tgz=$registry_fixtures/tarballs/$name/$file
  base64 <"$tgz" | tr -d '\n' >"$tmp/data"
  jq -n --arg n "$name" --arg v "$version" --arg f "$file" --arg u "$url" \
    --argjson len "$(wc -c <"$tgz" | tr -d ' ')" --rawfile d "$tmp/data" \
    --slurpfile p "$registry_fixtures/packuments/$name.json" \
    '{_id: $n, name: $n, "dist-tags": {latest: $v},
      versions: {($v): ($p[0].versions[$v] | .dist.tarball = "\($u)\($n)/-/\($f)")},
      _attachments: {($f): {content_type: "application/octet-stream", data: $d, length: $len}}}' \
    >"$tmp/body.json"
  curl -fsS -X PUT -H @"$tmp/auth" -H 'content-type: application/json' \
    --data-binary @"$tmp/body.json" "$url$(printf '%s' "$name" | sed 's|/|%2f|')" >/dev/null
}
publish_fixture lit 3.3.1
publish_fixture @acme/icons 1.2.0
publish_fixture @acme/ui-kit 1.1.0

(cd "$root" && cargo build -q -p sofi-cli --locked)
sofi=${CARGO_TARGET_DIR:-$root/target}/debug/sofi

mkdir -p "$tmp/home" "$tmp/nohome" "$tmp/project/src" "$tmp/denied"
# Single quotes: sofi expands ${E2E_TOKEN} itself. The default registry keeps
# unscoped packages (lit) off npmjs.
printf 'registry=%s\n//localhost:%s/:_authToken=${E2E_TOKEN}\n' "$url" "$port" >"$tmp/home/.npmrc"
run() { HOME=$tmp/home XDG_CACHE_HOME=$tmp/cache "$sofi" "$@"; }

# Without the token the registry refuses, and sofi says which line to add.
if refused=$(cd "$tmp/denied" && HOME=$tmp/nohome XDG_CACHE_HOME=$tmp/cache \
  "$sofi" add @acme/ui-kit --registry "$url" --backend maud 2>&1); then
  echo "e2e-registry: sofi add without a token succeeded" >&2
  exit 1
fi
case $refused in
  *"add the line //localhost:"*":_authToken="*) ;;
  *) echo "e2e-registry: no .npmrc help in: $refused" >&2; exit 1 ;;
esac

cd "$tmp/project"
run add @acme/ui-kit --registry "$url" --backend maud --output src/ui.rs
# lit 3.3.1 is the registry's stub; npmjs has a newer one with a tree.
grep -Eq '^"?lit"? = .*3\.3\.1' sofi.toml || { echo "e2e-registry: lit is not the registry's" >&2; exit 1; }
run gen
run vendor static/vendor

cat >Cargo.toml <<'EOF'
[package]
name = "e2e"
version = "0.0.0"
edition = "2024"

[workspace]

[dependencies]
maud = "0.27"
EOF
printf '#![allow(dead_code)]\nmod ui;\nfn main() {}\n' >src/main.rs
CARGO_TARGET_DIR=$tmp/target cargo check -q
echo "e2e-registry: ok"
