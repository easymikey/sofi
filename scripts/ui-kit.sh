#!/bin/sh
# Rebuilds fixtures/ui-kit/dist in a temp copy: npm ci, tsc, the analyzer.
# Needs network and node; the gate never runs it.
set -eu
here=$(cd "$(dirname "$0")/../fixtures/ui-kit" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tar -C "$here" --exclude=node_modules --exclude=dist -cf - . | tar -C "$tmp" -xf -
cd "$tmp"
npm ci --ignore-scripts --no-audit --no-fund
npx tsc
npx cem analyze
rm -rf "$here/dist"
mkdir "$here/dist"
cp -R dist/. "$here/dist/"
