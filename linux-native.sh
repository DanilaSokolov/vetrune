#!/bin/sh
# Run the Linux DE in a host window, through the native viewer, or directly on
# a Linux DRM/KMS device. The DRM path is intended for a physical VT.
#
# Only the two preview paths use a private Xvfb/Wayland session.
# The viewer remains on the user's real display and uses desktop --relay to
# forward pointer and keyboard events to that private X server.
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
BUILD_ROOT=$SCRIPT_DIR
# A staged tree includes bin/ but no Cargo workspace.
if [ -z "${VETRUNE_BIN_DIR:-}" ] && [ ! -f "$SCRIPT_DIR/Cargo.toml" ] && [ -x "$SCRIPT_DIR/bin/vetrune-compositor" ]; then
    export VETRUNE_BIN_DIR="$SCRIPT_DIR/bin"
fi
export VETRUNE_THEME_DIR="${VETRUNE_THEME_DIR:-$SCRIPT_DIR/themes}"
export VETRUNE_FONT_DIR="${VETRUNE_FONT_DIR:-$SCRIPT_DIR/local-fonts}"
MODE=window
case "${1:-}" in
    --tty)
        MODE=tty
        shift
        ;;
    --drm)
        MODE=drm
        shift
        ;;
esac
if [ "$#" -ne 0 ]; then
    echo "usage: $0 [--tty|--drm]" >&2
    exit 2
fi

if [ "$MODE" != window ] && { [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${DISPLAY:-}" ]; }; then
    echo "Use --tty or --drm only from a physical Linux VT outside a graphical session." >&2
    exit 2
fi
if [ "$MODE" = tty ] && ! command -v cage >/dev/null 2>&1; then
    echo "linux-native.sh: --tty is experimental and requires cage" >&2
    exit 127
fi
if [ "$MODE" = drm ] && [ "$(id -u)" -eq 0 ]; then
    echo "linux-native.sh: --drm must run from the logged-in VT user session" >&2
    exit 1
fi

need_command() {
    if ! command -v "$1" >/dev/null 2>&1; then
        echo "linux-native.sh: required command not found: $1" >&2
        exit 127
    fi
}

link_apps() {
    app_bin_dir=$1
    ln -s "$DESKTOP_BIN" "$app_bin_dir/desktop"
    for app in vetrune-files vetrune-settings vetrune-terminal vetrune-apps vetrune-store vetrune-editor vetrune-monitor vetrune-calendar vetrune-notes vetrune-mail vetrune-print vetrune-teleport; do
        ln -s "$DESKTOP_BIN" "$app_bin_dir/$app"
    done
}

[ "$(uname -s)" = Linux ] || { echo "Linux is required. Use ./gpu.sh on macOS." >&2; exit 1; }
if [ "$MODE" != window ] && [ -z "${VETRUNE_LIVE_STARTED:-}" ]; then
    ulimit -c 0
    export VETRUNE_LOGIN_SESSION=1
fi
if [ "$MODE" = tty ]; then
    export VETRUNE_FULLSCREEN=1
    export VETRUNE_CAGE_SESSION=1
    exec cage -s -- "$SCRIPT_DIR/linux-native.sh"
fi
if [ "$MODE" = drm ] && [ ! -d /dev/dri ]; then
    echo "linux-native.sh: no /dev/dri devices. Use --drm on a physical Linux VT with a KMS driver." >&2
    exit 1
fi
if [ "$MODE" = drm ] && [ -n "${VETRUNE_DRM_DEVICE:-}" ] && [ ! -e "$VETRUNE_DRM_DEVICE" ]; then
    echo "linux-native.sh: DRM device does not exist: $VETRUNE_DRM_DEVICE" >&2
    exit 1
fi

if [ "$MODE" = window ] && [ "${VETRUNE_CAGE_SESSION:-}" != 1 ]; then
    unset VETRUNE_LOGIN_SESSION
fi
unset VETRUNE_CAGE_SESSION
. "$SCRIPT_DIR/share/vetrune/session-bus.sh"

run_drm() {
    need_command mktemp

    if [ -n "${VETRUNE_DRM_DEVICE:-}" ]; then
        case "$VETRUNE_DRM_DEVICE" in
            /dev/dri/card[0-9]*) ;;
            *) echo "linux-native.sh: VETRUNE_DRM_DEVICE must be /dev/dri/cardN" >&2; exit 2 ;;
        esac
    fi
    if [ -n "${VETRUNE_DRM_CONNECTOR:-}" ]; then
        case "$VETRUNE_DRM_CONNECTOR" in
            *[!A-Za-z0-9._-]*) echo "linux-native.sh: invalid VETRUNE_DRM_CONNECTOR" >&2; exit 2 ;;
        esac
    fi

    DRM_TMP=$(mktemp -d "${TMPDIR:-/tmp}/vetrune-drm.XXXXXX")
    chmod 700 "$DRM_TMP"
    DRM_RUNTIME=$DRM_TMP/runtime
    DRM_BIN=$DRM_TMP/bin
    mkdir -m 700 "$DRM_RUNTIME" "$DRM_BIN"
    DRM_COMPOSITOR_PID=
    drm_cleanup() {
        if [ -n "$DRM_COMPOSITOR_PID" ] && kill -0 "-$DRM_COMPOSITOR_PID" 2>/dev/null; then
            kill -TERM "-$DRM_COMPOSITOR_PID" 2>/dev/null || true
            sleep 0.15
            kill -KILL "-$DRM_COMPOSITOR_PID" 2>/dev/null || true
        fi
        [ -n "$DRM_COMPOSITOR_PID" ] && wait "$DRM_COMPOSITOR_PID" 2>/dev/null || true
        stop_vetrune_session "$DRM_RUNTIME"
        rm -rf "$DRM_TMP"
    }
    trap drm_cleanup EXIT
    trap 'exit 130' INT TERM HUP

    link_apps "$DRM_BIN"
    drm_host_runtime=${XDG_RUNTIME_DIR:-}
    if [ -n "$drm_host_runtime" ]; then
        export PIPEWIRE_RUNTIME_DIR="${PIPEWIRE_RUNTIME_DIR:-$drm_host_runtime}"
        if [ -S "$drm_host_runtime/pulse/native" ]; then
            export PULSE_SERVER="${PULSE_SERVER:-unix:$drm_host_runtime/pulse/native}"
        fi
    fi
    export XDG_CURRENT_DESKTOP=Vetrune XDG_SESSION_TYPE=wayland
    export VETRUNE_SESSION_DIR="$DRM_RUNTIME"
    set -- "$COMPOSITOR_BIN" --drm
    if [ -z "${VETRUNE_SYSTEMD_SESSION:-}" ]; then
        export XDG_RUNTIME_DIR="$DRM_RUNTIME"
        set -- dbus-run-session -- "$@"
    fi
    export VETRUNE_SOCKET="$DRM_RUNTIME/control"
    export XDG_DATA_DIRS="$SCRIPT_DIR/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
    export VETRUNE_HARDWARE=1 VETRUNE_NATIVE_DISPLAYS=1
    unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET GDK_BACKEND VETRUNE_RELAY
    if [ -z "${VETRUNE_RESOLUTION:-}" ]; then
        unset VETRUNE_RESOLUTION VETRUNE_RESOLUTION_OVERRIDE
    fi
    PATH="$DRM_BIN:$PATH" \
        setsid sh "$SCRIPT_DIR/share/vetrune/gtk/session.sh" "$@" >"$DRM_TMP/compositor.log" 2>&1 &
    DRM_COMPOSITOR_PID=$!
    drm_status=0
    wait "$DRM_COMPOSITOR_PID" || drm_status=$?
    if [ "$drm_status" -eq 0 ]; then
        grep '^Vetrune ' "$DRM_TMP/compositor.log" >&2 || true
        return 0
    fi
    cat "$DRM_TMP/compositor.log" >&2 || true
    # Only fall back to a second session on initialization failure.
    [ ! -e "$DRM_RUNTIME/session-ready" ] || return 75
    return "$drm_status"
}
need_command dbus-run-session
need_command setsid
if [ "$MODE" != drm ]; then
    need_command timeout
    need_command xdotool
    need_command Xvfb
    need_command xauth
    need_command od
    need_command tr
fi

if [ -n "${VETRUNE_BIN_DIR:-}" ]; then
    BIN_DIR=$VETRUNE_BIN_DIR
    case "$BIN_DIR" in
        /*) ;;
        *) echo "linux-native.sh: VETRUNE_BIN_DIR must be absolute" >&2; exit 2 ;;
    esac
    DESKTOP_BIN=$BIN_DIR/desktop
    COMPOSITOR_BIN=$BIN_DIR/vetrune-compositor
    VIEWER_BIN=$BIN_DIR/vetrune-viewer
else
    need_command cargo
    cargo build --release --locked --manifest-path "$BUILD_ROOT/Cargo.toml"
    if [ "$MODE" = drm ]; then
        cargo build --release --locked --features drm --manifest-path "$BUILD_ROOT/compositor/Cargo.toml"
    else
        cargo build --release --locked --manifest-path "$BUILD_ROOT/compositor/Cargo.toml"
        cargo build --release --locked --manifest-path "$BUILD_ROOT/viewer/Cargo.toml"
    fi
    DESKTOP_BIN=$BUILD_ROOT/target/release/desktop
    COMPOSITOR_BIN=$BUILD_ROOT/compositor/target/release/vetrune-compositor
    VIEWER_BIN=$BUILD_ROOT/viewer/target/release/vetrune-viewer
fi

set -- "$DESKTOP_BIN" "$COMPOSITOR_BIN"
[ "$MODE" = drm ] || set -- "$@" "$VIEWER_BIN"
for binary do
    if [ ! -x "$binary" ]; then
        echo "linux-native.sh: executable not found: $binary" >&2
        exit 1
    fi
done

if [ "$MODE" = drm ]; then
    run_drm
    exit $?
fi

# Do not export private display variables. This preserves the host's display
# variables for the native viewer.
TMP_ROOT=$(mktemp -d "${TMPDIR:-/tmp}/vetrune-native.XXXXXX")
chmod 700 "$TMP_ROOT"
RUNTIME=$TMP_ROOT/runtime
PRIVATE_BIN=$TMP_ROOT/bin
AUTH=$TMP_ROOT/Xauthority
mkdir -m 700 "$RUNTIME" "$PRIVATE_BIN"
touch "$AUTH"
chmod 600 "$AUTH"

XVFB_PID=
COMPOSITOR_PID=
VIEWER_PID=
cleaned=0
cleanup() {
    [ "$cleaned" -eq 1 ] && return
    cleaned=1
    trap - EXIT INT TERM HUP
    if [ -n "$COMPOSITOR_PID" ] && kill -0 "-$COMPOSITOR_PID" 2>/dev/null; then
        kill -TERM "-$COMPOSITOR_PID" 2>/dev/null || true
        sleep 0.15
        kill -KILL "-$COMPOSITOR_PID" 2>/dev/null || true
    fi
    if [ -n "$VIEWER_PID" ] && kill -0 "$VIEWER_PID" 2>/dev/null; then
        kill -TERM "-$VIEWER_PID" 2>/dev/null || kill -TERM "$VIEWER_PID" 2>/dev/null || true
        sleep 0.1
        kill -KILL "-$VIEWER_PID" 2>/dev/null || true
    fi
    if [ -n "$XVFB_PID" ] && kill -0 "$XVFB_PID" 2>/dev/null; then
        kill -TERM "-$XVFB_PID" 2>/dev/null || kill -TERM "$XVFB_PID" 2>/dev/null || true
        sleep 0.1
        kill -KILL "-$XVFB_PID" 2>/dev/null || kill -KILL "$XVFB_PID" 2>/dev/null || true
    fi
    [ -n "$VIEWER_PID" ] && wait "$VIEWER_PID" 2>/dev/null || true
    [ -n "$COMPOSITOR_PID" ] && wait "$COMPOSITOR_PID" 2>/dev/null || true
    [ -n "$XVFB_PID" ] && wait "$XVFB_PID" 2>/dev/null || true
    stop_vetrune_session "$RUNTIME"
    rm -rf "$TMP_ROOT"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

display_number=${VETRUNE_X_DISPLAY:-99}
case "$display_number" in
    *[!0-9]*|'') echo "linux-native.sh: VETRUNE_X_DISPLAY must be numeric" >&2; exit 2 ;;
esac
while [ -e "/tmp/.X11-unix/X$display_number" ] || [ -e "$TMP_ROOT/display-$display_number" ]; do
    display_number=$((display_number + 1))
done
touch "$TMP_ROOT/display-$display_number"
XVFB_DISPLAY=:$display_number

COOKIE=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
printf "add %s MIT-MAGIC-COOKIE-1 %s\n" "$XVFB_DISPLAY" "$COOKIE" | xauth -q -f "$AUTH"
unset COOKIE

. "$SCRIPT_DIR/share/vetrune/host-display.sh"
if [ -n "${VETRUNE_RESOLUTION:-}" ]; then export VETRUNE_RESOLUTION_OVERRIDE=1; fi
VETRUNE_RESOLUTION=$("$DESKTOP_BIN" --print-resolution)
export VETRUNE_RESOLUTION
setsid Xvfb "$XVFB_DISPLAY" -screen 0 "${VETRUNE_RESOLUTION}x24" -nolisten tcp -auth "$AUTH" \
    >"$TMP_ROOT/xvfb.log" 2>&1 &
XVFB_PID=$!
for _ in $(seq 1 600); do
    if [ -S "/tmp/.X11-unix/X$display_number" ]; then
        break
    fi
    if ! kill -0 "$XVFB_PID" 2>/dev/null; then
        echo "linux-native.sh: Xvfb failed to start" >&2
        cat "$TMP_ROOT/xvfb.log" >&2 || true
        exit 1
    fi
    sleep 0.05
done
if [ ! -S "/tmp/.X11-unix/X$display_number" ]; then
    echo "linux-native.sh: timed out waiting for $XVFB_DISPLAY" >&2
    cat "$TMP_ROOT/xvfb.log" >&2 || true
    exit 1
fi

link_apps "$PRIVATE_BIN"

# Keep the real user's audio sockets accessible inside the private Wayland runtime.
if [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    export PIPEWIRE_RUNTIME_DIR="${PIPEWIRE_RUNTIME_DIR:-$XDG_RUNTIME_DIR}"
    if [ -S "$XDG_RUNTIME_DIR/pulse/native" ]; then
        export PULSE_SERVER="${PULSE_SERVER:-unix:$XDG_RUNTIME_DIR/pulse/native}"
    fi
fi
export XDG_CURRENT_DESKTOP=Vetrune
export XDG_DATA_DIRS="$SCRIPT_DIR/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
set -- "$COMPOSITOR_BIN"
session_runtime=$RUNTIME
if [ -n "${VETRUNE_SYSTEMD_SESSION:-}" ]; then
    session_runtime=$XDG_RUNTIME_DIR
else
    set -- dbus-run-session -- "$@"
fi
PATH="$PRIVATE_BIN:$PATH" \
DISPLAY="$XVFB_DISPLAY" \
XAUTHORITY="$AUTH" \
XDG_RUNTIME_DIR="$session_runtime" \
VETRUNE_SESSION_DIR="$RUNTIME" \
XDG_SESSION_TYPE=wayland \
VETRUNE_SOCKET="$RUNTIME/control" \
env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u GDK_BACKEND setsid sh "$SCRIPT_DIR/share/vetrune/gtk/session.sh" "$@" >"$TMP_ROOT/compositor.log" 2>&1 &
COMPOSITOR_PID=$!

for _ in $(seq 1 1200); do
    if [ -S "$RUNTIME/vetrune-layers" ]; then
        break
    fi
    if ! kill -0 "$COMPOSITOR_PID" 2>/dev/null; then
        echo "linux-native.sh: compositor failed to start" >&2
        cat "$TMP_ROOT/compositor.log" >&2 || true
        exit 1
    fi
    sleep 0.05
done
if [ ! -S "$RUNTIME/vetrune-layers" ]; then
    echo "linux-native.sh: timed out waiting for compositor relay" >&2
    cat "$TMP_ROOT/compositor.log" >&2 || true
    exit 1
fi

# The X server is only a private input endpoint. Give the Smithay window
# keyboard focus before accepting events from the host viewer.
DISPLAY="$XVFB_DISPLAY" XAUTHORITY="$AUTH" timeout 60 xdotool search --sync --name "Vetrune Wayland" windowfocus || {
    cat "$TMP_ROOT/compositor.log" >&2
    exit 1
}
export VETRUNE_HARDWARE=${VETRUNE_HARDWARE:-1}
export VETRUNE_RELAY="$DESKTOP_BIN"
export VETRUNE_RELAY_DISPLAY="$XVFB_DISPLAY"
export VETRUNE_RELAY_RUNTIME="$RUNTIME"
export VETRUNE_RELAY_XAUTHORITY="$AUTH"
setsid "$VIEWER_BIN" &
VIEWER_PID=$!
wait "$VIEWER_PID"
