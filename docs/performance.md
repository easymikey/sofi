# Verifying performance improvements

**Before editing**, state a single hypothesis, choose a success criterion, and define acceptable regression bounds. Record the baseline result (A). After the change (B), repeat the identical check.

Outside performance work, verify the contract itself: the same scenario must fail before the fix and pass after; when the goal is smaller output, compare byte counts or line counts under identical rules rather than timing.

## Comparing A and B

1. Separate scenarios. For an **application**, compare a single Maud page without Sofi against a local component, `cli_build`, and the embedded generator. For the **CLI**, measure a fixed package using a prebuilt release binary. CLI runtime does not prove faster consumer builds.
2. Within each scenario, hold the machine, inputs, commands, tool versions, lockfiles, features, and cache state constant. Build both A and B with `--locked --release`, using separate target directories and caches. Compare cold runs from identical clean state separately from warm runs after identical warmups.
3. Alternate A/B and B/A across multiple runs. Keep raw measurements, logs, and outputs outside the repository. Report the run count, median, range (min–max), and median delta for each series. If the difference is indistinguishable from noise, record it as inconclusive.
4. Compare both success and failure paths: exit codes, diagnostics, file diffs, hashes, events, and output ordering. Measure trade-offs on both sides (such as wall-clock time versus peak RSS) before claiming one.

Accept an optimization only when the gain is demonstrated and regressions remain within bounds.

## Candidate areas for measurement

These are hypotheses from past analyses, not fresh measurements or a mandatory work plan:

- [ ] npm: compare `pending` queue size, replay volume, and peak memory on large archives.
- [ ] CEM and TypeScript: count repeated parses of identical inputs, cloning volume, and time share.
- [ ] External `rustfmt`: previously measured only on Shoelace; measure process launch vs. formatting share on other kits and compare outputs/errors before replacing.
- [ ] Generated Rust and macro expansion: correlate emitted code size before and after expansion with consumer compile time.
- [ ] ESM: count repeated path canonicalization calls and their cumulative duration.
- [ ] CSS: measure allocation count and volume when processing large stylesheets.
- [ ] `syn`: split costs across parsing, splitting, and pretty-printing.
- [ ] `kit-*` local components: low priority; establish profiler share first.

## Result template

```text
Hypothesis, scenario, criterion, and regression bounds:
A/B versions, environment, inputs, commands, caches:
Before -> after: contract check or series (n, median, range, units, delta):
Output comparison, regressions, links to saved data:
Conclusion: confirmed / refuted / inconclusive. Decision:
```
