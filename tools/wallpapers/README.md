# Vetrune HD wallpaper pack

The optional pack contains 35 wallpapers at each of five sizes. It fits the existing file layout in Vetrune 0.7.0 and requires no change to the desktop packages. Each JPEG is rendered directly from the bundled 1672 × 941 source with Lanczos3 interpolation and a bounded, local luminance adjustment. The tool preserves the complete frame. Upscaling cannot recover fine detail absent from the original.

| Folder | Images |
| --- | ---: |
| `1920x1080` | 35 |
| `2560x1440` | 35 |
| `3200x1800` | 35 |
| `3840x2160` | 35 |
| `5120x2880` | 35 |

## Install for your user

In the folder with the archive and its checksum, run the following commands. The extraction skips existing files so that personal replacements are preserved.

```sh
sha256sum -c vetrune-wallpapers-hd-0.7.0.tar.gz.sha256 &&
data="${XDG_DATA_HOME:-$HOME/.local/share}" &&
mkdir -p "$data" &&
tar --skip-old-files -xzf vetrune-wallpapers-hd-0.7.0.tar.gz -C "$data"
```

Select a different image under **Settings → Appearance**, then switch back. Vetrune loads the smallest tier that covers the screen. It keeps the original small thumbnails for the gallery. On a 16:10 display, the shell will crop the sides to fill the screen.

## Build the archive

From the repository root, use a fresh destination. The tool refuses to overwrite an existing wallpaper. Pass a single filename such as `mountains-1.jpg` after the destination to preview all five sizes for one image.

```sh
cargo run --release --locked --manifest-path tools/wallpapers/Cargo.toml -- \
  share/vetrune/wallpapers work/hd-pack
cd work/hd-pack
tar -czf ../vetrune-wallpapers-hd-0.7.0.tar.gz vetrune/wallpapers/*/*.jpg
cd ..
sha256sum vetrune-wallpapers-hd-0.7.0.tar.gz > vetrune-wallpapers-hd-0.7.0.tar.gz.sha256
```

The builder decodes each output under the same size and allocation limits as the shell and verifies its dimensions. The last two columns of the build log show JPEG bytes and mean absolute RGB error after downsampling to the original size. This catches large changes in framing or color. Inspect sharpness at 100% zoom on the target display.
