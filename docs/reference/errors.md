# Exit codes and JSON output

## Diagnostic codes

A diagnostic code identifies a specific problem. The exit code reports the outcome of the whole command. For example, `SOFI0001` means the command arguments are invalid, and the process exits with `2`.

Run `sofi explain SOFI0001` to see the cause, a suggested fix, and examples. Replace `SOFI0001` with the exact code from your message, including the uppercase prefix and leading zeros. Run `sofi explain --list` to list the codes your installed version recognizes, or browse the [diagnostic index](../diagnostics/index.md).

## Exit codes

| Code | Meaning | Commands |
| --- | --- | --- |
| `0` | Success (includes warnings and `outdated` status output) | All |
| `1` | Check or audit finding (`--check` drift, major `diff`, `lint` findings, `audit` advisories) | `gen --check`, `diff`, `lint`, `audit` |
| `2` | Error (bad CLI arguments, invalid config, I/O, network, conflict, cache miss, manifest error) | All |

## JSON output

On commands that support `--format json`, results go to stdout as compact JSON objects, one per line. This includes generation warnings and lint findings. Errors go to stderr, which can also contain progress messages. Argument parsing errors remain plain text. The `explain` commands identify articles by `code` instead of `kind`.

When a diagnostic includes a `code`, use it instead of matching the message text. The `help` field can include advice specific to this run. Related diagnostics can have their own codes and help. For TOML parse failures, the CLI reports the location when available without printing the source line or rejected value.

| Source | Record shape |
| --- | --- |
| `gen` (stdout) | `{"kind":"write","path","diff"}`, `{"kind":"remove","path"}`, `{"kind":"keep","path","code","help"}`, `{"kind":"warn","manifest","diagnostic":{...},"code","help"}` |
| `gen --print-features` (stdout) | `{"kind":"features","features":{"sl-button":[...]}}` |
| `add` / `update` (stdout) | `{"kind":"added"\|"repacked"\|"pruned","name","version"}`, `{"kind":"updated","name","from","to"}`; `update` also prints `change` records with `package` |
| `audit` (stdout) | `{"kind":"advisory","name","version","id","title","code","help"}` |
| `remove` / `prune` (stdout) | `{"kind":"pruned","name","version"}`; `remove` adds `{"kind":"unused_output","path"}`; `prune` prints `{"kind":"nothing_to_prune"}` when empty |
| `diff` (stdout) | `{"kind":"change","magnitude":"major"\|"minor","tag","change"}` |
| `lint` (stdout) | `{"kind":"finding","file","line","tag","message","code","help"}` |
| `explain --list` (stdout) | `{"code","title"}` per entry |
| `explain CODE` (stdout) | `{"code","title","explanation","help","incorrect","correct","related":[...]}` |
| Diagnostics (stderr) | `{"kind":"error"\|"warning"\|"advice","severity","message","causes":[...],"labels":[...],"related":[...]}` with `code`, `help`, `filename` and `url` when available |
