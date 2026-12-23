# Sourced by linux-native.sh. Keep the user's activation bus exclusive to a
# real login. A nested preview must never reconfigure another desktop.
unset VETRUNE_SYSTEMD_SESSION
if [ "${VETRUNE_LOGIN_SESSION:-}" = 1 ] && [ -z "${VETRUNE_LIVE_STARTED:-}" ] &&
    [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -S "$XDG_RUNTIME_DIR/bus" ] &&
    command -v systemctl >/dev/null && command -v dbus-update-activation-environment >/dev/null; then
    user_bus="unix:path=$XDG_RUNTIME_DIR/bus"
    if DBUS_SESSION_BUS_ADDRESS=$user_bus systemctl --user show-environment >/dev/null 2>&1 &&
        ! DBUS_SESSION_BUS_ADDRESS=$user_bus systemctl --user is-active --quiet graphical-session.target; then
        export DBUS_SESSION_BUS_ADDRESS="$user_bus" VETRUNE_SYSTEMD_SESSION=1
    fi
fi

stop_vetrune_session() {
    [ "${VETRUNE_SYSTEMD_SESSION:-}" = 1 ] || return 0
    # Do not clear another login's environment on initialization failure.
    systemctl --user show-environment | grep -Fxq "VETRUNE_SOCKET=$1/control" || return 0
    systemctl --user stop vetrune-session.target || true
    if [ -f "$1/proxy-applied" ]; then
        # Restore the login environment without putting proxy values in argv.
        for proxy_key in http_proxy HTTP_PROXY https_proxy HTTPS_PROXY all_proxy ALL_PROXY no_proxy NO_PROXY; do
            if printenv "$proxy_key" >/dev/null; then
                dbus-update-activation-environment --systemd "$proxy_key" || true
            else
                dbus-update-activation-environment "$proxy_key=" || true
                systemctl --user unset-environment "$proxy_key" || true
            fi
        done
    fi
    # D-Bus cannot remove activation keys. Clear the stale addresses first.
    dbus-update-activation-environment WAYLAND_DISPLAY= DISPLAY= XAUTHORITY= \
        XDG_CURRENT_DESKTOP= XDG_SESSION_TYPE= VETRUNE_SOCKET= \
        QT_QPA_PLATFORM= ELECTRON_OZONE_PLATFORM_HINT= || true
    systemctl --user unset-environment WAYLAND_DISPLAY DISPLAY XAUTHORITY \
        XDG_CURRENT_DESKTOP XDG_SESSION_TYPE VETRUNE_SOCKET \
        QT_QPA_PLATFORM ELECTRON_OZONE_PLATFORM_HINT || true
}
