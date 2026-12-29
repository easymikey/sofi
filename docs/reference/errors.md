# CLI errors

Read the diagnostic on stderr and follow its help text. Use `sofi <command> --help`
to check accepted arguments. For scripts, use the process exit status.

| Status | Meaning |
| --- | --- |
| `0` | The command completed successfully. |
| `1` | A check found changes, for example generated files differ from `sofi build --check`. |
| `2` | The command could not complete, including invalid arguments or configuration. |

If offline generation reports a missing package, run `sofi fetch` with network
access and retry with the same cache and `sofi.lock`. For a pin outside its
declared range, review `sofi update --dry-run` before applying `sofi update`.
For registry errors, check the configured URL, scope, credentials and OS trust store.
Keep tokens out of URLs and command logs.
