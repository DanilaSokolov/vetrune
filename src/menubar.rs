use crate::i18n::{self, tr};
use crate::keyboard::{Action, Keyboard};
use crate::{glyph, windows};
use chrono::{Datelike, Local};
use eframe::egui::*;
use std::sync::{Arc, Mutex};

use std::time::{Duration, SystemTime, UNIX_EPOCH};

const INK: Color32 = Color32::from_rgb(255, 255, 255);
const DARK_INK: Color32 = Color32::from_rgb(29, 37, 51);

#[derive(Default)]
struct PanelState {
    height: f32,
    overlay: bool,
    center_open: bool,
}

#[derive(Default)]
pub struct StatusArea {
    pub workspace: u8,
    pub keyboard: Keyboard,
    pub notifications: crate::notifications::Center,
    controls: crate::controls::Controls,
    displays: Option<crate::display::DisplayPanel>,
    modes: Option<crate::network_modes::NetworkModes>,
    show_modes: bool,
    power: crate::power::Indicator,
    pub(crate) tray: crate::tray::Tray,
    panel: Arc<Mutex<PanelState>>,
}

/// Draw the menu bar either in its own Wayland viewport or in the root
/// viewport when deferred viewports are unavailable.
pub fn show(
    ui: &mut Ui,
    clients: &[crate::windows::WindowInfo],
    cfg: &mut crate::settings::Config,
    layout: &str,
    brand: &crate::distro::Brand,
    status: &Arc<Mutex<StatusArea>>,
) {
    let detached =
        !ui.ctx().embed_viewports() && std::env::var_os("VETRUNE_MENUBAR_SURFACE").is_some();
    if !detached {
        let mut status = status.lock().unwrap();
        let panel = status.panel.clone();
        let mut panel = panel.lock().unwrap();
        if std::mem::take(&mut panel.overlay) {
            crate::windows::panel_overlay(false);
        }
        panel.center_open = false;
        panel.height = 32.;
        drop(panel);
        draw(ui, clients, cfg, layout, brand, &mut status);
        return;
    }

    let id = ViewportId::from_hash_of("vetrune-menubar");
    let screen = ui.max_rect().size();
    let panel = status.lock().unwrap().panel.clone();
    let height = {
        let mut state = panel.lock().unwrap();
        if state.height <= 0. {
            state.height = 32.;
        }
        state.height
    };
    let clients = clients.to_vec();
    let cfg = cfg.clone();
    let layout = layout.to_owned();
    let brand = crate::distro::Brand {
        name: brand.name.clone(),
        icon: brand.icon.clone(),
    };
    let status = status.clone();
    let panel_for_viewport = panel.clone();
    ui.ctx().show_viewport_deferred(
        id,
        ViewportBuilder::default()
            .with_app_id("vetrune-menubar")
            .with_title("Vetrune Menu Bar")
            .with_inner_size([screen.x, height])
            .with_position([0., 0.])
            .with_transparent(true)
            .with_decorations(false)
            .with_active(false)
            .with_resizable(false),
        move |ctx, _| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                let mut status = status.lock().unwrap();
                draw(ui, &clients, &mut cfg.clone(), &layout, &brand, &mut status);
            });

            let (popup, tooltip) = panel_areas(ctx);
            // The first popup frame is constrained to a 32-point viewport.
            // Give egui room to lay out submenus and reposition near edges.
            let open = popup.is_some() || Popup::is_any_open(ctx);
            let center = Popup::is_id_open(ctx, crate::notifications::center_id());
            let height = if center {
                // Give the scroll area a stable height as groups expand or disappear.
                screen.y.min(840.)
            } else if open {
                // Submenus need room to grow below their parent. Round up
                // to avoid allocating a new buffer for each small variation.
                let needed = popup.map_or(384., |r| r.bottom() + 96.);
                ((needed / 128.).ceil() * 128.).max(384.).min(screen.y)
            } else if let Some(rect) = tooltip {
                (rect.height() + 64.).clamp(32., screen.y.max(32.))
            } else {
                32.
            };
            let mut state = panel_for_viewport.lock().unwrap();
            if state.center_open != center {
                state.center_open = center;
                ctx.request_repaint_of(ViewportId::ROOT);
            }
            if state.overlay != open {
                state.overlay = open;
                crate::windows::panel_overlay(open);
            }
            if (state.height - height).abs() > 0.5 {
                state.height = height;
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(screen.x, height)));
            }
        },
    );
    ui.ctx().request_repaint_of(id);
}

pub fn panel_center_open(status: &Arc<Mutex<StatusArea>>) -> bool {
    status.lock().unwrap().panel.lock().unwrap().center_open
}

fn panel_areas(ctx: &Context) -> (Option<Rect>, Option<Rect>) {
    ctx.memory(|memory| {
        let mut popup = None;
        let mut tooltip = None;
        for layer in memory.areas().visible_layer_ids() {
            let Some(rect) = memory.area_rect(layer.id) else {
                continue;
            };
            match layer.order {
                Order::Foreground => {
                    if rect.is_positive() {
                        popup = Some(popup.map_or(rect, |old: Rect| old.union(rect)));
                    }
                }
                Order::Tooltip => {
                    if rect.is_positive() {
                        tooltip = Some(tooltip.map_or(rect, |old: Rect| old.union(rect)));
                    }
                }
                _ => {}
            }
        }
        (popup, tooltip)
    })
}

/// Draw Vetrune's transparent 32px menu bar inside the parent desktop UI.
fn draw(
    ui: &mut Ui,
    clients: &[crate::windows::WindowInfo],
    cfg: &mut crate::settings::Config,
    layout: &str,
    brand: &crate::distro::Brand,
    status: &mut StatusArea,
) {
    let StatusArea {
        keyboard,
        controls,
        displays,
        notifications,
        modes,
        show_modes,
        power,
        tray,
        ..
    } = status;
    tray.poll(ui.ctx());
    if let Some(modes) = modes {
        modes.poll();
    }
    let screen = ui.max_rect();
    let bar = Rect::from_min_size(screen.min, vec2(screen.width(), 32.0));
    let (battery, profiles) = power.current(ui.ctx());
    let wide = bar.width() >= 1100.;
    let extra = if battery.is_none() {
        0.
    } else if wide {
        76.
    } else {
        36.
    };
    let compact = bar.width() < 840.;
    let right_width =
        ((if compact { 440.0_f32 } else { 488. }) + extra).min((bar.width() - 105.).max(0.));
    let left_rect = Rect::from_min_size(
        bar.min,
        vec2((bar.width() - right_width).max(0.0), bar.height()),
    );
    let right_rect = Rect::from_min_size(
        pos2((bar.right() - right_width).max(bar.left()), bar.top()),
        vec2(right_width, bar.height()),
    );

    ui.scope_builder(UiBuilder::new().max_rect(bar), |bar_ui| {
        bar_ui.painter().rect_filled(bar, 0, crate::theme::inspect(|t| t.menu));
        bar_ui.scope_builder(UiBuilder::new().max_rect(left_rect), |left| {
            left.set_clip_rect(left.clip_rect().intersect(left_rect));
            left.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 9.0;
                ui.spacing_mut().button_padding.x = 6.;
                let (logo_rect, logo) = ui.allocate_exact_size(vec2(40.0, 31.0), Sense::click());
                let size = brand.icon.size_vec2();
                let r = Rect::from_center_size(logo_rect.center(), size * (21. / size.max_elem()));
                if brand.name.starts_with("Debian") {
                    ui.painter().circle_filled(logo_rect.center(), 12.5, Color32::from_white_alpha(240));
                }
                ui.painter().image(brand.icon.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.,1.)), Color32::WHITE);
                let logo = logo.on_hover_text(&brand.name);
                Popup::menu(&logo).frame(popup_frame()).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|menu| {
                    prepare_popup(menu);
                    menu.set_min_width(212.);
                    menu.horizontal(|ui| {
                        ui.add(Image::new(&brand.icon).max_size(Vec2::splat(38.)).maintain_aspect_ratio(true));
                        ui.vertical(|ui| {
                            ui.strong(&brand.name);
                            ui.small(tr("Vetrune Desktop"));
                        });
                    });
                    menu.separator();
                    if menu.button(tr("System Settings…")).clicked() {
                        launch("vetrune-settings");
                        menu.close();
                    }
                    if crate::display::manual_scale() && menu.button(tr("scale.reset")).clicked() {
                        if let Err(e) = crate::display::reset_scale() { eprintln!("{e}"); }
                        menu.close();
                    }
                    if menu.button(tr("App Store")).clicked() {
                        launch("vetrune-store");
                        menu.close();
                    }
                    if crate::packages::updates::available() && menu.button(tr("updates.title")).clicked() {
                        if let Ok(mut child) = std::env::current_exe().and_then(|exe| crate::session_proxy::command(exe).arg("--updates").spawn()) {
                            std::thread::spawn(move || child.wait());
                        }
                        menu.close();
                    }
                    if menu.button(tr("Applications & Search…")).clicked() {
                        open_search(clients);
                        menu.close();
                    }
                    if windows::wayland() && menu.button(tr("Show / Restore Desktop")).clicked() {
                        windows::toggle_desktop();
                        menu.close();
                    }
                    if windows::wayland() && crate::preferences::path("last-session.json").is_file()
                        && menu.button(tr("Reopen previous apps")).clicked()
                    {
                        windows::session_command("restore-session");
                        menu.close();
                    }
                    menu.separator();
                    if windows::can_lock()
                        && menu.button(shortcut_hint(tr(Action::Lock.title()), keyboard, Action::Lock)).clicked()
                    {
                        menu.close();
                        windows::lock();
                    }
                    if std::env::var_os("VETRUNE_DRM_SESSION").is_some() && menu.button(tr("power.suspend")).clicked() {
                        crate::power::idle::suspend();
                        menu.close();
                    }
                    menu.collapsing(tr("End session…"), |ui| {
                        ui.set_max_width(222.);
                        ui.label(tr("Save your work first. This closes every window and stops this Linux session."));
                        if ui.button(RichText::new(tr("End Linux session")).color(Color32::DARK_RED)).clicked() {
                            if windows::wayland() {
                                windows::session_command("end-session");
                            } else {
                                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                            }
                            ui.close();
                        }
                    });
                });
                ui.add_space(2.0);

                let current = clients.iter().find(|w| w.active).or_else(|| clients.iter().find(|w| !w.minimized));
                let active = current.map(application_name).unwrap_or_else(|| "Vetrune".to_owned());
                let mut menus = |ui: &mut Ui| {
                    menu_button(ui, &active, true, |menu| {
                        if let Some(client) = current {
                            if menu.button(tr("Activate window")).clicked() {
                                windows::activate(&client.id);
                                menu.close();
                            }
                            if menu.button(tr("Close window")).clicked() {
                                windows::close(&client.id);
                                menu.close();
                            }
                            menu.separator();
                            menu.label(
                                RichText::new(short_title(client.display_title()))
                                    .small()
                                    .color(Color32::from_gray(115)),
                            );
                        } else {
                            menu.label(
                                RichText::new(tr("No active application")).color(Color32::from_gray(115)),
                            );
                        }
                    });

                    menu_button(ui, tr("File"), false, |menu| {
                        if menu.button(tr("New Files window")).clicked() {
                            launch("vetrune-files");
                            menu.close();
                        }
                        if menu.button(tr("New text document")).clicked() {
                            launch("vetrune-editor");
                            menu.close();
                        }
                        if menu.button(tr("New terminal")).clicked() {
                            launch("vetrune-terminal");
                            menu.close();
                        }
                        menu.separator();
                        if menu.button(tr("Vetrune Settings")).clicked() {
                            launch("vetrune-settings");
                            menu.close();
                        }
                    });

                    menu_button(ui, tr("Edit"), false, |menu| {
                        if let Some(client) = current {
                            if menu.button(tr("Copy application name")).clicked() {
                                menu.ctx().copy_text(application_name(client));
                                menu.close();
                            }
                            if menu.button(tr("Copy window title")).clicked() {
                                menu.ctx().copy_text(client.title.clone());
                                menu.close();
                            }
                        } else {
                            menu.label(
                                RichText::new(tr("No active application")).color(Color32::from_gray(115)),
                            );
                        }
                    });

                    menu_button(ui, tr("View"), false, |menu| {
                        if menu
                            .checkbox(&mut cfg.magnify, tr("Dock magnification"))
                            .changed()
                        {
                            cfg.save();
                        }
                        if menu.button(tr("Appearance settings")).clicked() {
                            launch("vetrune-settings");
                            menu.close();
                        }
                    });

                    menu_button(ui, tr("Window"), false, |menu| {
                        #[cfg(target_os = "linux")]
                        if windows::wayland() && menu.button("Vetrune Teleport…").clicked() {
                            let _ = crate::teleport::launch();
                            menu.close();
                        }
                        if windows::wayland() {
                            workspace_menu(menu, status.workspace, keyboard, current.is_some());
                        }
                        if let Some(w) = current {
                            if windows::wayland() && menu.button(tr("Minimize")).clicked() {
                                windows::minimize(&w.id);
                                menu.close();
                            }
                            // A hidden menu bar needs a keyboard path back to windowed mode.
                            if windows::wayland()
                                && keyboard.bindings.contains_key(&Action::Fullscreen)
                                && menu.button(shortcut_hint(tr(Action::Fullscreen.title()), keyboard, Action::Fullscreen)).clicked()
                            {
                                windows::fullscreen(&w.id);
                                menu.close();
                            }
                            if menu.button(tr("Zoom / Restore")).clicked() {
                                windows::zoom(&w.id);
                                menu.close();
                            }
                        }
                        if windows::wayland() && menu.button(tr("Show / Restore Desktop")).clicked() {
                            windows::toggle_desktop();
                            menu.close();
                        }
                        menu.separator();
                        if clients.is_empty() {
                            menu.label(RichText::new(tr("No open windows")).color(Color32::from_gray(115)));
                        }
                        for client in clients {
                            menu.horizontal(|row| {
                                if row
                                    .button(RichText::new(client.caption()).color(DARK_INK))
                                    .clicked()
                                {
                                    windows::activate(&client.id);
                                    row.close();
                                }
                                if row
                                    .button(RichText::new("×").color(Color32::from_rgb(190, 65, 65)))
                                    .clicked()
                                {
                                    windows::close(&client.id);
                                    row.close();
                                }
                            });
                        }
                    });

                    menu_button(ui, tr("Help"), false, |menu| {
                        if menu.button(tr("Desktop Tour")).clicked() {
                            if let Some(w) = clients.iter().find(|w|crate::class_matches(&w.class,"vetrune-tour")) {
                                crate::windows::activate(&w.id);
                            } else if let Err(e)=crate::tour::launch(false){eprintln!("{e}");}
                            menu.close();
                        }
                        if menu.button(tr("Open Vetrune Settings")).clicked() {
                            launch("vetrune-settings");
                            menu.close();
                        }
                        menu.separator();
                        if windows::wayland() {
                            menu.label(RichText::new(tr("Keyboard Shortcuts")).strong());
                            Grid::new("shortcuts").spacing(vec2(24., 7.)).show(menu, |ui| {
                                for action in Action::ALL {
                                    if action == Action::Lock && !windows::can_lock() { continue; }
                                    if let Some(binding) = keyboard.bindings.get(&action) {
                                        ui.label(tr(action.title()));
                                        ui.strong(binding.to_string());
                                        ui.end_row();
                                    }
                                }
                            });
                        }
                    });
                };
                let title_width = ui.painter().layout_no_wrap(active.clone(), FontId::proportional(15.), INK).size().x;
                if ui.available_width() < title_width + 330. {
                    let label = if ui.available_width() >= title_width + 46. {
                        format!("{active} …")
                    } else { "•••".into() };
                    menu_button(ui, &label, true, menus);
                } else {
                    menus(ui);
                }
            });
        });

        bar_ui.scope_builder(UiBuilder::new().max_rect(right_rect), |right| {
            right.set_clip_rect(right.clip_rect().intersect(right_rect));
            right.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if compact { ui.spacing_mut().item_spacing.x = 3.; }
                let clock = clock_widget(ui, cfg.clock24, cfg.seconds, compact);
                if notifications.bell(ui, clock) {
                    if let Some(win) = clients.iter().find(|w| crate::class_matches(&w.class, "vetrune-calendar")) {
                        windows::activate(&win.id);
                    } else {
                        launch("vetrune-calendar");
                    }
                }
                #[cfg(target_os = "linux")]
                if windows::wayland() { notifications.share.button(ui); }
                if let Some(supply) = battery {
                    crate::power::indicator_button(ui, supply, profiles, wide, popup_frame(), prepare_popup);
                }
                if cfg.panels.layout && !layout.is_empty() {
                    layout_badge(ui, layout, keyboard);
                }
                if cfg.panels.search && ui.available_width() > 115. { search_button(ui, clients); }
                control_button(ui, cfg, profiles);
                if cfg.panels.tray { tray.show(ui); }
                let mut display_popup = false;
                for kind in crate::controls::ALL.into_iter().rev() {
                    if !cfg.panels.controls[kind as usize] || ui.available_width() < 25. {
                        controls.hide(kind);
                        continue;
                    }
                    let (r,h)=ui.allocate_exact_size(vec2(25.,28.),Sense::click());
                    if h.hovered(){ui.painter().rect_filled(r,7,Color32::from_white_alpha(38));}
                    if kind == crate::controls::Kind::Wifi && modes.as_ref().is_some_and(|m| m.active().is_some()) {
                        ui.painter().rect_filled(r, 7, Color32::from_rgb(24, 140, 117));
                    }
                    glyph::draw(ui.painter(),r.center(),19.,kind.icon(),INK);
                    if kind == crate::controls::Kind::Brightness && windows::wayland() {
                        h.clone().on_hover_text(shortcut_hint(tr("display.quick"), keyboard, Action::Displays));
                    } else {
                        h.clone().on_hover_text(tr(kind.title()));
                    }
                    let visible=Popup::menu(&h).frame(popup_frame()).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|menu|{
                        prepare_popup(menu);
                        menu.set_width(310.);
                        if kind == crate::controls::Kind::Wifi {
                            menu.set_width(355.);
                            menu.horizontal_wrapped(|ui|{
                                ui.selectable_value(show_modes, false, tr(kind.title()));
                                ui.selectable_value(show_modes, true, tr("network_modes.title"));
                            });
                            menu.separator();
                            if *show_modes {
                                controls.hide(kind);
                                let modes = modes.get_or_insert_with(crate::network_modes::NetworkModes::new);
                                ScrollArea::vertical().max_height((menu.ctx().screen_rect().height()-135.).clamp(170.,520.)).show(menu, |ui| {
                                    modes.show(ui);
                                });
                            } else { controls.show(menu,kind,true); }
                        } else {
                            let title = if kind == crate::controls::Kind::Brightness && windows::wayland() {
                                "display.quick"
                            } else { kind.title() };
                            menu.strong(tr(title));
                            menu.separator();
                            controls.show(menu,kind,true);
                        }
                        if kind == crate::controls::Kind::Brightness && windows::wayland() {
                            display_popup = true;
                            menu.separator();
                            ScrollArea::vertical().max_height((menu.ctx().screen_rect().height()-230.).clamp(150.,460.)).show(menu, |ui| {
                                displays.get_or_insert_with(Default::default).quick(ui);
                            });
                        }
                        if kind != crate::controls::Kind::Brightness || windows::wayland() {
                            menu.separator();
                            let links: &[(&str, &str)] = match kind {
                                crate::controls::Kind::Wifi => &[("Wi-Fi", "--wifi"), ("device.network", "--network"), ("VPN", "--vpn"), ("proxy.title", "--proxy")],
                                crate::controls::Kind::Bluetooth => &[("device.bluetooth_settings", "--bluetooth")],
                                crate::controls::Kind::Volume => &[("device.mixer", "--sound")],
                                crate::controls::Kind::Brightness => &[("Displays", "--displays")],
                            };
                            menu.horizontal_wrapped(|ui| {
                                for &(label, flag) in links {
                                    if ui.link(tr(label)).clicked() {
                                        if flag == "--displays" && let Some(win) = clients.iter().find(|w| w.class == "vetrune-displays") {
                                            windows::activate(&win.id);
                                            ui.close();
                                            continue;
                                        }
                                        if let Ok(mut child) = crate::session_proxy::command("vetrune-settings").arg(flag).spawn() {
                                            std::thread::spawn(move || child.wait());
                                        }
                                        ui.close();
                                    }
                                }
                            });
                        }
                    }).is_some();
                    if !visible {controls.hide(kind);}
                }
                if !display_popup { *displays = None; }
            });
        });
    });

    let period = if cfg.seconds { 1000 } else { 60_000 };
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let until_tick = period - elapsed.as_millis() % period;
    ui.ctx()
        .request_repaint_after(Duration::from_millis(until_tick as u64 + 1));
}

fn workspace_menu(ui: &mut Ui, current: u8, keys: &Keyboard, active: bool) {
    if ui
        .button(shortcut_hint(
            tr(Action::Overview.title()),
            keys,
            Action::Overview,
        ))
        .clicked()
    {
        windows::session_command("overview");
        ui.close();
    }
    ui.horizontal(|row| {
        row.label(tr("Workspace"));
        for n in 1..=4 {
            if row.selectable_label(current == n, n.to_string()).clicked() {
                windows::session_command(&format!("workspace {n}"));
                row.close();
            }
        }
    });
    if active {
        ui.menu_button(tr("Move to workspace"), |menu| {
            for n in 1..=4 {
                if menu
                    .add_enabled(
                        n != current,
                        Button::new(format!("{} {n}", tr("Workspace"))),
                    )
                    .clicked()
                {
                    windows::session_command(&format!("move-workspace {n}"));
                    menu.close();
                }
            }
        });
        ui.menu_button(tr("Tile window"), |menu| {
            for (key, command) in [
                ("Tile window left", "tile-left"),
                ("Tile window right", "tile-right"),
                ("Top left", "tile-top-left"),
                ("Top right", "tile-top-right"),
                ("Bottom left", "tile-bottom-left"),
                ("Bottom right", "tile-bottom-right"),
            ] {
                if menu.button(tr(key)).clicked() {
                    windows::session_command(command);
                    menu.close();
                }
            }
        });
    }
    ui.separator();
}

fn menu_button(ui: &mut Ui, label: &str, strong: bool, content: impl FnOnce(&mut Ui)) {
    if ui.layout().main_dir().is_vertical() {
        ui.menu_button(label, |menu| {
            prepare_popup(menu);
            content(menu);
        });
        return;
    }
    let text = if strong {
        RichText::new(label).strong().size(15.0).color(INK)
    } else {
        RichText::new(label).size(14.5).color(INK)
    };
    let btn = ui.add(Button::new(text).frame(false).min_size(vec2(10., 28.)));
    let response = InnerResponse::new((), btn.clone());
    Popup::menu(&btn).frame(popup_frame()).show(|menu| {
        prepare_popup(menu);
        menu.set_min_width(188.);
        content(menu);
    });
    let hover = ui
        .ctx()
        .animate_bool(response.response.id, response.response.hovered());
    if hover > 0.01 {
        ui.painter().rect_filled(
            response.response.rect.expand(1.0),
            6.0,
            Color32::from_white_alpha((28.0 * hover) as u8),
        );
    }
}

use vetrune_ui::frames::popover as popup_frame;

fn prepare_popup(ui: &mut Ui) {
    let visuals = ui.visuals_mut();
    *visuals = Visuals::light();
    crate::theme::palette().style_visuals(visuals);
    visuals.override_text_color = Some(DARK_INK);
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.spacing_mut().button_padding = vec2(8.0, 5.0);
}

fn search_button(ui: &mut Ui, clients: &[windows::WindowInfo]) {
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 28.0), Sense::click());
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    if hover > 0.01 {
        ui.painter()
            .rect_filled(rect, 6.0, Color32::from_white_alpha((32.0 * hover) as u8));
    }
    glyph::draw(
        ui.painter(),
        rect.center(),
        17.0 + hover * 1.2,
        "search",
        INK,
    );
    if response
        .on_hover_text(tr("Search apps, windows and files"))
        .clicked()
    {
        open_search(clients);
    }
}

fn open_search(clients: &[windows::WindowInfo]) {
    if let Some(w) = clients
        .iter()
        .find(|w| crate::class_matches(&w.class, "vetrune-apps"))
    {
        windows::activate(&w.id);
    } else {
        if let Ok(mut child) = crate::session_proxy::command("vetrune-apps")
            .arg("--search")
            .spawn()
        {
            std::thread::spawn(move || child.wait());
        }
    }
}

fn control_button(
    ui: &mut Ui,
    cfg: &mut crate::settings::Config,
    profiles: &mut crate::power::ProfilePanel,
) {
    let (rect, response) = ui.allocate_exact_size(vec2(34.0, 28.0), Sense::click());
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    if hover > 0.01 {
        ui.painter()
            .rect_filled(rect, 6.0, Color32::from_white_alpha((32.0 * hover) as u8));
    }
    draw_control_icon(ui.painter(), rect.center(), hover);
    response.clone().on_hover_text(tr("Control Center"));

    Popup::menu(&response).frame(popup_frame()).show(|menu| {
        prepare_popup(menu);
        menu.set_min_width(260.0);
        menu.label(RichText::new(tr("Control Center")).strong().color(DARK_INK));
        menu.add_space(3.0);
        i18n::picker(menu);
        if cfg!(target_os = "linux") {
            menu.menu_button(tr("power.title"), |ui| {
                prepare_popup(ui);
                ui.set_width(265.);
                profiles.menu(ui);
            });
        }
        menu.separator();
        if menu
            .checkbox(&mut cfg.classic, tr("Classic appearance"))
            .changed()
        {
            cfg.save();
        }
        if menu
            .checkbox(&mut cfg.magnify, tr("Dock magnification"))
            .changed()
        {
            cfg.save();
        }
        if menu
            .checkbox(&mut cfg.clock24, tr("24-hour clock"))
            .changed()
        {
            cfg.save();
        }
        if menu
            .checkbox(&mut cfg.seconds, tr("Show seconds"))
            .changed()
        {
            cfg.save();
        }
        menu.separator();
        menu.label(
            RichText::new(tr("Wallpaper"))
                .small()
                .color(Color32::from_gray(115)),
        );
        if cfg.wallpaper >= 5 {
            menu.label(crate::wallpapers::title(cfg.wallpaper));
        }
        for (index, label) in [
            (0, tr("Coast")),
            (1, tr("Dusk")),
            (2, tr("Lagoon")),
            (3, tr("Night")),
        ] {
            if menu.radio_value(&mut cfg.wallpaper, index, label).changed() {
                cfg.save();
            }
        }
        menu.separator();
        if menu.button(tr("Open Vetrune Settings")).clicked() {
            launch("vetrune-settings");
            menu.close();
        }
    });
}

fn draw_control_icon(painter: &Painter, center: Pos2, hover: f32) {
    let stroke = Stroke::new(1.45 + hover * 0.2, INK);
    for (y, x) in [(-4.0, -3.0), (4.0, 3.0)] {
        let c = center + vec2(0.0, y);
        painter.rect_stroke(
            Rect::from_center_size(c, vec2(18.0, 6.0)),
            3.0,
            stroke,
            StrokeKind::Inside,
        );
        painter.circle_filled(c + vec2(x, 0.0), 1.7 + hover * 0.3, INK);
    }
}

fn clock_widget(ui: &mut Ui, clock24: bool, seconds: bool, compact: bool) -> Response {
    let text = clock_text(clock24, seconds, compact);
    let width = ui
        .painter()
        .layout_no_wrap(text.clone(), FontId::proportional(13.5), INK)
        .size()
        .x
        + 26.;
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    response
        .widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, tr("Notification Center")));
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    if hover > 0.01 {
        ui.painter()
            .rect_filled(rect, 6.0, Color32::from_white_alpha((22.0 * hover) as u8));
    }
    ui.painter().text(
        rect.left_center() + vec2(5.0, 0.0),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.5),
        INK,
    );
    response.on_hover_text(tr("Notification Center"))
}

fn shortcut_hint(label: &str, keyboard: &Keyboard, action: Action) -> String {
    match keyboard.bindings.get(&action) {
        Some(binding) => format!("{label}    {binding}"),
        None => label.to_owned(),
    }
}

fn layout_badge(ui: &mut Ui, layout: &str, keyboard: &Keyboard) {
    let (rect, response) = ui.allocate_exact_size(vec2(31.0, 28.0), Sense::click());
    let hover = ui.ctx().animate_bool(response.id, response.hovered());
    if hover > 0.01 {
        ui.painter()
            .rect_filled(rect, 6.0, Color32::from_white_alpha((22.0 * hover) as u8));
    }
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        layout,
        FontId::proportional(11.0),
        INK,
    );
    if response
        .on_hover_text(shortcut_hint(tr("keyboard.hint"), keyboard, Action::Layout))
        .clicked()
    {
        windows::toggle_layout();
    }
}

fn clock_text(clock24: bool, seconds: bool, compact: bool) -> String {
    let now = Local::now();
    let day = now.day();
    let time = now.format(match (clock24, seconds) {
        (true, true) => "%H:%M:%S",
        (true, false) => "%H:%M",
        (false, true) => "%I:%M:%S %p",
        (false, false) => "%I:%M %p",
    });
    if compact {
        return time.to_string();
    }
    let week_key = format!("clock.weekday.{}", now.weekday().num_days_from_sunday());
    let month_key = format!("clock.month.{}", now.month());
    let weekday = tr(&week_key);
    let month_name = tr(&month_key);
    format!("{weekday} {day} {month_name}   {time}")
}

fn launch(command: &str) {
    if let Ok(mut child) = crate::session_proxy::command(command).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

pub(crate) fn application_name(client: &crate::windows::WindowInfo) -> String {
    let class = client.class.rsplit('.').next().unwrap_or_default().trim();
    match class {
        "vetrune-portal" => return tr("portal.title").into(),
        crate::gallery::ID => return crate::gallery::TITLE.into(),
        #[cfg(target_os = "linux")]
        crate::share::ID => return crate::share::TITLE.into(),
        #[cfg(target_os = "linux")]
        crate::teleport::ID => return crate::teleport::TITLE.into(),
        "vetrune-tour" => return tr("Desktop Tour").into(),
        "vetrune-install" => return short_title(client.display_title()),
        "firefox-esr" | "firefox" | "Firefox" => return "Firefox".into(),
        "vetrune-store" => return tr("App Store").into(),
        "vetrune-monitor" => return tr("System Monitor").into(),
        "vetrune-apps" => return tr("Applications").into(),
        "vetrune-terminal" => return tr("Terminal").into(),
        "vetrune-files" => return tr("Files").into(),
        "vetrune-settings" | "vetrune-displays" => return tr("System Settings").into(),
        "vetrune-editor" => return tr("Text Editor").into(),
        "vetrune-calendar" => return tr("Calendar").into(),
        "vetrune-notes" => return tr("Notes").into(),
        "vetrune-print" => return tr("print.title").into(),
        "vetrune-mail" => return tr("Mail").into(),
        _ => {}
    }
    if !class.is_empty() {
        return class.to_owned();
    }
    short_title(client.display_title())
}

fn short_title(title: &str) -> String {
    let mut result: String = title.chars().take(30).collect();
    if title.chars().count() > 30 {
        result.push('…');
    }
    result
}
