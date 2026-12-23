use super::{Point, Status, Supply, battery, history, now};
use crate::i18n::tr;
use eframe::egui::*;
use std::{
    path::Path,
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

#[derive(Default)]
pub struct Indicator {
    inbox: Option<mpsc::Receiver<(Supply, Option<super::profile::Report>)>>,
    wake: Option<Arc<mpsc::SyncSender<()>>>,
    profiles: super::ProfilePanel,
    latest: Supply,
}

impl Indicator {
    pub fn current(&mut self, ctx: &Context) -> (Option<&Supply>, &mut super::ProfilePanel) {
        if !cfg!(target_os = "linux") {
            return (None, &mut self.profiles);
        }
        if self.profiles.observe(ctx, false)
            && let Some(tx) = &self.wake
        {
            let _ = tx.try_send(());
        }
        let inbox = self.inbox.get_or_insert_with(|| {
            let (wake, commands) = mpsc::sync_channel(1);
            let wake = Arc::new(wake);
            #[cfg(target_os = "linux")]
            super::upower::listen(Arc::downgrade(&wake));
            self.wake = Some(wake);
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            thread::spawn(move || {
                let mut controller = super::profile::Controller::default();
                let mut previous = Supply::default();
                let mut data = history::recent();
                loop {
                    let (value, _) = battery(Path::new("/sys"), true);
                    let present = value.batteries > 0;
                    if present {
                        let _ = history::record(&mut data, Point::new(now(), &value));
                    }
                    let report = controller.update(&value);
                    if value != previous || report.is_some() {
                        let changed = value.charge() != previous.charge()
                            || value.status != previous.status
                            || value.batteries != previous.batteries
                            || value.online != previous.online
                            || value.lid_closed != previous.lid_closed;
                        if tx.send((value.clone(), report)).is_err() {
                            break;
                        }
                        if changed || report.is_some() || Popup::is_any_open(&ctx) {
                            ctx.request_repaint()
                        }
                        previous = value;
                    }
                    // AC and lid events still wake the sampler immediately via UPower.
                    // Coalesce background measurements on battery and on a full charge.
                    let seconds = match (present, previous.status) {
                        (false, _) => 90,
                        (_, Status::Full | Status::Idle) => 60,
                        (_, Status::Discharging) => 30,
                        _ => 15,
                    };
                    if let Err(mpsc::RecvTimeoutError::Disconnected) =
                        commands.recv_timeout(Duration::from_secs(seconds))
                    {
                        break;
                    }
                }
            });
            rx
        });
        for (value, report) in inbox.try_iter() {
            if let Some(report) = report {
                self.profiles.received(report);
            }
            self.latest = value
        }
        (
            (self.latest.batteries > 0).then_some(&self.latest),
            &mut self.profiles,
        )
    }
}

pub fn indicator_button(
    ui: &mut Ui,
    s: &Supply,
    profiles: &mut super::ProfilePanel,
    wide: bool,
    frame: Frame,
    prepare: fn(&mut Ui),
) {
    let show = wide && s.percent.is_some();
    let (r, response) =
        ui.allocate_exact_size(vec2(if show { 69. } else { 31. }, 28.), Sense::click());
    let response = response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{}  ·  {}", s.label(), s.charge()));
    let p = ui.painter();
    if response.hovered() {
        p.rect_filled(r, 7, Color32::from_white_alpha(38));
    }
    let c = r.right_center() - vec2(16., 0.);
    if show {
        p.text(
            c - vec2(15., 0.),
            Align2::RIGHT_CENTER,
            s.charge(),
            FontId::proportional(13.),
            Color32::WHITE,
        );
    }
    let body = Rect::from_center_size(c, vec2(22., 12.));
    p.rect_stroke(
        body,
        3,
        Stroke::new(1.2_f32, Color32::from_white_alpha(225)),
        StrokeKind::Inside,
    );
    p.rect_filled(
        Rect::from_center_size(c + vec2(12.5, 0.), vec2(2., 5.)),
        1,
        Color32::WHITE,
    );
    if let Some(percent) = s.percent {
        let color = if s.status == Status::Charging {
            Color32::from_rgb(82, 236, 155)
        } else if percent <= 15. {
            Color32::from_rgb(255, 108, 94)
        } else {
            Color32::WHITE
        };
        let mut fill = body.shrink(2.);
        fill.set_width(fill.width() * percent as f32 / 100.);
        p.rect_filled(fill, 1, color);
    }
    if s.status == Status::Charging {
        let bolt = vec![
            c + vec2(2., -6.),
            c + vec2(-2., 0.),
            c + vec2(2., 0.),
            c + vec2(-2., 6.),
        ];
        p.add(Shape::line(
            bolt.clone(),
            Stroke::new(3_f32, Color32::from_rgb(22, 55, 52)),
        ));
        p.add(Shape::line(bolt, Stroke::new(1.3_f32, Color32::WHITE)));
    }
    Popup::menu(&response)
        .frame(frame)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|menu| {
            prepare(menu);
            menu.set_width(278.);
            menu.horizontal(|ui| {
                ui.strong("Vetrune Power");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.strong(s.charge());
                });
            });
            menu.label(s.label());
            if s.watts.is_some() {
                menu.label(format!("{}   {}", s.rate_label(), s.rate()));
            }
            if s.remaining_minutes.is_some() {
                menu.label(format!("{}   {}", s.time_label(), s.time()));
            }
            menu.separator();
            profiles.menu(menu);
            menu.separator();
            if menu.button(tr("Open energy monitor")).clicked() {
                super::open_monitor();
                menu.close();
            }
        });
}
