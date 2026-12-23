#!/bin/sh
# Docker desktop + native presentation. Existing compose profiles remain independent.
set -eu
cd "$(dirname "$0")"
mode=${1:-run}
case "$mode" in run|--attach|--adapters|--login-preview) ;; *)
    echo "Usage: $0 [--attach|--adapters|--login-preview]" >&2
    exit 2 ;;
esac
export VETRUNE_PROJECT=${VETRUNE_PROJECT:-vetrune-gpu}
export VETRUNE_PORT=${VETRUNE_PORT:-6085}
export VETRUNE_HARDWARE=${VETRUNE_HARDWARE:-1}
export VETRUNE_LANGUAGE=${VETRUNE_LANGUAGE:-ru}
export VETRUNE_CONTAINER=${VETRUNE_CONTAINER:-$VETRUNE_PROJECT-wayland-1}
case "$(uname -s)" in
    Darwin) compose=compose.mac.yaml ;;
    Linux) compose=compose.wayland.yaml ;;
    *) echo "This viewer requires macOS or Linux" >&2; exit 1 ;;
esac
cargo build --manifest-path viewer/Cargo.toml --locked --release
viewer=viewer/target/release/vetrune-viewer
if [ "$mode" = --adapters ]; then exec "$viewer" --adapters; fi
if [ "$mode" != --attach ]; then
    if [ "$compose" = compose.mac.yaml ]; then ./mac.sh
    else
        . ./share/vetrune/host-display.sh
        docker compose -p "$VETRUNE_PROJECT" -f "$compose" up -d --build
    fi
fi
if [ "$mode" = --login-preview ]; then
    docker exec -d "$VETRUNE_CONTAINER" sh -ec '
        for i in $(seq 1 150); do
            for path in "$XDG_RUNTIME_DIR"/wayland-*; do
                if test -S "$path" && test -S "$VETRUNE_SOCKET"; then
                    export WAYLAND_DISPLAY="${path##*/}" TZ=MSK-3
                    unset DISPLAY
                    sleep 1
                    exec desktop --greeter-preview
                fi
            done
            sleep .1
        done
        exit 1'
fi
echo "After closing the native viewer, noVNC is available on 127.0.0.1:$VETRUNE_PORT"
exec "$viewer"
