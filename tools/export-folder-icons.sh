#!/bin/sh
set -eu

if test "$#" -ne 1; then
    echo "usage: $0 EMPTY_DESTINATION" >&2
    exit 64
fi

destination=$1
icon_source=/System/Library/CoreServices/CoreTypes.bundle/Contents/Resources
command -v sips >/dev/null 2>&1 || {
    echo "export-folder-icons.sh: macOS with sips is required" >&2
    exit 69
}
mkdir -p "$destination"
if test -n "$(find "$destination" -mindepth 1 -print -quit)"; then
    echo "export-folder-icons.sh: destination must be empty: $destination" >&2
    exit 65
fi

temporary=$(mktemp -d "${TMPDIR:-/tmp}/vetrune-iconset.XXXXXX")
trap 'rm -rf "$temporary"' EXIT INT TERM

for name in \
    GenericFolderIcon ApplicationsFolderIcon DesktopFolderIcon DocumentsFolderIcon \
    DownloadsFolder HomeFolderIcon MovieFolderIcon MusicFolderIcon PicturesFolderIcon \
    PublicFolderIcon LibraryFolderIcon UsersFolderIcon DeveloperFolderIcon UtilitiesFolder \
    SitesFolderIcon SystemFolderIcon SidebarApplicationsFolder SidebarDesktopFolder \
    SidebarDocumentsFolder SidebarDownloadsFolder SidebarGenericFolder SidebarHomeFolder \
    SidebarMoviesFolder SidebarMusicFolder SidebarPicturesFolder
do
    source="$icon_source/$name.icns"
    test -r "$source" || continue
    iconset="$temporary/$name.iconset"
    extracted=0
    if iconutil -c iconset "$source" -o "$iconset" >/dev/null 2>&1; then
        # A 32pt Retina representation contains 64 physical pixels. Do not
        # upscale the smaller sidebar templates or flatten all sizes into one.
        for px in 16 32 64 128 256 512 1024; do
            half=$((px / 2))
            png="$iconset/icon_${px}x${px}.png"
            test -r "$png" || png="$iconset/icon_${half}x${half}@2x.png"
            test -r "$png" || continue
            cp "$png" "$destination/$name-$px.png"
            extracted=1
        done
    fi
    if test "$extracted" -eq 0; then
        # Older systems may expose a single convertible image.
        if ! sips -s format png "$source" --out "$destination/$name.png" >/dev/null; then
            rm -f "$destination/$name.png"
            echo "Could not read $name.icns, using the built-in artwork" >&2
        fi
    fi
done
