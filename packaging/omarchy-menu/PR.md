# Draft PR — menu rows for Scribe

Title: `menu: offer Scribe under Setup › Defaults › Dictation`

Open only after Gate 4 is answered (see `../../docs/spikes/upstream.md` and
[discussion #22754](https://github.com/omacom/omarchy/discussions/22754)).

## Body

This adds the two menu rows that let an installed `omarchy-scribe` package be
chosen and removed like the other dictation backends. It follows the
conversation in #22754.

- `Setup › Defaults › Dictation › Scribe` runs
  `omarchy-default-dictation scribe`, which launches the package's
  `omarchy-install-dictation-scribe` in a floating terminal. The row is shown
  only while that helper is on `PATH` (`omarchy-cmd-present`), so a user
  without the package sees no change.
- `Remove › Dictation › Scribe` runs the package's
  `omarchy-remove-dictation-scribe`, and the `remove.dictation` parent is shown
  when `omarchy-pkg-present omarchy-scribe` succeeds.
- The English menu labels are added. No keybinding, default install or
  behavior for non-users changes; the recording bindings remain Omarchy's.
- `dictation.scribeReady` is deliberately not added to `cli.json`: the
  installer that would use it ships in the package, and
  `test/shell.d/i18n-test.sh` requires every cli key to be referenced by an
  upstream script. The installer keeps its English notification title and the
  existing `dictation.hint` body.

The package itself (binary, adapter, helpers, unit, fcitx5 addon) is in
`omarchy-pkgs`; this change only makes it discoverable.

## Checks

- `git apply --check` on a fresh `omacom/omarchy` clone.
- `bash test/shell.d/menu-test.sh`
- `bash test/shell.d/menu-guards-test.sh`
- `bash test/shell.d/menu-guard-budget-test.sh`
- `bash test/shell.d/i18n-test.sh`

All pass on the patched tree. A menu walk-through with the package installed
is documented in the README next to the patch and will be repeated on a real
machine before the PR is opened.
