# 0001: Record decisions in the repo

- Status: accepted
- Date: 2026-11-08

## Context

Design decisions were made in working notes outside the repo and got lost between sessions. Readers of the code could not find why the API looks the way it does.

## Options

- Keep decisions in external notes: no cost now, lost later.
- One large design document: drifts from the code and is rewritten in bulk.
- One small record per decision, in the [MADR](https://adr.github.io/madr/) shape, next to the docs: a little effort per decision.

## Decision

One record per decision under `docs/explanation/decisions/`, numbered, in the shape of `template.md`. A change that makes a decision adds its record in the same commit. Existing decisions move over gradually, when a change touches their area. Docs follow [Diátaxis](https://diataxis.fr/): tutorial, how-to, reference, explanation.

Code comments follow rustdoc conventions: the first line says what the item is; `# Examples` on entry points; `# Errors` and `# Panics` where they apply (clippy `missing_errors_doc`, `missing_panics_doc`); `//!` says why a module exists; plain `//` comments say why, never what. `just doc` builds the docs with warnings denied, so a broken intra-doc link fails the gate.

## Consequences

Each decision is findable from the code it shaped. Superseded records stay, marked, so the history is kept. The cost is one short file per decision.
