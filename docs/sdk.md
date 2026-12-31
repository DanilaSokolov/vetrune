# Write a Vetrune app in 10 minutes

This tutorial creates a small, standalone Rust desktop app from the Vetrune SDK. The generated project contains a snapshot of Vetrune UI, so it can be moved out of this repository without a Git submodule or a runtime dependency on the Vetrune desktop.

Allow extra time for Cargo to download and compile dependencies on the first run.

## 1. Prerequisites (1 minute)

Install a current stable Rust toolchain with `rustup`. Use a terminal at the repository root. The SDK uses Rust 2024 and eframe 0.32. The first build needs access to crates.io. Later checks can use Cargo's offline mode.

## 2. Build the generator (1 minute)

```sh
mkdir -p target
rustc --edition=2024 -O sdk/vetrune-sdk.rs -o target/vetrune-sdk
```

The generator is a single Rust file and has no external crate dependencies.

## 3. Generate and run the app (2 minutes)

Choose a new lowercase directory name. The name may contain digits and single hyphens.

```sh
./target/vetrune-sdk new hello-vetrune
cd hello-vetrune
cargo check
cargo run
```

The template opens an undecorated window with Vetrune controls, an accent switch and a counter. The first Cargo command resolves dependencies and creates `Cargo.lock`. Keep that file in your application repository.

If the dependencies are already cached, verify the same project without network access:

```sh
cargo check --offline
```

`cargo check --offline` cannot download missing crates. Run a normal `cargo check` once on a new machine first.

## 4. Make it yours (5 minutes)

Open `src/main.rs`. The generated `Example` owns its state, while `update` draws the UI. For a greeting card, change the state and add the following controls inside the existing `frames::card().show` closure:

```rust
#[derive(Default)]
struct Example {
    purple: bool,
    clicks: u32,
    name: String,
}
```

Then add this after the heading:

```rust
ui.label("Your name");
ui.text_edit_singleline(&mut self.name);
if ui.add(palette.primary_action("Say hello")).clicked() {
    self.clicks = self.clicks.saturating_add(1);
}
let name = self.name.trim();
ui.label(format!("Hello, {}!", if name.is_empty() { "Vetrune" } else { name }));
```

Keep `Palette::apply(ctx)` in the startup closure and in the theme-change path. Use `Palette::primary_action`, `vetrune_ui::action` and `Palette::destructive_action` for actions, and `frames::card()` for grouped content. The `window` helpers in the template provide dragging, close, minimize, maximize and resize behavior for the undecorated window.

Build the result again:

```sh
cargo check --offline
cargo run
```

## 5. What is included (1 minute)

The generator copies `ui/` into `vendor/vetrune-ui`, including the private `window_style.rs` module required by the window helpers. It also copies the MIT license and a short UI README. Existing generated apps keep their snapshot. Rebuild the generator and generate a new app when you want a newer UI snapshot.

For the complete API, see [Vetrune UI](../ui/README.md). For a side-by-side development checkout, use a path dependency as described there. For accessibility, file dialogs and desktop integration, see the [platform guide](platform.md).
