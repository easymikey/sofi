# Exit codes and JSON output

## Exit codes

| Code | Meaning | Commands |
| --- | --- | --- |
| `0` | Success (includes warnings and `outdated` status output) | All |
| `1` | Check or audit finding (`--check` drift, major `diff`, `lint` findings, `audit` advisories) | `gen --check`, `diff`, `lint`, `audit` |
| `2` | Error (bad CLI arguments, invalid config, I/O, network, conflict, cache miss, manifest error) | All |

## JSON output

Pass `--format json` to emit compact single-line JSON objects with a `kind` field (stdout for results, stderr for diagnostics).

| Source | Record shape |
| --- | --- |
| `gen` (stdout) | `{"kind":"write","path","diff"}`, `{"kind":"remove","path"}`, `{"kind":"keep","path"}`, `{"kind":"warn","manifest","diagnostic":{...}}` |
| `gen --print-features` (stdout) | `{"kind":"features","features":{"sl-button":[...]}}` |
| `add` / `update` (stdout) | `{"kind":"added"\|"repacked"\|"pruned","name","version"}`, `{"kind":"updated","name","from","to"}`; `update` also prints `change` records with `package` |
| `remove` / `prune` (stdout) | `{"kind":"pruned","name","version"}`; `remove` adds `{"kind":"unused_output","path"}`; `prune` prints `{"kind":"nothing_to_prune"}` when empty |
| `diff` (stdout) | `{"kind":"change","magnitude":"major"\|"minor","tag","change"}` |
| `lint` (stdout) | `{"kind":"finding","file","line","tag","message"}` |
| Diagnostics (stderr) | `{"kind":"error"\|"warning"\|"advice","severity","message","causes":[...],"labels":[...],"related":[...],"help":...}` |
