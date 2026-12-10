#!/usr/bin/env bash
set -euo pipefail

# Exercise the user-level onboarding installer without a real key, daemon,
# session bus or systemd. Every external command is a fake on PATH; the only
# real writes go to a throwaway HOME.

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
installer="$root/share/omarchy-install-dictation-scribe"
[[ -x $installer ]] || {
    printf 'FAIL: %s is not executable\n' "$installer" >&2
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
assert_file_contains() {
    local needle=$1 file=$2 label=$3
    grep -qF -- "$needle" "$file" || fail "$label: [$needle] not found in $file"
}
assert_not_contains() {
    local needle=$1 file=$2 label=$3
    ! grep -qF -- "$needle" "$file" || fail "$label: unexpected [$needle] in $file"
}
assert_mode() {
    local file=$1 expected=$2 label=$3
    assert_equal "$expected" "$(stat -c '%a' "$file")" "$label"
}

cat >"$fake_bin/scribe" <<'SCRIPT'
#!/bin/bash
printf 'scribe %s\n' "$*" >>"${SCRIBE_FAKE_SCRIBE_LOG:?}"
if [[ ${1:-} == verify-key ]]; then
    [[ -n ${ELEVENLABS_API_KEY:-} ]] || {
        printf 'missing key in the verification environment\n' >&2
        exit 9
    }
    case ${SCRIBE_FAKE_KEY_MODE:-valid} in
    valid)
        printf 'valid\n'
        exit 0
        ;;
    invalid)
        printf 'invalid_api_key: The API key you provided is invalid.\n'
        exit 1
        ;;
    *)
        printf 'network error: the verification request failed\n'
        exit 1
        ;;
    esac
fi
exit 0
SCRIPT

cat >"$fake_bin/systemctl" <<'SCRIPT'
#!/bin/bash
printf '%s\n' "$*" >>"${SCRIBE_FAKE_SYSTEMD_LOG:?}"
case $* in
"--user cat omarchy-fcitx5.service") exit 0 ;;
"--user restart omarchy-fcitx5.service")
    : >"${SCRIBE_FAKE_FCITX_MARKER:?}"
    exit 0
    ;;
*) exit 0 ;;
esac
SCRIPT

cat >"$fake_bin/busctl" <<'SCRIPT'
#!/bin/bash
printf '%s\n' "$*" >>"${SCRIBE_FAKE_BUSCTL_LOG:?}"
case ${SCRIBE_FAKE_ADDON:-always} in
always) ;;
after-restart) [[ -e ${SCRIBE_FAKE_FCITX_MARKER:?} ]] || exit 1 ;;
*) exit 1 ;;
esac
printf '%s\n' \
    'NAME                                TYPE      SIGNATURE RESULT/VALUE FLAGS' \
    'io.github.omarchy.Scribe1           interface -         -            -' \
    '.CommitString                       method    s         b            -' \
    '.SetPreedit                         method    s         b            -'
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

cat >"$fake_bin/omarchy-notification-send" <<'SCRIPT'
#!/bin/bash
printf '%s\n' "$*" >>"${SCRIBE_FAKE_NOTIFY_LOG:?}"
SCRIPT

cat >"$fake_bin/omarchy-i18n" <<'SCRIPT'
#!/bin/bash
printf 'Toggle dictation with Alt + Space.\n'
SCRIPT

cat >"$fake_bin/omarchy" <<'SCRIPT'
#!/bin/bash
printf '%s\n' "$*" >>"${SCRIBE_FAKE_OMARCHY_LOG:?}"
exit 0
SCRIPT

cat >"$fake_bin/hyprctl" <<'SCRIPT'
#!/bin/bash
if [[ $* == "-j binds" ]]; then
    printf '%s\n' '[{"description":"Toggle dictation","arg":"omarchy-dictation toggle"}]'
else
    exit 1
fi
SCRIPT

for name in pw-record wl-copy omarchy-clipboard-paste-text; do
    cat >"$fake_bin/$name" <<'SCRIPT'
#!/bin/bash
exit 0
SCRIPT
done

chmod +x "$fake_bin"/*

scribe_log="$work/scribe.log"
systemd_log="$work/systemd.log"
busctl_log="$work/busctl.log"
backend_log="$work/backend.log"
hyprctl_log="$work/hyprctl.log"
notify_log="$work/notify.log"
omarchy_log="$work/omarchy.log"
out="$work/out"
err="$work/err"

home=""
backend_file=""
status=0
test_key=""
key_set=0
addon=always
key_mode=valid

reset_logs() {
    : >"$scribe_log"
    : >"$systemd_log"
    : >"$busctl_log"
    : >"$backend_log"
    : >"$hyprctl_log"
    : >"$notify_log"
    : >"$omarchy_log"
    : >"$out"
    : >"$err"
}

new_home() {
    home=$(mktemp -d "$work/home.XXXXXX")
    backend_file="$home/.config/omarchy/defaults/dictation"
    mkdir -p "${backend_file%/*}"
    printf 'elevenlabs\n' >"$backend_file"
    rm -f "$work/fcitx-restarted"
    reset_logs
}

run_installer() {
    local -a env_args=()
    if ((key_set)); then
        env_args+=(ELEVENLABS_API_KEY="$test_key")
    else
        env_args+=(-u ELEVENLABS_API_KEY)
    fi
    env_args+=(
        HOME="$home"
        XDG_CONFIG_HOME="$home/.config"
        XDG_STATE_HOME="$home/.local/state"
        PATH="$fake_bin:/usr/bin:/bin"
        SCRIBE_INSTALL_PROBE_ATTEMPTS=3
        SCRIBE_INSTALL_PROBE_DELAY=0
        SCRIBE_FAKE_SCRIBE_LOG="$scribe_log"
        SCRIBE_FAKE_SYSTEMD_LOG="$systemd_log"
        SCRIBE_FAKE_BUSCTL_LOG="$busctl_log"
        SCRIBE_FAKE_BACKEND_LOG="$backend_log"
        SCRIBE_FAKE_HYPRCTL_LOG="$hyprctl_log"
        SCRIBE_FAKE_NOTIFY_LOG="$notify_log"
        SCRIBE_FAKE_OMARCHY_LOG="$omarchy_log"
        SCRIBE_FAKE_DICTATION_FILE="$backend_file"
        SCRIBE_FAKE_FCITX_MARKER="$work/fcitx-restarted"
        SCRIBE_FAKE_ADDON="$addon"
        SCRIBE_FAKE_KEY_MODE="$key_mode"
        SCRIBE_PANEL_SOURCE="$root/share/panel"
    )
    if env "${env_args[@]}" "$installer" --no-panel "$@" >"$out" 2>"$err"; then
        status=0
    else
        status=$?
    fi
}

# --- a normal first run, including the one fcitx5 restart ------------------

new_home
addon=after-restart
key_set=1
test_key=test-key-not-printed
key_mode=valid
run_installer
[[ $status -eq 0 ]] || fail "a fresh install must succeed, got $status: $(cat "$err")"
assert_equal "test-key-not-printed" "$(cat "$home/.config/omarchy-scribe/api-key")" "the key must be installed"
assert_mode "$home/.config/omarchy-scribe/api-key" 600 "the key file must be 0600"
assert_file_contains 'inject = "auto"' "$home/.config/omarchy-scribe/config.toml" "a missing config defaults to auto"
assert_mode "$home/.config/omarchy-scribe/config.toml" 600 "the new config must be 0600"
assert_file_contains 'previous_backend=elevenlabs' "$home/.config/omarchy-scribe/installed-state" "the previous backend must be recorded"
assert_equal "scribe" "$(cat "$backend_file")" "the backend must become scribe"
assert_contains "--user enable omarchy-scribe.service" "$systemd_log" "the unit must be enabled"
assert_contains "--user restart omarchy-scribe.service" "$systemd_log" "the unit must be started"
assert_contains "--user restart omarchy-fcitx5.service" "$systemd_log" "an absent addon must trigger one fcitx5 restart"
assert_contains "verify-key" "$scribe_log" "the key must be verified before it is written"
assert_contains "restart-hyprctl" "$hyprctl_log" "a backend change must reload Hyprland"
assert_contains "Scribe is ready" "$notify_log" "a successful install must notify"
assert_contains 'https://elevenlabs.io/pricing' "$out" "the cost section must link to pricing"
assert_contains '$0.22' "$out" "the realtime price must be shown"
assert_contains '$0.20' "$out" "the batch price must be shown"
assert_contains 'Audio leaves this machine' "$out" "the privacy fact must be stated"
assert_not_contains "test-key-not-printed" "$out" "the key must never be printed"
assert_not_contains "test-key-not-printed" "$err" "the key must never reach stderr"
assert_not_contains "test-key-not-printed" "$scribe_log" "the key must never be logged"
pass "fresh install writes a 0600 key, defaults to auto, restarts fcitx5 and selects the backend"

# --- rerun is idempotent ---------------------------------------------------

config_before=$(sha256sum "$home/.config/omarchy-scribe/config.toml")
key_before=$(sha256sum "$home/.config/omarchy-scribe/api-key")
reset_logs
run_installer
[[ $status -eq 0 ]] || fail "a rerun must succeed, got $status: $(cat "$err")"
assert_equal "$config_before" "$(sha256sum "$home/.config/omarchy-scribe/config.toml")" "a rerun must not rewrite the config"
assert_equal "$key_before" "$(sha256sum "$home/.config/omarchy-scribe/api-key")" "a rerun must not rewrite the same key"
assert_file_contains 'previous_backend=elevenlabs' "$home/.config/omarchy-scribe/installed-state" "a rerun must keep the original previous backend"
[[ ! -s $backend_log ]] || fail "a rerun must not churn the backend: $(cat "$backend_log")"
pass "a rerun keeps the config, key and original backend without selecting again"

# --- --yes still writes the default auto -----------------------------------

new_home
addon=always
key_set=1
test_key=yes-key
key_mode=valid
run_installer --yes
[[ $status -eq 0 ]] || fail "--yes with a key must succeed, got $status: $(cat "$err")"
assert_file_contains 'inject = "auto"' "$home/.config/omarchy-scribe/config.toml" "--yes must write auto by default"
pass "--yes with a key writes auto without prompting"

# --- --yes with no key fails and does not prompt ---------------------------

new_home
addon=always
key_set=0
run_installer --yes
[[ $status -ne 0 ]] || fail "--yes without a key must fail"
[[ ! -e $home/.config/omarchy-scribe/api-key ]] || fail "--yes without a key must not create a key file"
assert_contains "no API key found" "$err" "the no-key error must name the problem"
pass "--yes without a key fails before writing anything"

# --- invalid key changes nothing -------------------------------------------

new_home
addon=always
key_set=1
test_key=bad-key-not-printed
key_mode=invalid
run_installer
[[ $status -ne 0 ]] || fail "an invalid key must fail"
[[ ! -e $home/.config/omarchy-scribe/api-key ]] || fail "an invalid key must not be written"
[[ ! -e $home/.config/omarchy-scribe/config.toml ]] || fail "an invalid key must not create a config"
[[ ! -e $home/.config/omarchy-scribe/installed-state ]] || fail "an invalid key must not record install state"
assert_equal "elevenlabs" "$(cat "$backend_file")" "an invalid key must not change the backend"
assert_equal "1" "$(grep -c 'invalid_api_key' "$err")" "the server reason must be printed once"
assert_not_contains "bad-key-not-printed" "$err" "the rejected key must not be printed"
assert_not_contains "--user enable omarchy-scribe.service" "$systemd_log" "an invalid key must not enable the unit"
pass "an invalid key prints the server reason once and changes nothing"

# --- hidden prompt path ----------------------------------------------------

new_home
addon=always
key_set=0
key_mode=valid
printf 'prompt-key\n' >"$work/key-input"
run_installer <"$work/key-input"
[[ $status -eq 0 ]] || fail "the prompt path must succeed, got $status: $(cat "$err")"
assert_equal "prompt-key" "$(cat "$home/.config/omarchy-scribe/api-key")" "the prompted key must be written"
assert_contains "hidden prompt" "$out" "the installer must say where the key came from"
pass "a key entered at the hidden prompt is verified and written"

# --- existing key file is reused and tightened ------------------------------

new_home
addon=always
key_set=0
mkdir -p "$home/.config/omarchy-scribe"
printf 'existing-key\n' >"$home/.config/omarchy-scribe/api-key"
chmod 0644 "$home/.config/omarchy-scribe/api-key"
run_installer
[[ $status -eq 0 ]] || fail "an existing key file must be reused, got $status: $(cat "$err")"
assert_equal "existing-key" "$(cat "$home/.config/omarchy-scribe/api-key")" "the existing key must be preserved"
assert_mode "$home/.config/omarchy-scribe/api-key" 600 "an existing loose key must be tightened to 0600"
pass "an existing key file is reused and its mode tightened"

# --- an existing config is never clobbered ---------------------------------

new_home
addon=always
key_set=1
test_key=config-key
mkdir -p "$home/.config/omarchy-scribe"
printf '# hand written\ninject = "deferred"\nkeep_audio = true\n' >"$home/.config/omarchy-scribe/config.toml"
cp "$home/.config/omarchy-scribe/config.toml" "$work/config-before"
run_installer --inject live
[[ $status -eq 0 ]] || fail "an existing config must not abort the install, got $status: $(cat "$err")"
cmp -s "$work/config-before" "$home/.config/omarchy-scribe/config.toml" ||
    fail "an existing config must be byte-identical"
assert_contains "was not applied" "$err" "an existing config must make the ignored override explicit"
pass "an existing config is preserved byte-for-byte"

# --- explicit modes --------------------------------------------------------

new_home
addon=always
key_set=1
test_key=live-key
run_installer --inject live
[[ $status -eq 0 ]] || fail "live with the addon must succeed, got $status: $(cat "$err")"
assert_file_contains 'inject = "live"' "$home/.config/omarchy-scribe/config.toml" "explicit live must be written"
pass "explicit live is written when the addon is loaded"

new_home
addon=never
key_set=1
test_key=deferred-key
run_installer --yes --inject deferred
[[ $status -eq 0 ]] || fail "deferred must not need the addon, got $status: $(cat "$err")"
assert_file_contains 'inject = "deferred"' "$home/.config/omarchy-scribe/config.toml" "explicit deferred must be written"
pass "explicit deferred works without the live addon"

new_home
addon=never
key_set=1
test_key=auto-no-addon-key
key_mode=valid
run_installer --yes
[[ $status -eq 0 ]] || fail "auto without the addon must still install, got $status: $(cat "$err")"
assert_file_contains 'inject = "auto"' "$home/.config/omarchy-scribe/config.toml" "auto must stay auto when the addon is absent"
assert_contains "not loaded" "$out" "the missing addon must be reported"
assert_equal "scribe" "$(cat "$backend_file")" "auto without the addon must still select the backend"
pass "auto without the addon stays auto and does not pretend live works"

new_home
addon=never
key_set=1
test_key=live-missing-key
run_installer --inject live
[[ $status -ne 0 ]] || fail "explicit live without the addon must fail"
[[ ! -e $home/.config/omarchy-scribe/api-key ]] || fail "a refused live install must not write the key"
[[ ! -e $home/.config/omarchy-scribe/config.toml ]] || fail "a refused live install must not write a config"
assert_equal "elevenlabs" "$(cat "$backend_file")" "a refused live install must not change the backend"
assert_contains "live typing needs" "$err" "the refusal must explain the missing addon"
assert_not_contains "--user enable omarchy-scribe.service" "$systemd_log" "a refused live install must not enable the unit"
pass "explicit live refuses when the addon is absent and changes nothing"

# --- the bar widget is copied only when asked ------------------------------

new_home
addon=always
key_set=1
test_key=panel-key
key_mode=valid
run_installer --panel --yes
[[ $status -eq 0 ]] || fail "an explicit panel install must succeed, got $status: $(cat "$err")"
assert_file_contains '"id": "scribe.panel"' "$home/.config/omarchy/plugins/scribe.panel/manifest.json" "the panel manifest must be installed"
[[ -f $home/.config/omarchy/plugins/scribe.panel/BarWidget.qml ]] || fail "the panel QML must be installed"
[[ -f $home/.config/omarchy/plugins/scribe.panel/i18n/en.json ]] || fail "the panel translations must be installed"
assert_contains "plugin enable scribe.panel" "$omarchy_log" "an explicit panel install must enable the plugin"
assert_contains "bar put scribe.panel --section right" "$omarchy_log" "an explicit panel install must place the widget"
assert_contains "bar move scribe.panel --section right" "$omarchy_log" "an explicit panel install must move it to the right section"
pass "explicit --panel installs the bar widget into the user's plugin directory"

printf 'all installer tests passed\n'
