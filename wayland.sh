set -eu
export LANG="${LANG:-C.UTF-8}"
mkdir -p -m 700 "$XDG_RUNTIME_DIR"
rm -f "$VETRUNE_SOCKET" "$XDG_RUNTIME_DIR/vetrune-layers" "$XDG_RUNTIME_DIR/vetrune-host-gpu"
# The Docker entrypoint owns display :99. A stopped Xvfb can leave a
# stale socket and PID lock that match a new process on container restart.
if { [ "$$" = 1 ] || [ "${PPID:-}" = 1 ]; } && [ -e /.dockerenv ] && ! xdpyinfo -display :99 >/dev/null 2>&1; then
    rm -f /tmp/.X99-lock /tmp/.X11-unix/X99
fi
if [ -n "${VETRUNE_RESOLUTION:-}" ]; then export VETRUNE_RESOLUTION_OVERRIDE=1; fi
VETRUNE_RESOLUTION=$(desktop --print-resolution)
export VETRUNE_RESOLUTION
Xvfb :99 -screen 0 "${VETRUNE_RESOLUTION}x24" -noreset -nolisten tcp &
xvfb_pid=$!
until xdpyinfo -display :99 >/dev/null 2>&1; do
    kill -0 "$xvfb_pid" 2>/dev/null || exit 1
    sleep .1
done
desktop --sync-xvfb || echo "Warning: Xvfb output mode unchanged" >&2
# This dedicated Xvfb has no X11 window manager. Let x11vnc use XFixes
# immediately so the Wayland compositor's cursor reaches the VNC client.
X11VNC_AVOID_WINDOWS=never x11vnc -localhost -display :99 -forever -shared -nopw \
    -cursor most -cursor_drag -rfbport 5900 &
vetrune-vnc &
bridge_pid=$!
vetrune-vnc --wait-ready
kill -0 "$bridge_pid" 2>/dev/null || exit 1
cd "$HOME"
mkdir -p Desktop Documents Downloads Pictures Movies Music Public Applications .local/share/Trash/files .local/share/Trash/info
if test "${MAC_FONTS:-0}" = 1; then
  for i in $(seq 1 300); do test -f /usr/local/share/fonts/custom/.ready && break; sleep .1; done
fi
mkdir -p .config/vetrune .config/foot
MONO_FONT="JetBrains Mono"
if test -f /usr/local/share/fonts/custom/Mono.ttf; then MONO_FONT=$(fc-scan --format "%{family[0]}\n" /usr/local/share/fonts/custom/Mono.ttf | sed -n '1p'); fi
test -e .config/foot/foot.ini || printf "[main]\nfont=%s:size=11\n" "$MONO_FONT" > .config/foot/foot.ini
(xdotool search --sync --name "Vetrune Wayland" windowfocus) &
exec sh /usr/local/share/vetrune/gtk/session.sh dbus-run-session -- sh -c '
    if [ ! -S "$XDG_RUNTIME_DIR/pipewire-0" ] && command -v pipewire >/dev/null; then
        pipewire &
        if command -v wireplumber >/dev/null; then wireplumber & fi
    fi
    exec vetrune-compositor
'
