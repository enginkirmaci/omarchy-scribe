# T22 — the upstream Omarchy menu rows

Status: **patch ready, not submitted (2026-12-11).** T22 is blocked on Gate 4:
[discussion #22754](https://github.com/omacom/omarchy/discussions/22754) has no
answer yet, and the plan says the PR opens only after a "no objection" (or
better) answer, so the rows are not offered to users before the project has
agreed that a BYO-key cloud backend may be packaged. The three-user onboarding
test (T21) is also still open.

`t22-dictation-scribe.patch` adds exactly two rows and their labels:

- `setup.default.dictation.scribe` — `Scribe`, shown only while
  `omarchy-install-dictation-scribe` is on `PATH` (the package provides it).
  The action is `omarchy-default-dictation scribe`, which launches the
  package's installer in a floating terminal, exactly like Hex, Superwhisper
  and Voxtype. It is checked when `omarchy-default-dictation` prints `scribe`.
- `remove.dictation.scribe` — `Scribe`, shown while `omarchy-pkg-present
  omarchy-scribe` succeeds, and running
  `omarchy-remove-dictation-scribe` in a floating terminal. The
  `remove.dictation` parent's `when` gains `omarchy-pkg-present
  omarchy-scribe`, otherwise the group would stay hidden when Scribe is the
  only installed backend.

The patch does not touch the keybindings, does not install anything by
default, and changes nothing for a user without the package.

## Why no `dictation.scribeReady`

The task card mentions a `cli.json` key for the ready notification. It is
deliberately absent: upstream `test/shell.d/i18n-test.sh` fails when a shell
catalogue key is not referenced by an upstream script ("every cli catalog key
is referenced"), and the only writer is `omarchy-install-dictation-scribe`,
which ships in this package rather than in Omarchy. Adding the key would make
Omarchy's test red for a string Omarchy cannot see. The installer keeps its
English title and uses the existing `dictation.hint` body.

## Apply and check

```bash
git clone https://github.com/omacom/omarchy.git
cd omarchy
git am /path/to/t22-dictation-scribe.patch
bash test/shell.d/menu-test.sh
bash test/shell.d/menu-guards-test.sh
bash test/shell.d/menu-guard-budget-test.sh
bash test/shell.d/i18n-test.sh
```

All four pass on the patched tree (`menu-test` parses the shipped JSONC,
`menu-guards-test` evaluates the guards, `menu-guard-budget-test` keeps the
batch under its budget, `i18n-test` proves every label is referenced).

Then, on a machine with the package installed:

```bash
omarchy menu refresh
# Setup → Defaults → Dictation → Scribe → installer runs
# Remove → Dictation → Scribe → remove script runs
```

## After Gate 4

Open the PR from a fork with this patch, link the discussion answer in the
description, and note that the package installs the helper scripts and the
fcitx5 addon while Omarchy only gains the two menu rows and their labels.
