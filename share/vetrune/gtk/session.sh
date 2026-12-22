#!/bin/sh
# Scope the header-bar style and settings to this session's descendants.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
export XDG_DATA_DIRS="$root:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
export XDG_CONFIG_DIRS="$root/config:${XDG_CONFIG_DIRS:-/etc/xdg}"
export GTK_CSD=1
# Let GTK own the only title bar. Firefox's integrated tab strip otherwise
# draws its own window buttons, outside the GTK window-control theme.
export MOZ_GTK_TITLEBAR_DECORATION="${MOZ_GTK_TITLEBAR_DECORATION:-none}"
export QT_QPA_PLATFORM="${QT_QPA_PLATFORM:-wayland;xcb}"
export ELECTRON_OZONE_PLATFORM_HINT="${ELECTRON_OZONE_PLATFORM_HINT:-auto}"
if [ -n "${VETRUNE_GTK_THEME:-}" ]; then export GTK_THEME="$VETRUNE_GTK_THEME"; fi
# GTK's Wayland backend may read the WM layout from GSettings instead
# of gtk/settings.ini. Override just its default in a private schema,
# without writing to the user's dconf database.
base=/usr/share/glib-2.0/schemas
wm=org.gnome.desktop.wm.preferences.gschema.xml
if [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -r "$base/$wm" ] && command -v glib-compile-schemas >/dev/null; then
    data=$(mktemp -d "${VETRUNE_SESSION_DIR:-$XDG_RUNTIME_DIR}/vetrune-gtk.XXXXXX")
    schemas=$data/glib-2.0/schemas
    mkdir -p "$schemas"
    cp "$base/$wm" "$schemas/"
    for enums in "$base"/*.enums.xml; do
        if [ -f "$enums" ]; then cp "$enums" "$schemas/"; fi
    done
    printf "%s\n" '[org.gnome.desktop.wm.preferences]' "button-layout='close,minimize,maximize:'" > "$schemas/vetrune.gschema.override"
    if glib-compile-schemas --strict "$schemas"; then
        export XDG_DATA_DIRS="$data:$XDG_DATA_DIRS"
    fi
fi
if [ "${1:-}" = "--" ]; then shift; fi
exec "$@"
