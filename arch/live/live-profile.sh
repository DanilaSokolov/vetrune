# Login shell of the unprivileged Vetrune Live user. Keep a VT on failure.
if [ "$(tty 2>/dev/null)" = /dev/tty1 ] && [ -z "${VETRUNE_LIVE_STARTED:-}" ]; then
    export VETRUNE_LIVE_STARTED=1 VETRUNE_LANGUAGE=ru WLR_RENDERER_ALLOW_SOFTWARE=1
    has_render_node() {
        for node in /dev/dri/renderD*; do
            [ -c "$node" ] && [ -r "$node" ] && [ -w "$node" ] && return 0
        done
        return 1
    }
    if ! has_render_node; then
        export WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
    fi
    mkdir -p "$HOME/Desktop" "$HOME/Downloads" "$HOME/Documents"
    echo 'Starting Vetrune Desktop...'
    # Prefer the native DRM/KMS compositor when the live kernel exposes a
    # graphics card. This gives the live installer the same path as an
    # installed system. QEMU and software-only machines fall back to Cage.
    if [ -d /dev/dri ] && /usr/bin/vetrune-desktop --drm 2>"$HOME/vetrune-drm.log"; then
        exit 0
    fi
    if [ -s "$HOME/vetrune-drm.log" ]; then
        tail -n 20 "$HOME/vetrune-drm.log"
    fi
    /usr/bin/vetrune-desktop --tty --software 2>"$HOME/vetrune.log" || {
        tail -n 20 "$HOME/vetrune.log"
        echo 'Vetrune closed. Starting the installer directly...'
        # Let the user read startup diagnostics before switching displays.
        sleep 12
        WLR_RENDERER=pixman cage -s -- /usr/lib/vetrune/bin/desktop --arch-install
    }
fi
