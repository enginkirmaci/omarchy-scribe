# Upstream appetite — Omarchy

Task: T04. Gate 4 is a maintainer answer; T22/T23 stay blocked until it is
"no objection" or better.

## Route

This is a feature suggestion, not a bug, so it belongs in
[Discussions → Suggestions](https://github.com/omacom/omarchy/discussions/categories/suggestions),
not in the issue tracker. The Omarchy contribution guidance reserves issues
for verified bugs. The task card says "issue"; this report follows the
repository's actual routing.

## Duplicate search (2026-12-10)

- [#4472 Better voice-to-text dictation default?](https://github.com/omacom/omarchy/discussions/4472)
  — general backend comparison; a comment asks for real-time dictation, but it
  is not a cloud/BYO-key proposal.
- [#17028 Offer Hex as a third local dictation backend](https://github.com/omacom/omarchy/discussions/17028)
  — local Hex; shipped in Omarchy 4.6.0. Not a cloud backend.
- [#17230 Show ElevenLabs credits in the agents panel](https://github.com/omacom/omarchy/discussions/17230)
  — credits display, not dictation.
- `gh search issues --repo omacom/omarchy "ElevenLabs"` → no dictation issue.
- `gh search issues --repo omacom/omarchy "cloud dictation"` and `"paid
  backend"` → no match.

No existing thread asks for a cloud-only, user-supplied-key dictation backend.

## Status

**Posted 2026-12-10:** [Omarchy discussion #22754](https://github.com/omacom/omarchy/discussions/22754),
category Suggestions. The owner chose to keep the repository private, so the
body omits the repository link and offers the spec and a demo on request. T04's
"link to the idea" criterion is therefore only partly met: the proposal is the
public description, and the spec is shared privately with a maintainer who asks
for it. Gate 4 is waiting for an answer; the seven-day mark is 2026-12-17.

**Update 2026-12-11:** the repository is public
(<https://github.com/enginkirmaci/omarchy-scribe>) and v0.1.2 is released, so
the posted body below is kept as posted; its "private repository" line no
longer describes the project.

## Proposed title

Suggestion: an opt-in cloud dictation backend (Scribe) with a user-supplied key

## Proposed body

Hi — thanks for making dictation pluggable and for the local backends
(Voxtype, Superwhisper, Hex). I would like to ask whether a cloud-only,
bring-your-own-key backend is acceptable as an additional opt-in option, or
whether it should stay a user-installed release.

**What it is.** Scribe is a Rust daemon that captures 16 kHz audio over
PipeWire, streams it to ElevenLabs Scribe Realtime, and commits text while you
speak through a small fcitx5 addon (preedit plus committed segments). An `auto`
mode falls back to one paste at stop where fcitx5 has no input context. It is
MIT. The implementation is in a private repository for now; I can share
the spec and a short demo with a maintainer who wants to see it.

- backend id `scribe`, adapter `omarchy-dictation-scribe`, installer
  `omarchy-install-dictation-scribe`, package `omarchy-scribe`;
- opt-in only and never a default; audio leaves the machine; the user supplies
  their own ElevenLabs key;
- the installer shows the cost ($0.22 per audio hour realtime and $0.20 batch
  at the 2026-11-17 pricing, linked from elevenlabs.io/pricing), verifies the
  key before writing it, and stores it with mode `0600`;
- failed recordings are spooled locally and recoverable; uninstall restores
  the previous backend;
- live typing uses fcitx5, which Omarchy already runs. There is no second IME
  and no `wtype` path.

**Why I think it fits.** The existing selector is the right place for this.
The comments on #4472 ask for real-time dictation, and a cloud option is the
practical way to get that interaction without a model download or a capable
GPU.
It does not replace the local backends and adds no default behavior.

**The ask.**

1. Is a BYO-key cloud backend acceptable in `Setup › Defaults › Dictation`
   (and `Remove › Dictation`) when it is opt-in and packaged in
   `omarchy-pkgs`?
2. Are there naming or packaging constraints I should follow (package,
   adapter, key path, cost copy)?
3. If not, I will ship it as a user-installed release tarball and document
   that; no upstream change.

I can open the menu/i18n PR after a "no objection" and handle the package
recipe. I will not touch Omarchy's recording bindings. The daemon and addon are
implemented and tested locally; I can publish a short demo if useful.

Filed by DeepSeek V4.1 Flash via DeepSeek Harness.

## Result and next check

The discussion is open and waiting for a maintainer answer. On 2026-12-17,
record either the answer or a dated "no answer after 7 days". With no answer,
ship the local product and leave T22/T23 blocked, with the discussion linked in
the README. If the answer is an explicit no, record the deferral and its
reason.

## T22 patch prepared (not submitted)

On 2026-12-11 the menu/i18n change was written and tested against upstream
HEAD without opening a PR, because Gate 4 still has no answer and the plan
allows the PR only after a "no objection".

- Patch: [packaging/omarchy-menu/t22-dictation-scribe.patch](../packaging/omarchy-menu/t22-dictation-scribe.patch)
  (README next to it). It adds `setup.default.dictation.scribe` (shown only
  while the package's installer is on `PATH`, action
  `omarchy-default-dictation scribe`) and `remove.dictation.scribe` (guarded
  by `omarchy-pkg-present omarchy-scribe`), extends the `remove.dictation`
  parent guard, and adds the two English labels.
- `git apply --check` passes on a fresh upstream clone; upstream
  `menu-test.sh`, `menu-guards-test.sh`, `menu-guard-budget-test.sh` and
  `i18n-test.sh` all pass on the patched tree.
- The `dictation.scribeReady` cli key mentioned in the task card is
  intentionally omitted: Omarchy's i18n test requires every cli key to be
  referenced by an upstream script, and the installer that would use it ships
  in this package. Adding it would fail upstream CI for a string Omarchy
  cannot see.
- After a positive answer: open the PR from a fork with this patch, link the
  discussion answer, and run the same four tests plus a menu walk-through on a
  machine with the package installed.

## Published and submitted (2026-12-11)

The owner asked for the release and upstream work to go ahead even though Gate
4 has no answer, so the project is public and both upstream pieces exist:

- Repository: <https://github.com/enginkirmaci/omarchy-scribe> (MIT).
- Release: <https://github.com/enginkirmaci/omarchy-scribe/releases/tag/v0.1.2>.
  The tarball is reproducible, its `SHA256SUMS` verifies from the download
  directory, and 0.1.0 is marked superseded because of the realtime stop fix.
- omarchy-pkgs package PR:
  <https://github.com/omacom/omarchy-pkgs/pull/5409>. It adds the 0.1.2 recipe
  and the `release/owners.json` entry; the recipe built from the published
  tarball and was installed and removed in a clean Arch container.
- Omarchy menu PR, opened **as a draft**:
  <https://github.com/omacom/omarchy/pull/22802>. It applies to `quattro` at
  `bffab22`; the four menu/i18n tests and `./test/all` pass.
- Comment on the discussion:
  <https://github.com/omacom/omarchy/discussions/22754#discussioncomment-20301578>.

Gate 4 is still unanswered. The draft is deliberately not marked ready: if the
answer is negative, it closes and the release remains a user-installed
tarball; if it is positive, the draft is the review artifact.
