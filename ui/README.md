# Vetrune UI

Vetrune UI is a Rust library for egui 0.32. It depends directly on egui alone.
The host application supplies the window, rendering backend, fonts and translations.
There is no desktop session or configuration file to initialize.

Use `Palette::window` for the application surface and `Palette::sheet` for a sidebar with a compositor backdrop. Use `primary`, `secondary` and `destructive` for actions. The shared frames include cards, popovers and dialogs. Application-specific content can still use egui directly.

## Use in an application

For an application next to a Vetrune checkout, add the following dependency.
Adjust the path to point to the checkout's `ui` directory.

```toml
[dependencies]
vetrune-ui = { path = "../vetrune/ui" }
```

Use the re-exported egui types to match the library's version. If your host
does not provide fonts, enable egui's `default_fonts` feature in your application.
Apply the palette once at startup and again when the theme changes.

```rust
use vetrune_ui::{Palette, egui, frames, rgb};

fn configure(ctx: &egui::Context) -> Palette {
    let palette = Palette { accent: rgb(0x1566cc), ..Palette::default() };
    palette.apply(ctx);
    palette
}

fn preferences(ui: &mut egui::Ui, palette: Palette, enabled: &mut bool) -> bool {
    frames::card().show(ui, |ui| {
        palette.toggle(ui, 1.0, "Show seconds", enabled);
        ui.add(palette.primary("Save")).clicked()
    }).inner
}
```

The caller owns `enabled` and handles saving. The toggle also reports
`Response::changed()` so applications can apply changes immediately.

## Components

| API | Purpose |
| --- | --- |
| `Palette` | Accent, selection, optional window background and sidebar tint |
| `Palette::sheet` | Window surface with a translucent sidebar or a solid classic sidebar |
| `Palette::primary`, `toggle`, `icon_button`, `icon_button_at` | Actions, settings rows and toolbar buttons |
| `layout::compact`, `layout::split_panes` | Check panel width in logical points and collapse the sidebar when the content needs the space |
| `layout::virtual_list` | Build only visible rows of a fixed-height list and clip each row separately |
| `frames` | Cards, context menus, grouped toolbar controls and dialogs |
| `window` | Title dragging, close, minimize, maximize and resize handles for undecorated windows |
| [`glyph::draw`](src/glyph.rs) | Vector icons by key, including `search`, `folder`, `wifi` and `keyboard` |

Window helpers send egui viewport commands. The host window integration handles
those commands. Keep drag regions clear of buttons, reserve `window::RESIZE_EDGE`
around interactive content, and disable resize handles for maximized windows
and modal dialogs. The compositor supplies the blur behind translucent surfaces.

For a two-pane layout, call `layout::split_panes(ui, 206., 22., 510.)` to reserve a 206-point sidebar and a 22-point gap when the body can keep 510 points. If the returned sidebar is `None`, move its controls to a menu. The [App Store](../src/store.rs) uses this pattern for categories and package sources.

Use a stable list ID, include padding in each row's height and keep filtering outside the drawing closure. The row UI already has the correct bounds.

```rust
vetrune_ui::layout::virtual_list(ui, "packages", 36., packages.len(), |row, index, _| {
    row.label(&packages[index]);
});
```

## Development

Run these commands at the repository root.

```sh
cargo check --locked -p vetrune-ui
cargo clippy --locked -p vetrune-ui -- -D warnings
cargo doc --locked -p vetrune-ui --no-deps
cargo check --locked --workspace
```

The desktop adapts its current theme in [src/theme.rs](../src/theme.rs).
The [Files toolbar](../src/browser.rs) and [Settings](../src/settings.rs)
show how to use the components with localized labels and live theme changes.

## SDK snapshots

The [Vetrune SDK](../sdk/) copies this library into a standalone application.
The copy includes the private `window_style.rs` module because `window` uses it
for shared title-bar geometry and colors. Rebuild the SDK generator after
changing this library; an existing generated application keeps its original
snapshot until you copy or regenerate it. See the [English SDK tutorial](../docs/sdk.md)
or [Russian SDK tutorial](../docs/sdk.ru.md) for a complete first-app walkthrough.
