# Called before starting the private Xvfb server. Pass only the host size
# to the preview. The desktop validates it and honors manual settings first.
vetrune_host_resolution() {
    if [ -n "${DISPLAY:-}" ] && command -v xrandr >/dev/null 2>&1; then
        size=$(LC_ALL=C xrandr --current 2>/dev/null | awk '
            $2 == "connected" {
                mode = ($3 == "primary" ? $4 : $3)
                if (mode !~ /^[0-9]+x[0-9]+[+-]/) next
                sub(/[+-].*/, "", mode)
                if ($3 == "primary") { print mode; found=1; exit }
                if (!first) first=mode
            }
            END { if (!found && first) print first }
        ')
        if [ -n "$size" ]; then printf '%s\n' "$size"; return; fi
    fi
    # A Wayland-only host may have no XRandR. Prefer the internal panel.
    for connector in /sys/class/drm/card*-eDP-* /sys/class/drm/card*-LVDS-* /sys/class/drm/card*-*; do
        [ -r "$connector/status" ] && [ -r "$connector/modes" ] || continue
        IFS= read -r state < "$connector/status" || continue
        [ "$state" = connected ] || continue
        IFS= read -r size < "$connector/modes" || continue
        case "$size" in *x*) printf '%s\n' "$size"; return ;; esac
    done
    return 0
}

if [ -z "${VETRUNE_HOST_RESOLUTION:-}" ]; then
    VETRUNE_HOST_RESOLUTION=$(vetrune_host_resolution)
fi
export VETRUNE_HOST_RESOLUTION
