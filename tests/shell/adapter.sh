#!/usr/bin/env bash
set -euo pipefail

# The adapter is the only part of Scribe a keybind runs directly. These tests
# fake `scribe` and the notification helper on PATH; they never touch the real
# daemon, the user's home or systemd.

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
adapter="$root/share/omarchy-dictation-scribe"

[[ -x $adapter ]] || {
    printf 'FAIL: %s is not executable\n' "$adapter" >&2
    exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fake_bin="$work/bin"
mkdir -p "$fake_bin" "$work/empty" "$work/scribe-only"
scribe_log="$work/scribe.log"
notify_log="$work/notify.log"
stderr_file="$work/stderr"
: >"$scribe_log"
: >"$notify_log"

cat >"$fake_bin/scribe" <<'SCRIPT'
#!/bin/bash
# Every invocation is logged so a test can see the verb the adapter forwarded
# and whether it spent an extra status probe.
printf '%s\n' "$*" >>"${SCRIBE_LOG:?}"
case ${SCRIBE_FAKE_MODE:-ok} in
ok) exit 0 ;;
not-running)
    printf '%s\n' 'The scribe daemon is not running. Start it with: systemctl --user start omarchy-scribe' >&2
    exit 1
    ;;
refused)
    if [[ ${1:-} == status ]]; then
        exit 0
    fi
    printf 'scribe: the daemon refused the command\n' >&2
    exit 7
    ;;
*)
    printf 'fake scribe: unknown mode %s\n' "${SCRIBE_FAKE_MODE:-}" >&2
    exit 9
    ;;
esac
SCRIPT
chmod +x "$fake_bin/scribe"
cp "$fake_bin/scribe" "$work/scribe-only/scribe"

cat >"$fake_bin/omarchy-notification-send" <<'SCRIPT'
#!/bin/bash
printf '%s\n' "$*" >>"${NOTIFY_LOG:?}"
SCRIPT
chmod +x "$fake_bin/omarchy-notification-send"

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

pass() {
    printf 'ok - %s\n' "$*"
}

reset_logs() {
    : >"$scribe_log"
    : >"$notify_log"
    : >"$stderr_file"
}

assert_equal() {
    local expected=$1 actual=$2 label=$3
    [[ $actual == "$expected" ]] ||
        fail "$label: expected [$expected], got [$actual]"
}

assert_file_equal() {
    local expected=$1 file=$2 label=$3
    assert_equal "$expected" "$(cat "$file")" "$label"
}

assert_notified_once() {
    local count
    count=$(wc -l <"$notify_log")
    [[ $count -eq 1 ]] || fail "expected one notification, got $count"
    grep -q 'not running' "$notify_log" ||
        fail "notification does not explain that the daemon is not running: $(cat "$notify_log")"
}

assert_not_notified() {
    [[ ! -s $notify_log ]] || fail "unexpected notification: $(cat "$notify_log")"
}

# Run the adapter with the fakes first on PATH. Sets $status instead of letting
# set -e abort, and records stderr for the cause assertions.
mode=ok
test_path=
run_adapter() {
    if PATH="${test_path:-$fake_bin:$PATH}" \
        SCRIBE_LOG="$scribe_log" \
        NOTIFY_LOG="$notify_log" \
        SCRIBE_FAKE_MODE="$mode" \
        "$adapter" "$@" 2>"$stderr_file"; then
        status=0
    else
        status=$?
    fi
}

# --- usage validation ------------------------------------------------------
reset_logs
mode=ok
run_adapter record
[[ $status -eq 2 ]] || fail "unknown verb must exit 2, got $status"
assert_equal "" "$(cat "$scribe_log")" "an unknown verb must not reach scribe"
grep -q '^Usage: omarchy-dictation-scribe' "$stderr_file" || fail "unknown verb must print usage"
pass "unknown verb is rejected with exit 2 and never reaches scribe"

reset_logs
run_adapter
[[ $status -eq 2 ]] || fail "no argument must exit 2, got $status"
grep -q '^Usage: omarchy-dictation-scribe' "$stderr_file" || fail "no argument must print usage"
pass "a missing verb is rejected with exit 2"

reset_logs
run_adapter start stop
[[ $status -eq 2 ]] || fail "two verbs must exit 2, got $status"
assert_equal "" "$(cat "$scribe_log")" "two verbs must not reach scribe"
pass "two verbs are rejected with exit 2"

# --- mapping: toggle stays toggle, the hold pair stays start then stop -------
reset_logs
mode=ok
run_adapter toggle
[[ $status -eq 0 ]] || fail "toggle must exit 0, got $status"
assert_file_equal "toggle" "$scribe_log" "toggle must arrive unchanged"
assert_not_notified
[[ $(wc -l <"$scribe_log") -eq 1 ]] ||
    fail "a successful call must not spend a status probe: $(cat "$scribe_log")"
pass "toggle arrives as toggle; a successful call adds no probe"

reset_logs
run_adapter start
[[ $status -eq 0 ]] || fail "start must exit 0, got $status"
run_adapter stop
[[ $status -eq 0 ]] || fail "stop must exit 0, got $status"
assert_file_equal $'start\nstop' "$scribe_log" "the hold pair must arrive as start then stop"
assert_not_notified
pass "the hold pair arrives as start then stop, distinct from toggle"

# --- missing scribe ---------------------------------------------------------
reset_logs
test_path="$work/empty"
run_adapter toggle
test_path=
[[ $status -eq 127 ]] || fail "missing scribe must exit 127, got $status"
grep -q 'scribe is not installed' "$stderr_file" || fail "missing scribe must name the cause"
[[ $(wc -l <"$stderr_file") -eq 1 ]] || fail "missing scribe must be one line: $(cat "$stderr_file")"
assert_not_notified
pass "a missing scribe exits 127 with one line of cause"

# --- local install: the adapter finds its sibling binary -------------------
# bin/install puts both files in ~/.local/bin, which is not necessarily on the
# graphical session's PATH. Invoking the adapter by its full path must still
# find the daemon next to it.
local_bin="$work/local-bin"
mkdir -p "$local_bin"
cp "$adapter" "$local_bin/omarchy-dictation-scribe"
cp "$fake_bin/scribe" "$local_bin/scribe"
chmod +x "$local_bin/omarchy-dictation-scribe" "$local_bin/scribe"
reset_logs
if PATH="$work/empty:/usr/bin:/bin" \
    SCRIBE_LOG="$scribe_log" \
    NOTIFY_LOG="$notify_log" \
    "$local_bin/omarchy-dictation-scribe" stop 2>"$stderr_file"; then
    status=0
else
    status=$?
fi
[[ $status -eq 0 ]] || fail "a sibling scribe must be used, got exit $status: $(cat "$stderr_file")"
assert_file_equal "stop" "$scribe_log" "the sibling fallback must forward the verb"
pass "a local adapter finds the scribe binary beside it"

# --- daemon not running: one notification ----------------------------------
reset_logs
mode=not-running
run_adapter toggle
[[ $status -eq 1 ]] || fail "not-running toggle must keep scribe's exit 1, got $status"
assert_file_equal $'toggle\nstatus' "$scribe_log" "the failed verb must be followed by one status probe"
assert_notified_once
[[ $(grep -c 'not running' "$notify_log") -eq 1 ]] || fail "the notification must say why"
pass "the daemon-down failure sends exactly one notification"

# The other verbs must behave the same, and never send a second card for one
# call.
reset_logs
run_adapter start
[[ $status -eq 1 ]] || fail "not-running start must exit 1, got $status"
assert_notified_once
pass "a daemon-down start sends exactly one notification too"

# --- daemon up but refusing: no notification -------------------------------
reset_logs
mode=refused
run_adapter toggle
[[ $status -eq 7 ]] || fail "a refused command must keep scribe's exit code, got $status"
assert_file_equal $'toggle\nstatus' "$scribe_log" "a refusal is checked with status but is not daemon-down"
assert_not_notified
grep -q 'refused the command' "$stderr_file" || fail "the refusal must reach stderr"
pass "a refused command keeps its exit code and sends no notification"

# --- notification helper absent: still exits with scribe's status ----------
reset_logs
mode=not-running
test_path="$work/scribe-only"
run_adapter toggle
test_path=
[[ $status -eq 1 ]] || fail "a missing notification helper must not change the exit code, got $status"
pass "a missing notification helper does not change the exit code"

# --- syntax ----------------------------------------------------------------
for script in \
    "$root/share/omarchy-dictation-scribe" \
    "$root/share/omarchy-install-dictation-scribe" \
    "$root/share/omarchy-remove-dictation-scribe" \
    "$root/bin/install" \
    "$root/bin/uninstall" \
    "$root/bin/test" \
    "$root/tests/shell/"*.sh \
    "$root/tools/look-panel" \
    "$root/tools/look-panel-tooltip" \
    "$root/tools/lint-panel" \
    "$root/tools/spikes/"*.sh; do
    [[ -f $script ]] || continue
    bash -n "$script" || fail "bash -n failed: $script"
done
pass "bash -n passes on every shell script in the checkout"

printf 'all adapter tests passed\n'
