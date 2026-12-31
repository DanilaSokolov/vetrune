//! Settings UI for the Rust `vetrune-diag` helper.

use eframe::egui::*;
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Status,
    Logs,
    Crashes,
    Report,
    SaveReport,
    Issue,
    DebugStatus,
    DebugOn,
    DebugOff,
}

struct ResultMessage {
    operation: Operation,
    text: String,
    success: bool,
}

#[derive(Default)]
pub(crate) struct DiagnosticsPanel {
    pending: Option<Receiver<ResultMessage>>,
    status: String,
    logs: String,
    crashes: String,
    report: String,
    issue_url: String,
    debug_enabled: bool,
    initialized: bool,
    message: String,
}

impl DiagnosticsPanel {
    pub(crate) fn show(&mut self, ui: &mut Ui, card: Frame, scale: f32) {
        self.receive(ui.ctx());
        if !self.initialized {
            self.initialized = true;
            self.run(Operation::DebugStatus, Vec::new());
        }
        ScrollArea::vertical()
            .id_salt("settings-diagnostics")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                card.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.strong(crate::i18n::tr("diagnostics.title"));
                    ui.add_space(4. * scale);
                    ui.label(crate::i18n::tr("diagnostics.description"));
                    ui.add_space(9. * scale);
                    ui.horizontal_wrapped(|ui| {
                        let busy = self.pending.is_some();
                        if ui
                            .add_enabled(
                                !busy,
                                crate::theme::palette()
                                    .primary_action(crate::i18n::tr("diagnostics.status")),
                            )
                            .clicked()
                        {
                            self.run(Operation::Status, Vec::new());
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                vetrune_ui::action(crate::i18n::tr("diagnostics.logs")),
                            )
                            .clicked()
                        {
                            self.run(Operation::Logs, vec!["--limit".into(), "100".into()]);
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                vetrune_ui::action(crate::i18n::tr("diagnostics.crashes")),
                            )
                            .clicked()
                        {
                            self.run(Operation::Crashes, Vec::new());
                        }
                        if busy {
                            ui.spinner();
                            ui.weak(crate::i18n::tr("diagnostics.working"));
                        }
                    });
                    if !self.status.is_empty() {
                        section(ui, "diagnostics.status_heading", &self.status, 11);
                    }
                    if !self.logs.is_empty() {
                        section(ui, "diagnostics.logs_heading", &self.logs, 7);
                    }
                    if !self.crashes.is_empty() {
                        section(ui, "diagnostics.crashes_heading", &self.crashes, 5);
                    }
                    ui.add_space(8. * scale);
                    ui.separator();
                    ui.add_space(6. * scale);
                    ui.strong(crate::i18n::tr("diagnostics.report_heading"));
                    ui.label(crate::i18n::tr("diagnostics.report_description"));
                    ui.horizontal_wrapped(|ui| {
                        let busy = self.pending.is_some();
                        if ui
                            .add_enabled(
                                !busy,
                                crate::theme::palette()
                                    .primary_action(crate::i18n::tr("diagnostics.preview")),
                            )
                            .clicked()
                        {
                            self.run(Operation::Report, vec!["--preview".into()]);
                        }
                        if ui
                            .add_enabled(
                                !busy && !self.report.is_empty(),
                                vetrune_ui::action(crate::i18n::tr("diagnostics.save")),
                            )
                            .clicked()
                        {
                            self.run(Operation::SaveReport, Vec::new());
                        }
                        if ui
                            .add_enabled(
                                !busy && !self.report.is_empty(),
                                vetrune_ui::action(crate::i18n::tr("diagnostics.issue")),
                            )
                            .clicked()
                        {
                            self.run(Operation::Issue, Vec::new());
                        }
                    });
                    if !self.message.is_empty() {
                        ui.add_space(5. * scale);
                        ui.small(&self.message);
                    }
                    if !self.issue_url.is_empty() {
                        ui.add_space(5. * scale);
                        ui.label(crate::i18n::tr("diagnostics.issue_ready"));
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .button(crate::i18n::tr("diagnostics.open_issue"))
                                .clicked()
                            {
                                let url = self.issue_url.clone();
                                thread::spawn(move || {
                                    let _ = Command::new("xdg-open").arg(url).status();
                                });
                            }
                        });
                    }
                    ui.add_space(8. * scale);
                    ui.separator();
                    ui.add_space(6. * scale);
                    if !self.report.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(crate::i18n::tr("diagnostics.preview_heading"));
                            if ui
                                .add(vetrune_ui::action(crate::i18n::tr("diagnostics.copy")))
                                .clicked()
                            {
                                ui.ctx().copy_text(self.report.clone());
                            }
                        });
                        output_box(ui, "report-preview", &self.report, 195. * scale);
                        ui.separator();
                    }
                    ui.strong(crate::i18n::tr("diagnostics.debug_heading"));
                    ui.label(crate::i18n::tr("diagnostics.debug_description"));
                    ui.horizontal_wrapped(|ui| {
                        let busy = self.pending.is_some();
                        ui.label(if self.debug_enabled {
                            crate::i18n::tr("diagnostics.debug_on")
                        } else {
                            crate::i18n::tr("diagnostics.debug_off")
                        });
                        if ui
                            .add_enabled(
                                !busy,
                                vetrune_ui::action(crate::i18n::tr("diagnostics.enable_debug")),
                            )
                            .clicked()
                        {
                            self.run(Operation::DebugOn, Vec::new());
                        }
                        if ui
                            .add_enabled(
                                !busy,
                                vetrune_ui::action(crate::i18n::tr("diagnostics.disable_debug")),
                            )
                            .clicked()
                        {
                            self.run(Operation::DebugOff, Vec::new());
                        }
                    });
                    ui.add_space(7. * scale);
                    ui.small(crate::i18n::tr("diagnostics.privacy"));
                });
            });
    }

    fn receive(&mut self, ctx: &Context) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                self.message = crate::i18n::tr("diagnostics.helper_error").into();
                return;
            }
        };
        self.pending = None;
        if !result.success {
            self.message = result.text;
            return;
        }
        match result.operation {
            Operation::Status => {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&result.text) {
                    if let Some(enabled) = value["runtime"]["debug_logging"].as_bool() {
                        self.debug_enabled = enabled;
                    }
                }
                self.status = display_output(&result.text);
            }
            Operation::Logs => self.logs = display_output(&result.text),
            Operation::Crashes => self.crashes = display_output(&result.text),
            Operation::Report => {
                self.report = result.text;
                self.issue_url.clear();
                self.message = crate::i18n::tr("diagnostics.preview_ready").into();
            }
            Operation::SaveReport => {
                self.message = serde_json::from_str::<serde_json::Value>(&result.text)
                    .ok()
                    .and_then(|value| {
                        value
                            .get("saved")
                            .and_then(|saved| saved.as_str())
                            .map(|path| format!("{}: {path}", crate::i18n::tr("diagnostics.saved")))
                    })
                    .unwrap_or(result.text)
            }
            Operation::Issue => {
                if result
                    .text
                    .starts_with("https://github.com/DanilaSokolov/vetrune/issues/new?")
                {
                    self.issue_url = result.text;
                } else {
                    self.message = crate::i18n::tr("diagnostics.helper_error").into();
                }
            }
            Operation::DebugStatus => {
                self.debug_enabled = serde_json::from_str::<serde_json::Value>(&result.text)
                    .ok()
                    .and_then(|value| value.get("enabled").and_then(|enabled| enabled.as_bool()))
                    .unwrap_or(false);
            }
            Operation::DebugOn => self.debug_enabled = true,
            Operation::DebugOff => self.debug_enabled = false,
        }
    }

    fn run(&mut self, operation: Operation, args: Vec<String>) {
        if self.pending.is_some() {
            return;
        }
        self.message.clear();
        let input = matches!(operation, Operation::SaveReport | Operation::Issue)
            .then(|| self.report.clone());
        let (sender, receiver) = mpsc::channel();
        self.pending = Some(receiver);
        thread::spawn(move || {
            let _ = sender.send(run_command(operation, args, input));
        });
    }
}

fn display_output(text: &str) -> String {
    use crate::i18n::tr;
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return tr("diagnostics.helper_error").to_owned();
    };
    if let Some(services) = value.get("services") {
        let snap = &value["snapshot"];
        let mut lines = vec![format!(
            "Vetrune {} · {} · {} · {}",
            snap["version"].as_str().unwrap_or("—"),
            snap["distro"].as_str().unwrap_or("—"),
            snap["kernel"].as_str().unwrap_or("—"),
            snap["session"].as_str().unwrap_or("—")
        )];
        if let Some(outputs) = snap["outputs"].as_array() {
            for output in outputs {
                let name = output["connector"].as_str().unwrap_or("—");
                let mode = output["mode"].as_str().unwrap_or("—");
                let scale = output["scale_milli"].as_u64().unwrap_or(0);
                let mut line = format!("{name}  ·  {mode}");
                if scale > 0 {
                    line.push_str(&format!("  ·  {}%", scale / 10));
                }
                lines.push(line);
            }
        }
        for (name, active) in [
            (tr("diagnostics.desktop"), &services["desktop"]["running"]),
            (
                tr("diagnostics.compositor"),
                &services["compositor"]["running"],
            ),
            ("Wayland", &services["wayland"]),
            ("D-Bus", &services["dbus"]),
            ("PipeWire", &services["pipewire"]),
            ("NetworkManager", &services["network_manager"]),
            ("Bluetooth", &services["bluetooth"]),
        ] {
            let status = if active.as_bool() == Some(true) {
                tr("diagnostics.active")
            } else {
                tr("diagnostics.unknown")
            };
            lines.push(format!("{name}  ·  {status}"));
        }
        return lines.join("\n");
    }
    for key in ["events", "crashes"] {
        let Some(items) = value[key].as_array() else {
            continue;
        };
        if items.is_empty() {
            return tr(if key == "events" {
                "diagnostics.no_events"
            } else {
                "diagnostics.no_crashes"
            })
            .to_owned();
        }
        let mut lines = Vec::new();
        for item in items {
            let time = item["ts"]
                .as_i64()
                .and_then(chrono::DateTime::from_timestamp_millis)
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%d.%m %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();
            let component = item["component"].as_str().unwrap_or("—");
            let detail = if let Some(event) = item["event"].as_str() {
                let label = match event {
                    "started" => tr("diagnostics.started"),
                    "stopped" => tr("diagnostics.stopped"),
                    "failed" => tr("diagnostics.failed"),
                    "panic" => tr("diagnostics.panic"),
                    _ => event,
                };
                format!("{}  {label}", item["level"].as_str().unwrap_or(""))
            } else if let Some(signal) = item["signal"].as_u64() {
                format!("{} {signal}", tr("diagnostics.signal"))
            } else {
                format!(
                    "{} · L{}",
                    tr("diagnostics.panic"),
                    item["line"].as_u64().unwrap_or(0)
                )
            };
            lines.push(format!("{time}  {component}  {detail}"));
        }
        if key == "events" {
            lines.reverse();
        }
        return lines.join("\n");
    }
    tr("diagnostics.helper_error").to_owned()
}

fn output_box(ui: &mut Ui, id: &str, value: &str, height: f32) {
    ScrollArea::vertical()
        .id_salt(id)
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add(
                Label::new(RichText::new(value).monospace())
                    .wrap()
                    .selectable(true),
            );
        });
}

fn section(ui: &mut Ui, title: &str, value: &str, rows: usize) {
    ui.add_space(6.);
    ui.label(crate::i18n::tr(title));
    output_box(
        ui,
        title,
        value,
        ui.text_style_height(&TextStyle::Monospace) * rows as f32,
    );
}

fn helper() -> std::path::PathBuf {
    if let Ok(executable) = std::env::current_exe() {
        if let Some(parent) = executable.parent() {
            let sibling = parent.join("vetrune-diag");
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    "vetrune-diag".into()
}

fn run_command(
    operation: Operation,
    mut args: Vec<String>,
    input: Option<String>,
) -> ResultMessage {
    let subcommand = match operation {
        Operation::Status => "status",
        Operation::Logs => "logs",
        Operation::Crashes => "crashes",
        Operation::Report => "report",
        Operation::SaveReport | Operation::Issue => "",
        Operation::DebugStatus | Operation::DebugOn | Operation::DebugOff => "debug",
    };
    if !subcommand.is_empty() {
        args.insert(0, subcommand.into());
    }
    match operation {
        Operation::SaveReport => args = vec!["report".into(), "--save-preview".into()],
        Operation::Issue => args = vec!["issue".into(), "--preview".into()],
        Operation::DebugStatus => args.push("status".into()),
        Operation::DebugOn => args.push("on".into()),
        Operation::DebugOff => args.push("off".into()),
        _ => {}
    }
    let mut child = match Command::new(helper())
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return ResultMessage {
                operation,
                text: format!("{}: {error}", crate::i18n::tr("diagnostics.helper_error")),
                success: false,
            };
        }
    };
    if let Some(input) = input {
        if let Some(mut stdin) = child.stdin.take() {
            thread::spawn(move || {
                let _ = stdin.write_all(input.as_bytes());
            });
        }
    }
    let mut stdout = child
        .stdout
        .take()
        .map(|stream| thread::spawn(move || read_bounded(stream)));
    let mut stderr = child
        .stderr
        .take()
        .map(|stream| thread::spawn(move || read_bounded(stream)));
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut text = stdout
                    .take()
                    .and_then(|reader| reader.join().ok())
                    .unwrap_or_default();
                if text.is_empty() {
                    text = stderr
                        .take()
                        .and_then(|reader| reader.join().ok())
                        .unwrap_or_default();
                }
                return ResultMessage {
                    operation,
                    text: String::from_utf8_lossy(&text).trim().into(),
                    success: status.success(),
                };
            }
            Ok(None) if start.elapsed() < COMMAND_TIMEOUT => {
                thread::sleep(Duration::from_millis(40))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout.take().and_then(|reader| reader.join().ok());
                let _ = stderr.take().and_then(|reader| reader.join().ok());
                return ResultMessage {
                    operation,
                    text: crate::i18n::tr("diagnostics.timeout").into(),
                    success: false,
                };
            }
            Err(error) => {
                return ResultMessage {
                    operation,
                    text: error.to_string(),
                    success: false,
                };
            }
        }
    }
}

fn read_bounded(mut reader: impl Read) -> Vec<u8> {
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(size) => {
                if output.len() < MAX_OUTPUT {
                    output.extend_from_slice(&buffer[..size.min(MAX_OUTPUT - output.len())]);
                }
            }
            Err(_) => break,
        }
    }
    output
}
