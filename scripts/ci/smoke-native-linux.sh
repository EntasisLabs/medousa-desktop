#!/usr/bin/env bash
# Verify the extracted package. All input and captures target a new Xvfb display.
set -euo pipefail
if [[ ${1:-} != --session ]]; then
    [[ $# == 2 ]] || { echo "usage: $0 ARCHIVE EVIDENCE_DIR" >&2; exit 2; }
    archive=$(realpath -- "$1")
    mkdir -p -- "$2"
    evidence=$(realpath -- "$2")
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    (cd -- "$(dirname -- "$archive")"; sha256sum -c -- "$(basename -- "$archive").sha256")
    tar -xzf "$archive" -C "$work"
    apps=("$work"/Medousa-*/medousa-native)
    [[ ${#apps[@]} == 1 && -x ${apps[0]} ]]
    mkdir -m700 "$work"/{home,config,cache,share,run,data}
    # Don't inherit the real display, session bus, profile, proxy, or Medousa overrides.
    vulkan=()
    if [[ -n ${VK_DRIVER_FILES:-} ]]; then vulkan=("VK_DRIVER_FILES=$VK_DRIVER_FILES"); fi
    env -i PATH="$PATH" LANG=C.UTF-8 HOME="$work/home" XDG_CONFIG_HOME="$work/config" \
        XDG_CACHE_HOME="$work/cache" XDG_DATA_HOME="$work/share" XDG_RUNTIME_DIR="$work/run" \
        MEDOUSA_DATA_DIR="$work/data" GDK_BACKEND=x11 GIO_USE_VFS=local NO_AT_BRIDGE=1 \
        XDG_CURRENT_DESKTOP=MedousaSmoke LIBGL_ALWAYS_SOFTWARE=1 "${vulkan[@]}" \
        timeout 180s xvfb-run -a -s '-screen 0 1280x900x24 -dpi 96 -nolisten tcp' \
        dbus-run-session -- "$0" --session "${apps[0]}" "$work" "$evidence"
    exit
fi
shift
binary=$1; work=$2; evidence=$3
[[ -n ${DISPLAY:-} && -n ${XAUTHORITY:-} && -n ${DBUS_SESSION_BUS_ADDRESS:-} && $HOME == "$work/home" ]]
umask 077
python3 "$(dirname -- "$0")/linux-web-fixture.py" "$work" > "$evidence/http.log" 2>&1 &
server=$!
app=''
cleanup() {
    if [[ -n $app ]]; then kill "$app" 2>/dev/null || :; wait "$app" 2>/dev/null || :; fi
    kill "$server" 2>/dev/null || :
    wait "$server" 2>/dev/null || :
}
trap cleanup EXIT
for _ in {1..100}; do [[ -s $work/url ]] && break; sleep .05; done
origin=$(cat "$work/url")
"$binary" > "$evidence/app.log" 2>&1 & app=$!
window=''
for _ in {1..150}; do
    kill -0 "$app"
    window=$(xdotool search --onlyvisible --pid "$app" --name '^Medousa$' | head -1) || :
    [[ -n $window ]] && break
    sleep .2
done
[[ -n $window ]]
xdotool windowmove "$window" 0 0 windowsize "$window" 1200 850 windowfocus "$window"
click() { xdotool mousemove "$1" "$2" click 1 mousemove 1070 45; }
capture() { import -window root "$1"; }
await_text() {
    local image=$1 rendered text matches
    shift
    for _ in {1..25}; do
        kill -0 "$app"
        capture "$evidence/$image.png"
        if rendered=$(tesseract "$evidence/$image.png" stdout --psm 11 2>/dev/null); then
            matches=1
            for text in "$@"; do
                if ! grep -Fi -- "$text" <<< "$rendered" >/dev/null; then matches=0; break; fi
            done
            if (( matches )); then
                printf '%s: %s\n' "$image" "$*"
                return
            fi
        fi
        sleep .25
    done
    printf 'Missing rendered text in %s (expected all): %s\n' "$image" "$*" >&2
    return 1
}
await_text launch 'What are we doing'
# Fixed synthetic display size and stock profile. Native window navigation, not
# privileged automation or a browser debug endpoint.
click 38 511
sleep .7
xdotool key ctrl+l
sleep .35
xdotool type "$origin/browser"
xdotool key Return
await_text browser 'Linux Browser Fixture'
click 194 309
await_text browser-next 'Linux Browser Next'
xdotool key Escape
# Escape relinquishes native web focus. Use the RNDR back shortcut, then switch
# surfaces; the browser child must not cover the Artifacts surface.
xdotool key ctrl+bracketleft
await_text browser-back 'Linux Browser Fixture'
click 39 467
await_text artifact-list 'recent first'
click 158 248
isolation='Opaque guest; inline script verified'
await_text artifact "$isolation" 'Waiting for guest button' 'Waiting for blocked link'
click 520 300
await_text artifact-click "$isolation" 'Guest button exercised' 'Waiting for blocked link'
click 742 300
# All three markers must be on the same frame: the second handler fired and
# the same live preview (including its first-click state) survived navigation.
await_text artifact-blocked "$isolation" 'Guest button exercised' 'Blocked link exercised'
click 39 512
await_text browser-return 'Linux Browser Fixture' 'Popup timer ran'
# A user-activated target=_blank link opens an in-app tab; the timer-driven
# popup above must never reach its HTTP handler.
click 215 435
await_text browser-popup 'Linux Browser Popup'
xdotool key ctrl+shift+Tab
await_text browser-popup-return 'Linux Browser Fixture' 'Popup timer ran'
grep -Fx 'GET /popup' "$evidence/http.log" >/dev/null
grep -Fx 'GET /browser' "$evidence/http.log" >/dev/null
grep -Fx 'GET /next' "$evidence/http.log" >/dev/null
grep -Fx 'POST /v1/runtime/artifact/list-ui' "$evidence/http.log" >/dev/null
grep -Fx 'POST /v1/runtime/artifact/fetch' "$evidence/http.log" >/dev/null
if grep -E '/blocked-|Traceback|AssertionError' "$evidence/http.log"; then
    echo 'Guest crossed the fixture boundary, or fixture request failed' >&2
    exit 1
fi
printf 'PASS: package launch, browser navigation and history, artifact isolation and interaction\n'
