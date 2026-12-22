set -eu
export LANG="${LANG:-C.UTF-8}"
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
sed 's|<titleLayout>[^<]*</titleLayout>|<titleLayout>CIML</titleLayout>|; s|<applications>|<applications><application title="Desktop"><layer>below</layer><skip_taskbar>yes</skip_taskbar><skip_pager>yes</skip_pager></application>|; s|<top>0</top>|<top>32</top>|; s|<bottom>0</bottom>|<bottom>108</bottom>|' /etc/xdg/openbox/rc.xml > /tmp/desktop.xml
openbox --config-file /tmp/desktop.xml &
x11vnc -localhost -display :99 -forever -shared -nopw -rfbport 5900 &
vetrune-vnc &
bridge_pid=$!
vetrune-vnc --wait-ready
kill -0 "$bridge_pid" 2>/dev/null || exit 1
sleep 1
cd "$HOME"
mkdir -p Desktop Documents Downloads Pictures Movies Music Public Applications .local/share/Trash/files .local/share/Trash/info
exec sh /usr/local/share/vetrune/gtk/session.sh dbus-run-session -- desktop
