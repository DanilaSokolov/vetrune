use vetrune_ui::{Palette, egui::*, frames, rgb, window};
const NAME: &str = "@APP@";

#[derive(Default)]
struct Example {
    purple: bool,
    clicks: u32,
}

impl eframe::App for Example {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        let mut palette = Palette::default();
        if self.purple {
            palette.accent = rgb(0x7454dc);
        }
        if ctx.style().visuals.hyperlink_color != palette.accent {
            palette.apply(ctx);
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(rgb(0xf3f6fc)).inner_margin(20))
            .show(ctx, |ui| {
                let outer = ui.max_rect().expand(20.);
                window::resize_handles(
                    ui,
                    outer,
                    ctx.input(|i| i.viewport().maximized.unwrap_or(false)),
                );
                ui.horizontal(|ui| {
                    let (area, _) = ui.allocate_exact_size(vec2(76., 35.), Sense::hover());
                    window::controls(ui, area.left_center() + vec2(8., 0.));
                    let title = ui.add_sized(
                        [ui.available_width(), 35.],
                        Label::new(RichText::new(NAME).strong().size(19.))
                            .sense(Sense::click_and_drag()),
                    );
                    window::title_bar(&title);
                });
                ui.add_space(16.);
                frames::card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.heading("Hello, Vetrune!");
                    palette.toggle(ui, 1., "Purple accent", &mut self.purple);
                    ui.horizontal(|ui| {
                        if ui
                            .add(palette.primary("Count up").min_size(vec2(100., 33.)))
                            .clicked()
                        {
                            self.clicks = self.clicks.saturating_add(1);
                        }
                        if ui.button("Reset").clicked() {
                            self.clicks = 0;
                        }
                        ui.label(format!("Count: {}", self.clicks));
                    });
                });
            });
    }
}

fn main() -> eframe::Result {
    let viewport = ViewportBuilder::default()
        .with_title(NAME)
        .with_app_id(NAME)
        .with_inner_size([530., 300.])
        .with_min_inner_size([365., 255.])
        .with_decorations(false);
    eframe::run_native(
        NAME,
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(|cc| {
            cc.egui_ctx.set_visuals(Visuals::light());
            Palette::default().apply(&cc.egui_ctx);
            Ok(Box::<Example>::default())
        }),
    )
}
