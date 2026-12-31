//! The small, native form used to add a Vetrune Places connection.
//!
//! The form keeps the address draft locally so a failed connection does not
//! make the user retype it.  Credentials are kept in `Zeroizing` memory and
//! are moved out only when the user explicitly submits the connection.

use super::{Place, Protocol};
use crate::i18n::tr;
use eframe::egui::{self, Align, Context, Grid, Id, Key, Modal, ScrollArea, TextEdit, Ui};
use zeroize::Zeroizing;

pub(super) enum Submit {
    Cancel,
    Connect(Place, Zeroizing<String>, bool),
}

pub(super) struct Form {
    place: Place,
    port: String,
    password: Zeroizing<String>,
    pinned: bool,
    validation: String,
    last_protocol: Protocol,
}

fn path_hint(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Smb => "places.smb_path_hint",
        Protocol::Sftp => "places.sftp_path_hint",
        Protocol::WebDav => "places.webdav_path_hint",
        Protocol::Nfs => "places.nfs_path_hint",
    }
}

fn user_hint(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Smb => "places.smb_user_hint",
        Protocol::Sftp => "places.sftp_user_hint",
        Protocol::WebDav => "places.webdav_user_hint",
        Protocol::Nfs => "places.smb_user_hint",
    }
}

impl Form {
    pub(super) fn new(place: Place, pinned: bool) -> Self {
        let port = place.port.map(|port| port.to_string()).unwrap_or_default();
        Self {
            last_protocol: place.protocol,
            place,
            port,
            password: Zeroizing::new(String::new()),
            pinned,
            validation: String::new(),
        }
    }

    pub(super) fn show(&mut self, ctx: &Context, busy: bool, error: &str) -> Option<Submit> {
        let mut result = None;
        let mut close = false;
        Modal::new(Id::new("vetrune-places-connect"))
            .frame(vetrune_ui::frames::dialog())
            .show(ctx, |ui| {
                ui.set_width(530.);
                ui.heading(tr("places.connect_title"));
                if ctx.screen_rect().height() >= 500. {
                    ui.label(tr("places.connect_hint"));
                }
                ui.add_space(8.);

                ui.add_enabled_ui(!busy, |ui| {
                    self.protocol(ui);
                    ui.add_space(4.);
                    ScrollArea::vertical()
                        .max_height((ctx.screen_rect().height() - 212.).clamp(120., 350.))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            Grid::new("vetrune-places-fields")
                                .num_columns(2)
                                .spacing([12., 8.])
                                .min_col_width(110.)
                                .show(ui, |ui| {
                                    text_field(
                                        ui,
                                        tr("places.name"),
                                        &mut self.place.label,
                                        tr("places.name_hint"),
                                    );
                                    text_field(
                                        ui,
                                        tr("places.host"),
                                        &mut self.place.host,
                                        tr("places.host_hint"),
                                    );
                                    let protocol = self.place.protocol;
                                    text_field(
                                        ui,
                                        tr("places.path"),
                                        &mut self.place.path,
                                        tr(path_hint(protocol)),
                                    );
                                    if self.place.protocol != Protocol::Nfs {
                                        text_field(
                                            ui,
                                            tr("places.user"),
                                            &mut self.place.user,
                                            tr(user_hint(protocol)),
                                        );
                                        ui.label(tr("places.password"));
                                        ui.add(
                                            TextEdit::singleline(&mut *self.password)
                                                .password(true)
                                                .desired_width(370.)
                                                .margin(egui::Margin::symmetric(8, 5))
                                                .background_color(egui::Color32::from_rgb(
                                                    240, 243, 248,
                                                ))
                                                .hint_text(tr("places.password_hint")),
                                        )
                                        .on_hover_text(tr("places.password_help"));
                                        ui.end_row();
                                    }
                                });
                            if self.place.protocol != Protocol::Nfs {
                                ui.add_space(5.);
                                ui.collapsing(tr("places.advanced"), |ui| {
                                    Grid::new("vetrune-places-advanced")
                                        .num_columns(2)
                                        .spacing([12., 8.])
                                        .min_col_width(110.)
                                        .show(ui, |ui| {
                                            text_field(
                                                ui,
                                                tr("places.port"),
                                                &mut self.port,
                                                tr("places.port_hint"),
                                            );
                                            if self.place.protocol == Protocol::Smb {
                                                text_field(
                                                    ui,
                                                    tr("places.domain"),
                                                    &mut self.place.domain,
                                                    tr("places.domain_hint"),
                                                );
                                            }
                                        });
                                });
                            } else {
                                ui.small(tr("places.nfs_no_credentials"));
                            }
                            if self.place.protocol == Protocol::Sftp {
                                ui.small(tr("places.sftp_agent_hint"));
                            }
                            if self.place.protocol == Protocol::WebDav {
                                ui.small(tr("places.webdav_https_hint"));
                            }
                        });
                    ui.checkbox(&mut self.pinned, tr("places.pin"));
                });

                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(tr("places.connecting"));
                    });
                }
                if !self.validation.is_empty() {
                    ui.colored_label(egui::Color32::DARK_RED, &self.validation);
                }
                if !error.is_empty() && self.validation.is_empty() {
                    ui.colored_label(egui::Color32::DARK_RED, error);
                }
                ui.add_space(8.);
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let connect = ui.add_enabled(
                        !busy,
                        crate::theme::palette().primary_action(tr("places.connect")),
                    );
                    if connect.clicked() {
                        result = self.try_submit();
                    }
                    if ui
                        .add_enabled(!busy, vetrune_ui::action(tr("Cancel")))
                        .clicked()
                    {
                        close = true;
                    }
                });
            });

        let enter = ctx.input(|input| input.key_pressed(Key::Enter));
        let escape = ctx.input(|input| input.key_pressed(Key::Escape));
        if escape && !busy {
            return Some(Submit::Cancel);
        }
        if enter && result.is_none() && !busy {
            return self.try_submit();
        }
        if close { Some(Submit::Cancel) } else { result }
    }

    fn protocol(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("places.protocol"));
            for protocol in [
                Protocol::Smb,
                Protocol::Sftp,
                Protocol::WebDav,
                Protocol::Nfs,
            ] {
                ui.selectable_value(&mut self.place.protocol, protocol, protocol.title());
            }
        });
        if self.place.protocol != self.last_protocol {
            self.password = Zeroizing::default();
            self.port.clear();
            self.place.domain.clear();
            if self.place.protocol == Protocol::Nfs {
                self.place.user.clear();
            }
            self.last_protocol = self.place.protocol;
        }
    }

    fn try_submit(&mut self) -> Option<Submit> {
        let place = self.validate()?;
        let password = std::mem::take(&mut self.password);
        Some(Submit::Connect(place, password, self.pinned))
    }

    fn validate(&mut self) -> Option<Place> {
        self.validation.clear();
        let host = self.place.host.trim();
        let path = self.place.path.trim();
        if host.is_empty()
            || host.contains('/')
            || host.contains("://")
            || host.chars().any(char::is_whitespace)
        {
            self.validation = tr("places.invalid_host").to_owned();
            return None;
        }
        if !path.starts_with('/') || path.contains('\0') {
            self.validation = tr("places.invalid_path").to_owned();
            return None;
        }
        if self.place.protocol == Protocol::Nfs {
            self.place.user.clear();
            self.password = Zeroizing::default();
            self.place.port = None;
        }
        self.place.host = host.to_owned();
        self.place.path = path.to_owned();
        if self.place.protocol != Protocol::Nfs {
            if !self.port.trim().is_empty() {
                match self.port.trim().parse::<u16>() {
                    Ok(port) if port > 0 => self.place.port = Some(port),
                    _ => {
                        self.validation = tr("places.invalid_port").to_owned();
                        return None;
                    }
                }
            } else {
                self.place.port = None;
            }
        }
        if self.place.protocol == Protocol::Sftp {
            if self.place.user.trim().is_empty() {
                self.validation = tr("places.sftp_user_required").to_owned();
                return None;
            }
        }
        Some(self.place.clone())
    }
}

fn text_field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) {
    ui.label(label);
    ui.add(
        TextEdit::singleline(value)
            .desired_width(370.)
            .margin(egui::Margin::symmetric(8, 5))
            .background_color(egui::Color32::from_rgb(240, 243, 248))
            .hint_text(hint),
    );
    ui.end_row();
}
