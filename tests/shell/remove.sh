#!/usr/bin/env bash
set -euo pipefail

# Exercise backend restoration and purging without touching the real home,
# systemd, the daemon or a key.

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
remove="$root/share/omarchy-remove-dictation-scribe"
[[ -x $remove ]] || {
    printf 'FAIL: %s is not executable\n' "$remove" >&2
    exit 1
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fake_bin="$work/bin"
mkdir -p "$fake_bin"

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}
pass() { printf 'ok - %s\n' "$*"; }
assert_equal() {
    local expected=$1 actual=$2 label=$3
    [[ $actual == "$expected" ]] ||
        fail "$label: expected [$expected], got [$actual]"
}
assert_contains() {
    local needle=$1 file=$2 label=$3
    grep -qF -- "$needle" "$file" || fail "$label: [$needle] not found in $file"
}
assert_not_contains() {
    local needle=$1 file=$2 label=$3
    ! grep -qF -- "$needle" "$file" || fail "$label: unexpected [$needle] in $file"
}

cat >"$fake_bin/systemctl" <<'SCRIPT'
#!/bin/bash
printf '%s\n' "$*" >>"${SCRIBE_FAKE_SYSTEMD_LOG:?}"
exit 0
SCRIPT

cat >"$fake_bin/scribe" <<'SCRIPT'
#!/bin/bash
printf 'scribe %s\n' "$*" >>"${SCRIBE_FAKE_SCRIBE_LOG:?}"
exit 0
SCRIPT

cat >"$fake_bin/omarchy-dictation-use" <<'SCRIPT'
#!/bin/bash
printf 'omarchy-dictation-use %s\n' "$*" >>"${SCRIBE_FAKE_BACKEND_LOG:?}"
printf '%s\n' "$1" >"${SCRIBE_FAKE_DICTATION_FILE:?}"
SCRIPT

cat >"$fake_bin/omarchy-restart-hyprctl" <<'SCRIPT'
#!/bin/bash
printf 'restart-hyprctl\n' >>"${SCRIBE_FAKE_HYPRCTL_LOG:?}"
SCRIPT

cat >"$fake_bin/omarchy-shell" <<'SCRIPT'
#!/bin/bash
printf '%s\n' "$*" >>"${SCRIBE_FAKE_SHELL_LOG:?}"
SCRIPT

chmod +x "$fake_bin"/*

systemd_log="$work/systemd.log"
scribe_log="$work/scribe.log"
backend_log="$work/backend.log"
hyprctl_log="$work/hyprctl.log"
shell_log="$work/shell.log"
out="$work/out"
err="$work/err"

home=""
backend_file=""
status=0

reset_logs() {
    : >"$systemd_log"
    : >"$scribe_log"
    : >"$backend_log"
    : >"$hyprctl_log"
    : >"$shell_log"
    : >"$out"
    : >"$err"
}

# Every test starts with Scribe selected and a key/config/state on disk.
new_home() {
    home=$(mktemp -d "$work/home.XXXXXX")
    backend_file="$home/.config/omarchy/defaults/dictation"
    mkdir -p "${backend_file%/*}" "$home/.config/omarchy-scribe"
    mkdir -p "$home/.config/omarchy/plugins/scribe.panel"
    printf '{}\n' >"$home/.config/omarchy/plugins/scribe.panel/manifest.json"
    printf 'scribe\n' >"$backend_file"
    printf '# keep me\ninject = "auto"\n' >"$home/.config/omarchy-scribe/config.toml"
    printf 'remove-test-key\n' >"$home/.config/omarchy-scribe/api-key"
    chmod 600 "$home/.config/omarchy-scribe/api-key"
    reset_logs
}

set_state() {
    local previous=$1
    printf 'previous_backend=%s\ninject=auto\n' "$previous" \
        >"$home/.config/omarchy-scribe/installed-state"
}

add_installer() {
    local backend=$1
    cat >"$fake_bin/omarchy-install-dictation-$backend" <<'SCRIPT'
#!/bin/bash
exit 0
SCRIPT
    chmod +x "$fake_bin/omarchy-install-dictation-$backend"
}

run_remove() {
    if env \
        HOME="$home" \
        XDG_CONFIG_HOME="$home/.config" \
        XDG_STATE_HOME="$home/.local/state" \
        PATH="$fake_bin:/usr/bin:/bin" \
        SCRIBE_FAKE_SYSTEMD_LOG="$systemd_log" \
        SCRIBE_FAKE_SCRIBE_LOG="$scribe_log" \
        SCRIBE_FAKE_BACKEND_LOG="$backend_log" \
        SCRIBE_FAKE_HYPRCTL_LOG="$hyprctl_log" \
        SCRIBE_FAKE_SHELL_LOG="$shell_log" \
        SCRIBE_FAKE_DICTATION_FILE="$backend_file" \
        "$remove" "$@" >"$out" 2>"$err"; then
        status=0
    else
        status=$?
    fi
}

# --- restore the recorded backend ------------------------------------------

new_home
set_state elevenlabs
add_installer elevenlabs
run_remove
[[ $status -eq 0 ]] || fail "a restore must succeed, got $status: $(cat "$err")"
assert_equal "elevenlabs" "$(cat "$backend_file")" "the previous backend must be restored"
assert_contains "omarchy-dictation-use elevenlabs" "$backend_log" "the restore must go through omarchy-dictation-use"
assert_contains "--user stop omarchy-scribe.service" "$systemd_log" "the unit must be stopped"
assert_contains "--user disable omarchy-scribe.service" "$systemd_log" "the unit must be disabled"
assert_contains "restart-hyprctl" "$hyprctl_log" "a backend change must reload Hyprland"
[[ ! -e $home/.config/omarchy/plugins/scribe.panel ]] || fail "the bar widget must be removed"
assert_contains "-q shell rescanPlugins" "$shell_log" "the shell must rescan after removing the widget"
[[ ! -e $home/.config/omarchy-scribe/installed-state ]] || fail "the install record must be removed"
assert_equal "# keep me
inject = \"auto\"" "$(cat "$home/.config/omarchy-scribe/config.toml")" "a default remove must keep the config"
assert_equal "remove-test-key" "$(cat "$home/.config/omarchy-scribe/api-key")" "a default remove must keep the key"
assert_not_contains "remove-test-key" "$out" "the key must never be printed"
assert_not_contains "remove-test-key" "$err" "the key must never reach stderr"
pass "remove stops the unit, restores the previous backend and keeps the key/config"

# --- a previous backend without an installer is left alone -----------------

new_home
set_state missing-backend
run_remove
[[ $status -eq 0 ]] || fail "a missing previous installer must not fail removal, got $status: $(cat "$err")"
assert_equal "scribe" "$(cat "$backend_file")" "a missing previous installer must leave the selection unchanged"
assert_not_contains "omarchy-dictation-use" "$backend_log" "a missing previous installer must not select anything"
[[ ! -s $hyprctl_log ]] || fail "no backend changed, so Hyprland must not reload: $(cat "$hyprctl_log")"
assert_contains "is not installed" "$err" "the missing installer must be explained"
pass "a missing previous installer leaves the selection unchanged and says so"

# --- a backend changed after install is not overwritten --------------------

new_home
set_state elevenlabs
add_installer elevenlabs
printf 'hex\n' >"$backend_file"
run_remove
[[ $status -eq 0 ]] || fail "a changed backend must not fail removal, got $status: $(cat "$err")"
assert_equal "hex" "$(cat "$backend_file")" "a backend changed by the user must win"
assert_not_contains "omarchy-dictation-use" "$backend_log" "a changed backend must not be replaced"
assert_contains "not scribe" "$out" "the skipped restore must be explained"
pass "a backend the user changed after install is left alone"

# --- no previous backend ---------------------------------------------------

new_home
printf 'previous_backend=\ninject=auto\n' >"$home/.config/omarchy-scribe/installed-state"
run_remove
[[ $status -eq 0 ]] || fail "no previous backend must not fail removal"
assert_equal "scribe" "$(cat "$backend_file")" "no previous backend leaves the selection as it was"
assert_contains "No previous backend" "$err" "no previous backend must be explained"
pass "no previous backend leaves scribe selected and says why"

# --- purge: confirmation declined ------------------------------------------

new_home
set_state hex
add_installer hex
printf 'n\n' >"$work/answer"
run_remove --purge <"$work/answer"
[[ $status -eq 0 ]] || fail "a declined purge must succeed, got $status: $(cat "$err")"
assert_equal "hex" "$(cat "$backend_file")" "the backend is restored before the purge question"
[[ -e $home/.config/omarchy-scribe/api-key ]] || fail "a declined purge must keep the key"
[[ -e $home/.config/omarchy-scribe/config.toml ]] || fail "a declined purge must keep the config"
assert_contains "Kept the API key and config" "$out" "the kept files must be named"
pass "a declined purge keeps the key and config"

# --- purge: confirmed ------------------------------------------------------

new_home
set_state hex
add_installer hex
printf 'y\n' >"$work/answer"
run_remove --purge <"$work/answer"
[[ $status -eq 0 ]] || fail "a confirmed purge must succeed, got $status: $(cat "$err")"
[[ ! -e $home/.config/omarchy-scribe/api-key ]] || fail "a confirmed purge must remove the key"
[[ ! -e $home/.config/omarchy-scribe/config.toml ]] || fail "a confirmed purge must remove the config"
[[ ! -e $home/.config/omarchy-scribe/installed-state ]] || fail "a confirmed purge must remove the install record"
[[ ! -d $home/.config/omarchy-scribe ]] || fail "an empty config directory must be removed"
assert_equal "hex" "$(cat "$backend_file")" "the backend is still restored"
assert_contains "Removed the API key and config" "$out" "the purge must be reported"
assert_not_contains "remove-test-key" "$out" "the key must never be printed"
pass "a confirmed purge removes the key, config and install record"

# --- purge with --yes skips the question -----------------------------------

new_home
set_state hex
add_installer hex
run_remove --purge --yes </dev/null
[[ $status -eq 0 ]] || fail "--purge --yes must succeed, got $status: $(cat "$err")"
[[ ! -e $home/.config/omarchy-scribe/api-key ]] || fail "--purge --yes must remove the key"
[[ ! -e $home/.config/omarchy-scribe/config.toml ]] || fail "--purge --yes must remove the config"
pass "--purge --yes removes the user's key and config without a prompt"

printf 'all remove tests passed\n'
