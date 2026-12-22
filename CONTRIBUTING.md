# Contributing to Vetrune

A small fix, a clearer translation or a reproducible bug report is a useful first contribution. Browse [good first issues](https://github.com/DanilaSokolov/vetrune/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22) or [open an issue](https://github.com/DanilaSokolov/vetrune/issues/new) to discuss a larger change.

## Try the desktop

Fork the repository, clone your fork and create a branch from `main`. From the repository root, start an isolated desktop with Docker Compose.

```sh
VETRUNE_LANGUAGE=en docker compose -p vetrune-dev -f compose.wayland.yaml up -d --build
```

Open [the desktop preview](http://127.0.0.1:6081/vnc.html?autoconnect=1&resize=scale). The preview has no password. Keep its port on loopback. Set `VETRUNE_PORT=6088` if port 6081 is busy and change the URL accordingly. Stop the preview with `docker compose -p vetrune-dev -f compose.wayland.yaml down`.

The [build guide](README.md#build-from-source) covers local dependencies. For UI work, try `cargo run --locked -- --ui-gallery` and see the [platform guide](docs/platform.md). The [graphics guide](GPU.md) explains how to run a physical display session. Docker is suitable for checking UI changes. Hardware features such as KMS and monitor hotplug need a Linux machine.

## Make a focused change

- Keep reusable egui controls in [Vetrune UI](ui/). Application code and settings live in [src](src/).
- Add new interface strings to both [English](locales/en/) and [Russian](locales/ru/) catalogs. Keep placeholders intact and separate keys from values with a tab.
- For artwork, include its source and license in the pull request. Keep personal fonts, local themes, credentials and generated packages out of Git.

## Check your work

Run the checks relevant to your change. The last two commands below target Linux graphics components.

```sh
cargo check --workspace --locked
cargo clippy -p vetrune-ui --locked -- -D warnings
cargo check --locked --manifest-path compositor/Cargo.toml --features drm
cargo check --locked --manifest-path viewer/Cargo.toml
```

Review the diff for unrelated formatting changes. For documentation, preview the rendered Markdown and follow the links you changed.

## Open a pull request

Target `main`, link the issue and explain what a user can now do. Include the checks you ran and any limitations. For visible changes, include a screenshot and the resolution, scale and language you used.

When reporting a bug, include steps to reproduce it, the expected and observed behavior, and your distribution and Vetrune version or commit. For graphics problems, add the launch mode, GPU and driver. Remove personal information from screenshots and logs.
