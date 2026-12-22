# Vetrune SDK

The Rust generator creates a standalone egui application with Vetrune UI, a resizable window, an accent switch, a counter and AccessKit enabled through eframe. The generated project contains its own copy of Vetrune UI and the MIT notice. It can be moved outside this checkout.

For a guided first application, read the [English ten-minute tutorial](../docs/sdk.md) or [Russian tutorial](../docs/sdk.ru.md).

## Create your first app

Use a current stable Rust toolchain. Run from the repository root.

```sh
mkdir -p target
rustc --edition=2024 -O sdk/vetrune-sdk.rs -o target/vetrune-sdk
./target/vetrune-sdk new hello-vetrune
cd hello-vetrune
cargo run
```

The first `cargo check` or `cargo run` resolves dependencies and creates `Cargo.lock`; commit that file for reproducible builds.

The command accepts a single directory name in the current working directory. Start with a lowercase ASCII letter, then use lowercase ASCII letters, digits or single hyphens. A pre-existing destination is left untouched. Cargo downloads external dependencies on the first build.

Edit `src/main.rs` to change the window, state and event handlers. Start with `Palette::default()` and call `apply` when the theme changes. For translations use `window::controls_with_labels` and supply the close, minimize, maximize and restore labels in that order. Run `cargo build --release` to build your binary.

The generator embeds [the template](template/main.rs) and a snapshot of [Vetrune UI](../ui/). Rebuild the generator after editing either. Existing applications keep their original snapshot. You can switch their Cargo dependency to a checkout during development.

For examples open **Vetrune UI Gallery** from Applications in a Vetrune session. See [desktop integration](../docs/platform.md) for accessibility and file dialogs.

For a Linux file chooser, the [Rust portal client](../examples/portal.rs) shows how to keep a request alive until the desktop returns a URI or cancellation. In the full checkout run `cargo run --locked --example portal`. In a standalone application use zbus 5 with the `blocking-api` and `async-io` features.
