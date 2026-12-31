//! User-facing controls for the optional Vetrune Power tuning session.
//!
//! This panel is intentionally a chooser. The privileged application path is
//! owned by `optimization`; the UI only reports detected controls and returns
//! an explicitly requested bit mask or stop command.

use super::{
    optimization::{Phase, Status},
    tuning::{Kind, Knob},
};
use crate::i18n::tr;
use eframe::egui::{self, RichText, Ui};

fn key(kind: Kind) -> &'static str {
    match kind {
        Kind::Aspm => "aspm",
        Kind::Usb => "usb",
        Kind::Wifi => "wifi",
        Kind::Nvme => "nvme",
        Kind::Gpu => "gpu",
        Kind::Epp => "epp",
        Kind::Boost => "boost",
        Kind::Sleep => "sleep",
    }
}

fn label(kind: Kind) -> String {
    tr(&format!("power.optimize.{}", key(kind))).to_owned()
}

fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Off => "power.optimize.phase.off",
        Phase::Authorizing => "power.optimize.phase.authorizing",
        Phase::Waiting => "power.optimize.phase.waiting",
        Phase::Saving => "power.optimize.phase.saving",
        Phase::Light => "power.optimize.phase.light",
        Phase::Blocked => "power.optimize.phase.blocked",
        Phase::Failed => "power.optimize.phase.failed",
        Phase::Denied => "power.optimize.phase.denied",
        Phase::Conflict => "power.optimize.phase.conflict",
        Phase::RestoreFailed => "power.optimize.phase.restore_failed",
        Phase::Stopping => "power.optimize.phase.stopping",
    }
}

fn active(phase: Phase) -> bool {
    matches!(
        phase,
        Phase::Authorizing
            | Phase::Waiting
            | Phase::Saving
            | Phase::Light
            | Phase::Blocked
            | Phase::Stopping
    )
}

fn details(knob: &Knob) -> String {
    let status = knob
        .status
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(|value| format!(" · {value}"))
        .unwrap_or_default();
    format!("{}: {} → {}{}", knob.id, knob.current, knob.saving, status)
}

/// Draw the optional tuning controls.
///
/// The returned value is an action. A non-zero value requests applying that
/// bit mask, while `Some(0)` requests stopping an active session. Selection
/// changes are stored in `settings` but do not start a privileged operation.
pub(super) fn show(
    ui: &mut Ui,
    settings: &mut u8,
    devices: &[Knob],
    status: &Status,
    enabled: bool,
) -> Option<u8> {
    ui.strong(tr("power.optimize.heading"));
    ui.small(tr("power.optimize.summary"));

    let phase = status.phase;
    if phase != Phase::Off {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("power.optimize.status"));
            ui.strong(tr(phase_label(phase)));
            if status.changed > 0 {
                ui.small(format!(" · {}", status.changed));
            }
        });
    }

    let mut action = None;
    let stop_enabled = active(phase) && phase != Phase::Stopping;
    if stop_enabled {
        if ui
            .add(vetrune_ui::action(tr("power.optimize.stop")))
            .clicked()
        {
            action = Some(0);
        }
    }

    let mut selected = if active(phase) {
        status.selected
    } else {
        *settings
            & devices
                .iter()
                .fold(0u8, |mask, item| mask | item.kind.bit())
    };
    for &kind in Kind::ALL.iter() {
        let bit = kind.bit();
        let count = devices.iter().filter(|knob| knob.kind == kind).count();
        let supported = count > 0;
        ui.horizontal_wrapped(|ui| {
            let mut checked = selected & bit != 0;
            let response = ui.add_enabled(
                supported && !active(phase),
                egui::Checkbox::new(&mut checked, label(kind)),
            );
            if response.changed() {
                if checked {
                    selected |= bit;
                } else {
                    selected &= !bit;
                }
            }
            if !supported {
                ui.weak(tr("power.optimize.unsupported"));
            } else {
                ui.small(count.to_string());
            }
        });
    }
    *settings = selected;

    if devices.iter().any(|knob| knob.kind == Kind::Sleep) {
        ui.label(
            RichText::new(tr("power.optimize.sleep_warning"))
                .small()
                .weak(),
        );
    }
    if devices.iter().any(|knob| knob.kind == Kind::Wifi) {
        ui.label(
            RichText::new(tr("power.optimize.wifi_warning"))
                .small()
                .weak(),
        );
    } else if !super::tuning::wifi_available() {
        ui.label(RichText::new(tr("power.optimize.iw")).small().weak());
    }
    if !devices.is_empty() {
        ui.collapsing(tr("power.optimize.details"), |ui| {
            for knob in devices {
                ui.weak(format!("{} · {}", label(knob.kind), details(knob)));
            }
        });
    }
    if !enabled && !active(phase) {
        ui.label(
            RichText::new(tr("power.optimize.unavailable"))
                .small()
                .weak(),
        );
    }

    if enabled && selected != 0 && !active(phase) {
        if ui
            .add(crate::theme::palette().primary_action(tr("power.optimize.apply")))
            .clicked()
        {
            action = Some(selected);
        }
    }
    action
}
