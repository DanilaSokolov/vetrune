//! Minimal shell without the wallpaper, tray, plugins or saved theme.
use crate::{i18n::tr, windows};
use eframe::egui::*;

struct Recovery;
impl eframe::App for Recovery {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        CentralPanel::default().show(ctx, |ui| {
            ui.heading(tr("Vetrune recovery mode"));
            ui.label(tr("The desktop shell stopped repeatedly. Your other applications are still running."));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(vetrune_ui::action(tr("New terminal")))
                    .clicked()
                {
                    let _ = std::process::Command::new("vetrune-terminal").spawn().map(|mut child| {
                        std::thread::spawn(move || { let _ = child.wait(); })
                    });
                }
                if ui
                    .add(vetrune_ui::action(tr("Try the desktop again")))
                    .clicked()
                {
                    windows::session_command("shell-retry");
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                if windows::can_lock()
                    && ui
                        .add(vetrune_ui::action(tr("Lock screen")))
                        .clicked()
                {
                    windows::lock();
                }
                ui.menu_button(tr("End session…"), |ui| {
                    ui.label(tr("Save your work first. This closes every window and stops this Linux session."));
                    if ui.button(tr("End Linux session")).clicked() {
                        windows::session_command("end-session");
                    }
                });
            });
        });
    }
}

pub fn run() -> eframe::Result {
    eframe::run_native(
        "Vetrune Recovery",
        eframe::NativeOptions {
            viewport: ViewportBuilder::default()
                .with_decorations(false)
                .with_inner_size(crate::display::viewport()),
            ..Default::default()
        },
        Box::new(|_| Ok(Box::new(Recovery))),
    )
}
