mod config;
mod settings;

use crate::{
    display::{TERMINAL_HEADER, WINDOW_RADIUS},
    i18n::tr,
    theme::{self, rgb},
};
use config::{Config, ConnectionProfile, Cursor, ProfileKind, Shell};
use eframe::egui::{
    self, Align, Align2, Color32, Context, Event, FontId, Frame, Id, Key, Layout, Modal, Pos2,
    Rect, ScrollArea, Sense, Stroke, StrokeKind, Vec2, ViewportCommand, Visuals,
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use settings::Settings;
use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use vetrune_ui::frames::pill;
use vetrune_ui::window::{RESIZE_EDGE, resizable_frame};

const DEFAULT_ROWS: u16 = 24;
const DEFAULT_COLS: u16 = 80;
const SUDO: &str = "/usr/bin/sudo";

pub(crate) fn validated_profile_json(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let config: Config = serde_json::from_slice(bytes)?;
    config.validate()?;
    Ok(serde_json::to_vec_pretty(&config)?)
}
pub fn run() -> eframe::Result {
    run_mode(None)
}

/// A fixed transaction, selected by the installed OS. No shell interpolation.
pub fn system_upgrade() -> eframe::Result {
    let success = Arc::new(AtomicBool::new(false));
    run_mode(Some(success.clone()))?;
    // Propagate a failed sudo/pacman process to the Store after the user
    // has read the final output and closed the window.
    if !success.load(Ordering::Acquire) {
        std::process::exit(1);
    }
    Ok(())
}

fn run_mode(result: Option<Arc<AtomicBool>>) -> eframe::Result {
    let upgrade = result.is_some();
    let requested_profile = std::env::args_os()
        .skip(1)
        .collect::<Vec<_>>()
        .windows(2)
        .find(|args| args[0] == "--terminal-profile")
        .and_then(|args| args[1].to_str().map(str::to_owned));
    let app_id = if upgrade {
        "vetrune-arch-upgrade"
    } else {
        "vetrune-terminal"
    };
    let title = if upgrade {
        tr("terminal.upgrade.title")
    } else {
        tr("Terminal")
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id(app_id)
            .with_title(title)
            .with_inner_size(crate::display::window([760.0, 460.0]))
            .with_min_inner_size(crate::display::minimum([520.0, 260.0]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };

    eframe::run_native(
        app_id,
        options,
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            let settings = Settings::load();
            let shell = [settings.active.shell, Shell::Bash, Shell::Sh]
                .into_iter()
                .find(|s| s.path().is_some())
                .unwrap_or(Shell::Bash);
            let session = if upgrade {
                PtySession::system_upgrade(
                    DEFAULT_ROWS,
                    DEFAULT_COLS,
                    cc.egui_ctx.clone(),
                    settings.active.scrollback,
                )
            } else if let Some(name) = requested_profile.as_deref() {
                let profile = settings
                    .active
                    .profiles
                    .iter()
                    .find(|profile| profile.name == name)
                    .ok_or_else(|| tr("terminal.profile.not_found").to_owned());
                profile.and_then(|profile| {
                    PtySession::profile(
                        DEFAULT_ROWS,
                        DEFAULT_COLS,
                        cc.egui_ctx.clone(),
                        profile,
                        settings.active.scrollback,
                    )
                })
            } else {
                PtySession::shell(
                    DEFAULT_ROWS,
                    DEFAULT_COLS,
                    cc.egui_ctx.clone(),
                    shell,
                    settings.active.scrollback,
                )
            };
            let (session, error) = match session {
                Ok(session) => (Some(session), None),
                Err(error) => (None, Some(error)),
            };
            let initial_profile = requested_profile.as_deref().and_then(|name| {
                settings
                    .active
                    .profiles
                    .iter()
                    .find(|profile| profile.name == name)
                    .cloned()
            });
            Ok(Box::new(TerminalApp {
                watch: Default::default(),
                session,
                error,
                settings,
                shell,
                upgrade,
                result,
                upgrade_exit_code: None,
                close_warning: false,
                profile: initial_profile,
                profile_dialog: false,
                profile_draft: None,
                profile_selected: 0,
                profile_error: String::new(),
            }))
        }),
    )
}

struct PtySession {
    parser: Arc<Mutex<vt100::Parser>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    output: mpsc::Receiver<Vec<u8>>,
    size: PtySize,
}

impl PtySession {
    fn shell(
        rows: u16,
        cols: u16,
        ctx: Context,
        shell: Shell,
        scrollback: usize,
    ) -> Result<Self, String> {
        let mut command = CommandBuilder::new(
            shell
                .path()
                .ok_or_else(|| tr("terminal.unavailable").to_owned())?,
        );
        if let Some(proxy) = crate::session_proxy::Proxy::load() {
            for (key, value) in proxy.vars() {
                if value.is_empty() {
                    command.env_remove(key);
                } else {
                    command.env(key, value);
                }
            }
        }
        command.env("HISTCONTROL", "ignoreboth");
        command.args(["-i"]);
        command.env("LANG", "C.UTF-8");
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        Self::spawn(rows, cols, ctx, command, scrollback)
    }

    fn system_upgrade(
        rows: u16,
        cols: u16,
        ctx: Context,
        scrollback: usize,
    ) -> Result<Self, String> {
        use crate::packages::updates;
        let op = std::env::args().nth(1).unwrap_or_default();
        let mut command = if matches!(op.as_str(), "--firmware-check" | "--firmware-update")
            && updates::firmware_available()
        {
            let mut command = CommandBuilder::new("/usr/bin/fwupdmgr");
            command.arg(if op == "--firmware-check" {
                "get-updates"
            } else {
                "update"
            });
            command
        } else {
            let backend = updates::backend().ok_or_else(|| tr("updates.unavailable").to_owned())?;
            let refresh = match op.as_str() {
                "--refresh-apt" => true,
                "--system-upgrade" => false,
                "--arch-upgrade" if backend == updates::Backend::Pacman => false,
                _ => return Err(tr("updates.unavailable").to_owned()),
            };
            let args = backend
                .transaction(refresh)
                .ok_or_else(|| tr("updates.unavailable").to_owned())?;
            let mut command = CommandBuilder::new(SUDO);
            command.args(["-k", "-p", tr("updates.password"), "--"]);
            command.args(args);
            command
        };
        command.env("LANG", "C.UTF-8");
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        Self::spawn(rows, cols, ctx, command, scrollback)
    }

    fn profile(
        rows: u16,
        cols: u16,
        ctx: Context,
        profile: &ConnectionProfile,
        scrollback: usize,
    ) -> Result<Self, String> {
        if profile.target.trim().is_empty() {
            return Err(tr("terminal.profile.target_required").to_owned());
        }
        let command = match profile.kind {
            ProfileKind::Ssh => {
                let executable = ["/usr/bin/ssh", "/bin/ssh"]
                    .into_iter()
                    .map(std::path::PathBuf::from)
                    .find(|path| path.is_file())
                    .ok_or_else(|| tr("terminal.profile.ssh_missing").to_owned())?;
                let mut command = CommandBuilder::new(executable);
                // Host keys are checked against the user's normal OpenSSH
                // database. Unknown keys fail visibly instead of being
                // silently trusted by the desktop.
                // `ask` uses the user's normal ~/.ssh/known_hosts and lets the
                // interactive PTY show an explicit first-connection prompt.
                // It never silently accepts or replaces a changed key.
                command.args(["-tt", "-o", "StrictHostKeyChecking=ask"]);
                command.args(["-o", "ConnectTimeout=8"]);
                if profile.port != 22 {
                    command.arg("-p");
                    command.arg(profile.port.to_string());
                }
                let target = if profile.user.trim().is_empty() {
                    profile.target.clone()
                } else {
                    format!("{}@{}", profile.user.trim(), profile.target.trim())
                };
                command.arg("--");
                command.arg(target);
                command
            }
            ProfileKind::Container => {
                let executable = ["/usr/bin/docker", "/usr/bin/podman", "/bin/docker"]
                    .into_iter()
                    .map(std::path::PathBuf::from)
                    .find(|path| path.is_file())
                    .ok_or_else(|| tr("terminal.profile.container_missing").to_owned())?;
                let mut command = CommandBuilder::new(executable);
                command.args(["exec", "-it", "--", profile.target.trim(), "/bin/sh"]);
                command
            }
        };
        Self::spawn(rows, cols, ctx, command, scrollback)
    }

    fn spawn(
        rows: u16,
        cols: u16,
        ctx: Context,
        command: CommandBuilder,
        scrollback: usize,
    ) -> Result<Self, String> {
        let pty_system = native_pty_system();
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = pty_system
            .openpty(size)
            .map_err(|error| error.to_string())?;
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| error.to_string())?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| error.to_string())?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| error.to_string())?;
        let (tx, output) = mpsc::sync_channel(64);
        thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(size) => {
                        if tx.send(buffer[..size].to_vec()).is_err() {
                            break;
                        }
                        ctx.request_repaint();
                    }
                }
            }
            drop(tx);
            ctx.request_repaint();
        });

        Ok(Self {
            parser: Arc::new(Mutex::new(vt100::Parser::new(rows, cols, scrollback))),
            writer: Arc::new(Mutex::new(writer)),
            master: pair.master,
            child,
            output,
            size,
        })
    }

    fn pump(&mut self, ctx: &Context, exited: bool) {
        let mut parser = self.parser.lock().expect("terminal parser lock poisoned");
        for _ in 0..64 {
            match self.output.try_recv() {
                Ok(bytes) => parser.process(&bytes),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    // PTY EOF can precede the exit status by a few milliseconds.
                    if !exited {
                        ctx.request_repaint_after(Duration::from_millis(50));
                    }
                    return;
                }
            }
        }
        ctx.request_repaint();
    }

    fn write(&self, bytes: &[u8]) {
        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.write_all(bytes);
            let _ = writer.flush();
        }
    }

    fn resize(&mut self, size: PtySize) {
        if size != self.size && self.master.resize(size).is_ok() {
            if (size.rows, size.cols) != (self.size.rows, self.size.cols) {
                let mut parser = self.parser.lock().expect("terminal parser lock poisoned");
                // vt100 truncates from the bottom. Scroll the prompt into view before
                // shrinking, without writing any control bytes to the shell.
                let screen = parser.screen();
                let excess = (screen.cursor_position().0 + 1).saturating_sub(size.rows);
                if excess > 0 && !screen.alternate_screen() {
                    parser.process(format!("\x1b[{excess}S").as_bytes());
                }
                parser.set_size(size.rows, size.cols);
            }
            self.size = size;
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
    }
}

struct TerminalApp {
    watch: crate::watch::Watch,
    session: Option<PtySession>,
    error: Option<String>,
    settings: Settings,
    shell: Shell,
    upgrade: bool,
    result: Option<Arc<AtomicBool>>,
    upgrade_exit_code: Option<u32>,
    close_warning: bool,
    profile: Option<ConnectionProfile>,
    profile_dialog: bool,
    profile_draft: Option<Vec<ConnectionProfile>>,
    profile_selected: usize,
    profile_error: String,
}

impl eframe::App for TerminalApp {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if crate::i18n::changed(&mut self.watch, ctx, vec![config::path()]) {
            self.settings.reload();
            crate::i18n::refresh();
            ctx.send_viewport_cmd(ViewportCommand::Title(
                if self.upgrade {
                    tr("terminal.upgrade.title")
                } else {
                    tr("Terminal")
                }
                .into(),
            ));
        }
        let upgrade = self.upgrade;
        let mut upgrade_exit_code = None;
        if let Some(session) = self.session.as_mut() {
            session.pump(ctx, self.upgrade_exit_code.is_some());
            match session.child.try_wait() {
                Ok(Some(status)) if upgrade => {
                    upgrade_exit_code = Some(status.exit_code());
                }
                Ok(Some(_)) => {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
                _ => {}
            }
        }
        if let Some(code) = upgrade_exit_code {
            self.upgrade_exit_code.get_or_insert(code);
            if let Some(result) = &self.result {
                result.store(code == 0, Ordering::Release);
            }
        }
        if self.upgrade
            && self.upgrade_exit_code.is_none()
            && self.session.is_some()
            && ctx.input(|i| i.viewport().close_requested())
        {
            // Never let Drop kill an active pacman transaction. The user must
            // leave this window open until pacman exits normally.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_warning = true;
        }
        if !self.profile_dialog
            && !self.settings.is_open()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Comma))
        {
            self.settings.open();
        }
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ctx, |ui| {
                let outer = ui.max_rect();
                let header =
                    Rect::from_min_size(outer.min, Vec2::new(outer.width(), TERMINAL_HEADER));
                let pane = Rect::from_min_max(header.left_bottom(), outer.max);
                let (bg, fg) = settings::colors(&self.settings.active);
                let (surface, classic) = theme::inspect(|t| (t.surface, t.classic));
                let radius = WINDOW_RADIUS as u8;
                let p = ui.painter().clone();
                let chrome = surface.unwrap_or(rgb(0xf4f7fc));
                let tint = if classic || !crate::windows::wayland() {
                    chrome
                } else {
                    chrome.gamma_multiply(0.42)
                };
                p.rect_filled(
                    header,
                    egui::CornerRadius {
                        nw: radius,
                        ne: radius,
                        ..Default::default()
                    },
                    tint,
                );
                p.rect_filled(
                    pane,
                    egui::CornerRadius {
                        sw: radius,
                        se: radius,
                        ..Default::default()
                    },
                    bg,
                );
                p.rect_stroke(
                    outer,
                    radius,
                    Stroke::new(1_f32, Color32::from_white_alpha(88)),
                    StrokeKind::Inside,
                );

                let resize_hovered =
                    !self.profile_dialog && !self.settings.is_open() && resizable_frame(ui);

                let controls = Rect::from_center_size(
                    header.right_center() - Vec2::new(108., 0.),
                    Vec2::new(110., 30.),
                );
                let drag_rect = Rect::from_min_max(
                    header.min + Vec2::new(78., RESIZE_EDGE),
                    Pos2::new(
                        controls.left() - if self.upgrade { 6. } else { 114. },
                        header.bottom(),
                    ),
                );
                let drag = ui.interact(
                    drag_rect,
                    Id::new("terminal-title-bar"),
                    Sense::click_and_drag(),
                );
                vetrune_ui::window::title_bar(&drag);
                let mut font_size = self.settings.active.font_size;
                zoom_controls(ui, controls, &mut font_size);
                if font_size != self.settings.active.font_size {
                    self.settings.zoom(font_size);
                }
                let center = header.right_center() - Vec2::new(29., 0.);
                if settings_button(ui, center, self.settings.warning()).clicked() {
                    self.settings.open();
                }
                let profile_center = header.right_center() - Vec2::new(217., 0.);
                if !self.upgrade
                    && profile_button(ui, profile_center, self.active_profile()).clicked()
                {
                    self.profile_error.clear();
                    self.profile_dialog = true;
                    self.profile_draft = Some(self.settings.active.profiles.clone());
                }
                let config = &self.settings.active;
                let pad = f32::from(config.padding);
                let text = pane.shrink2(Vec2::new(pad, (pad * 0.72).round()));
                let grid = Grid::new(ui, text, config);
                if let Some(session) = self.session.as_mut() {
                    session.resize(grid.size);
                }
                if !self.upgrade || self.upgrade_exit_code.is_some() || self.session.is_none() {
                    crate::accessibility::window_controls(
                        ui,
                        header.left_center() + Vec2::new(23., 0.),
                    );
                }
                draw_title_bar(
                    &p,
                    header,
                    self.session.as_ref().map(|s| s.size),
                    self.shell,
                    self.upgrade,
                    self.upgrade_exit_code,
                    self.active_profile(),
                );
                // Keep the resize strips out of the terminal hit target. Apart from
                // avoiding a focus grab while resizing, this also keeps the text cursor
                // from overriding the native resize cursor at the left/right/bottom edge.
                let screen_area = pane.shrink2(Vec2::splat(RESIZE_EDGE));
                let screen = ui.interact(screen_area, Id::new("terminal-screen"), Sense::click());
                if screen.clicked() {
                    screen.request_focus();
                }
                // Process input before displaying the modal so even the frame
                // that closes it cannot forward text, paste or Escape to the PTY.
                let focused = !self.profile_dialog
                    && !self.settings.is_open()
                    && !self.close_warning
                    && self.upgrade_exit_code.is_none()
                    && ctx.input(|i| i.focused);
                if focused {
                    handle_input(ctx, self.session.as_ref(), config.scroll_on_input);
                }
                if !self.profile_dialog
                    && !self.settings.is_open()
                    && !resize_hovered
                    && screen.hovered()
                {
                    ctx.set_cursor_icon(egui::CursorIcon::Text);
                    handle_scroll(ctx, self.session.as_ref(), grid.cell.y);
                }
                let parser = self
                    .session
                    .as_ref()
                    .map(|s| s.parser.lock().expect("terminal parser lock poisoned"));
                let screen = parser.as_ref().map(|p| p.screen());
                let mut cursor = screen
                    .filter(|s| !s.hide_cursor() && s.scrollback() == 0)
                    .map(|_| config.cursor);
                if focused
                    && config.blink
                    && cursor.is_some()
                    && let Some(age) = crate::theme::caret_blink_age(ctx)
                {
                    let ms = (age.as_millis() % 1000) as u64;
                    if ms >= 500 {
                        cursor = None;
                    }
                    ctx.request_repaint_after(Duration::from_millis(500 - ms % 500));
                }
                draw_terminal(
                    &p.with_clip_rect(text),
                    text,
                    &grid,
                    screen,
                    self.error.as_deref(),
                    bg,
                    fg,
                    cursor,
                );
            });
        self.settings.show(ctx);
        self.show_profiles(ctx);
        self.show_close_warning(ctx);
    }
}

impl TerminalApp {
    fn active_profile(&self) -> Option<&ConnectionProfile> {
        self.profile.as_ref()
    }

    fn launch_profile(&mut self, name: &str) {
        let Some(executable) = std::env::current_exe().ok() else {
            self.profile_error = tr("terminal.profile.launch_failed").to_owned();
            return;
        };
        match std::process::Command::new(executable)
            .arg("--terminal-profile")
            .arg(name)
            .spawn()
        {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
                self.profile_error.clear()
            }
            Err(error) => self.profile_error = error.to_string(),
        }
    }

    fn show_profiles(&mut self, ctx: &Context) {
        if !self.profile_dialog {
            return;
        }
        let Some(mut draft) = self.profile_draft.take() else {
            self.profile_dialog = false;
            return;
        };
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut save = false;
        let mut connect = None;
        let mut open_files = None;
        let mut remove = None;
        let mut selected_index = self.profile_selected;
        Modal::new(Id::new("terminal-profiles"))
            .frame(vetrune_ui::frames::dialog())
            .show(ctx, |ui| {
                ui.set_width((ctx.screen_rect().width() - 56.).clamp(360., 590.));
                ui.heading(tr("terminal.profiles"));
                ui.label(tr("terminal.profiles_hint"));
                if !self.profile_error.is_empty() {
                    ui.colored_label(Color32::DARK_RED, &self.profile_error);
                }
                ui.add_space(7.);
                ScrollArea::vertical()
                    .max_height((ctx.screen_rect().height() - 330.).max(100.))
                    .show(ui, |ui| {
                        for (index, profile) in draft.iter_mut().enumerate() {
                            ui.horizontal_wrapped(|ui| {
                                let color = Color32::from_rgb(
                                    profile.color[0],
                                    profile.color[1],
                                    profile.color[2],
                                );
                                if ui
                                    .selectable_label(selected_index == index, &profile.name)
                                    .clicked()
                                {
                                    selected_index = index;
                                }
                                ui.colored_label(color, "●");
                                ui.weak(match profile.kind {
                                    ProfileKind::Ssh => format!("SSH · {}", profile.target),
                                    ProfileKind::Container => {
                                        format!("Container · {}", profile.target)
                                    }
                                });
                                if ui.add(vetrune_ui::action(tr("terminal.connect"))).clicked() {
                                    connect = Some(index);
                                }
                                if profile.kind == ProfileKind::Ssh
                                    && ui
                                        .add(vetrune_ui::action(tr("terminal.open_in_files")))
                                        .clicked()
                                {
                                    open_files = Some(index);
                                }
                                if ui.add(vetrune_ui::action(tr("terminal.remove"))).clicked() {
                                    remove = Some(index);
                                }
                            });
                        }
                    });
                if let Some(index) = remove.filter(|index| *index < draft.len()) {
                    draft.remove(index);
                    selected_index = selected_index.min(draft.len().saturating_sub(1));
                }
                if ui
                    .add(vetrune_ui::action(tr("terminal.add_profile")))
                    .clicked()
                {
                    draft.push(ConnectionProfile {
                        name: tr("terminal.new_profile").to_owned(),
                        ..Default::default()
                    });
                    selected_index = draft.len().saturating_sub(1);
                }
                ui.separator();
                if let Some(profile) = draft.get_mut(selected_index) {
                    let mut selected = profile.kind;
                    ui.horizontal(|ui| {
                        ui.label(tr("terminal.profile_name"));
                        ui.text_edit_singleline(&mut profile.name);
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr("terminal.profile_kind"));
                        ui.selectable_value(&mut selected, ProfileKind::Ssh, tr("terminal.ssh"));
                        ui.selectable_value(
                            &mut selected,
                            ProfileKind::Container,
                            tr("terminal.container"),
                        );
                        profile.kind = selected;
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr("terminal.profile_target"));
                        ui.text_edit_singleline(&mut profile.target);
                    });
                    if profile.kind == ProfileKind::Ssh {
                        ui.horizontal(|ui| {
                            ui.label(tr("terminal.profile_user"));
                            ui.text_edit_singleline(&mut profile.user);
                            ui.label(tr("terminal.profile_port"));
                            ui.add(egui::DragValue::new(&mut profile.port).range(1..=65535));
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label(tr("terminal.profile_color"));
                        let mut color =
                            Color32::from_rgb(profile.color[0], profile.color[1], profile.color[2]);
                        if ui.color_edit_button_srgba(&mut color).changed() {
                            profile.color =
                                color.to_array()[0..3].try_into().unwrap_or([93, 145, 255]);
                        }
                    });
                }
                ui.add_space(8.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    save = ui
                        .add(theme::palette().primary_action(tr("Save")))
                        .clicked();
                    close |= ui.add(vetrune_ui::action(tr("Cancel"))).clicked();
                });
            });
        self.profile_selected = selected_index;
        if connect.is_some() || open_files.is_some() {
            save = true;
        }
        let saved = if save {
            if self.settings.save_profiles(draft.clone()) {
                self.profile_dialog = false;
                self.profile_draft = None;
                true
            } else {
                self.profile_error = tr("terminal.profile.save_failed").to_owned();
                self.profile_draft = Some(draft);
                false
            }
        } else if close {
            self.profile_dialog = false;
            self.profile_draft = None;
            false
        } else {
            self.profile_draft = Some(draft);
            false
        };
        if saved {
            if let Some(index) = connect {
                if let Some(name) = self
                    .settings
                    .active
                    .profiles
                    .get(index)
                    .map(|profile| profile.name.clone())
                {
                    self.launch_profile(&name);
                }
            }
        }
        if saved && let Some(index) = open_files {
            if let Some(profile) = self.settings.active.profiles.get(index) {
                let user = if profile.user.is_empty() {
                    std::env::var("USER").unwrap_or_default()
                } else {
                    profile.user.clone()
                };
                if let Err(error) = crate::places::save_sftp_bookmark(
                    &profile.name,
                    &profile.target,
                    &user,
                    profile.port,
                    "/",
                ) {
                    self.profile_error = error.to_string();
                }
            }
        }
        if saved && !self.profile_error.is_empty() {
            self.profile_dialog = true;
            self.profile_draft = Some(self.settings.active.profiles.clone());
        }
    }

    fn show_close_warning(&mut self, ctx: &Context) {
        if !self.close_warning {
            return;
        }
        let mut keep_open = false;
        let modal = Modal::new(Id::new("terminal-upgrade-close"))
            .frame(vetrune_ui::frames::dialog())
            .show(ctx, |ui| {
                ui.set_width(410.);
                ui.heading(tr("terminal.upgrade.close_title"));
                ui.add_space(7.);
                ui.label(tr("terminal.upgrade.close_message"));
                ui.add_space(13.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(theme::palette().primary_action(tr("terminal.upgrade.keep_open")))
                        .clicked()
                    {
                        keep_open = true;
                    }
                });
            });
        if keep_open || modal.should_close() {
            self.close_warning = false;
        }
    }
}

struct Grid {
    size: PtySize,
    cell: Vec2,
    font: FontId,
}

impl Grid {
    fn new(ui: &egui::Ui, text: Rect, config: &Config) -> Self {
        let font = FontId::monospace(f32::from(config.font_size));
        let scale = ui.ctx().pixels_per_point();
        let cell = ui.fonts(|fonts| {
            let width = crate::display::snap(fonts.glyph_width(&font, 'M').max(1.), scale);
            let height = fonts
                .row_height(&font)
                .max(font.size * f32::from(config.line_height) / 100.);
            Vec2::new(width, crate::display::snap(height, scale))
        });
        let cols = (text.width() / cell.x).floor().max(2.) as u16;
        let rows = (text.height() / cell.y).floor().max(2.) as u16;
        let size = PtySize {
            rows,
            cols,
            pixel_width: (cell.x * f32::from(cols) * scale).round() as u16,
            pixel_height: (cell.y * f32::from(rows) * scale).round() as u16,
        };
        Self { size, cell, font }
    }
}

fn draw_title_bar(
    p: &egui::Painter,
    rect: Rect,
    size: Option<PtySize>,
    shell: Shell,
    upgrade: bool,
    exit_code: Option<u32>,
    profile: Option<&ConnectionProfile>,
) {
    let title = p.text(
        crate::display::snap_pos(p.ctx(), rect.left_center() + Vec2::new(91., 0.)),
        Align2::LEFT_CENTER,
        tr(if upgrade {
            "terminal.upgrade.title"
        } else {
            "Terminal"
        }),
        FontId::proportional(16.),
        rgb(0x20252c),
    );
    if let Some(size) = size
        && rect.width() >= 540.
    {
        let label = if upgrade {
            exit_code.map_or_else(
                || tr("terminal.upgrade.running").to_owned(),
                |code| format!("{}   ·   {}", tr("terminal.upgrade.finished"), code),
            )
        } else if let Some(profile) = profile {
            format!("{}   ·   {} × {}", profile.name, size.cols, size.rows)
        } else {
            format!("{}   ·   {} × {}", shell.name(), size.cols, size.rows)
        };
        let galley = p.layout_no_wrap(label, FontId::proportional(13.), rgb(0x435068));
        let half = galley.size().x * 0.5;
        let left = title.right() + 32. + half;
        let right = rect.right() - if upgrade { 170. } else { 282. } - half;
        if left > right {
            return;
        }
        let center = crate::display::snap_pos(
            p.ctx(),
            egui::pos2(rect.center().x.clamp(left, right), rect.center().y),
        );
        let label_rect = Rect::from_center_size(center, galley.size());
        p.galley(label_rect.min, galley, rgb(0x435068));
        let origin = label_rect.left_center() - Vec2::new(15., 0.);
        let stroke = Stroke::new(1.7_f32, theme::accent());
        p.add(egui::Shape::line(
            vec![
                origin + Vec2::new(-6., -4.5),
                origin + Vec2::new(-1.5, 0.),
                origin + Vec2::new(-6., 4.5),
            ],
            stroke,
        ));
        p.line_segment(
            [origin + Vec2::new(0., 4.5), origin + Vec2::new(6., 4.5)],
            stroke,
        );
    }
}

fn settings_button(ui: &mut egui::Ui, center: Pos2, warning: Option<String>) -> egui::Response {
    let rect = Rect::from_center_size(center, Vec2::splat(30.));
    let label = tr("terminal.title");
    let hit = ui.interact(rect, Id::new("terminal-settings-button"), Sense::click());
    hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let p = ui.painter();
    let ink = if hit.hovered() {
        theme::accent()
    } else {
        rgb(0x243043)
    };
    p.rect(
        rect,
        15,
        Color32::from_white_alpha(155),
        Stroke::new(1_f32, Color32::from_black_alpha(23)),
        StrokeKind::Inside,
    );
    for (x, y) in [(-2.5, -5.), (3., 0.), (-1., 5.)] {
        p.hline(
            center.x - 7. ..=center.x + 7.,
            center.y + y,
            Stroke::new(1.4_f32, ink),
        );
        p.circle_filled(center + Vec2::new(x, y), 2.3, ink);
    }
    if warning.is_some() {
        p.circle_filled(rect.right_top() + Vec2::new(-3., 3.), 4., rgb(0xd04536));
    }
    hit.on_hover_text(warning.unwrap_or_else(|| format!("{label}  ·  Ctrl+,")))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn profile_button(
    ui: &mut egui::Ui,
    center: Pos2,
    profile: Option<&ConnectionProfile>,
) -> egui::Response {
    let label = profile.map_or_else(|| tr("terminal.profiles"), |p| p.name.as_str());
    let rect = Rect::from_center_size(center, Vec2::new(98., 28.));
    let response = ui.interact(rect, Id::new("terminal-profile-button"), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr("terminal.profiles"))
    });
    let color = theme::accent();
    ui.painter().rect_filled(
        rect,
        13.,
        if response.hovered() {
            color.gamma_multiply(0.2)
        } else {
            Color32::from_white_alpha(145)
        },
    );
    if let Some(p) = profile {
        ui.painter().circle_filled(
            rect.left_center() + Vec2::new(9., 0.),
            4.,
            Color32::from_rgb(p.color[0], p.color[1], p.color[2]),
        );
    }
    let mut text = rect.shrink2(Vec2::new(6., 0.));
    if profile.is_some() {
        text.min.x += 10.;
    }
    ui.painter().with_clip_rect(text).text(
        text.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.),
        if response.hovered() {
            color
        } else {
            rgb(0x243043)
        },
    );
    response
        .on_hover_text(format!("{} · {}", tr("terminal.profiles"), label))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn zoom_controls(ui: &mut egui::Ui, rect: Rect, size: &mut u8) {
    let p = ui.painter().clone();
    p.add(pill().paint(rect.shrink2(Vec2::new(5., 3.))));
    for (step, hint) in [
        (-1, "Decrease text size"),
        (0, "Reset text size"),
        (1, "Increase text size"),
    ] {
        let center = rect.center() + Vec2::new(step as f32 * 36., 0.);
        let area = Rect::from_center_size(center, Vec2::new(34., 28.));
        let response = ui.interact(area, ui.id().with(("font", step)), Sense::click());
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr(hint)));
        let response = response
            .on_hover_text(tr(hint))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            response.surrender_focus();
            *size = if step == 0 {
                Config::default().font_size
            } else {
                (*size as i32 + step).clamp(10, 28) as u8
            };
        }
        let ink = if response.hovered() {
            p.rect_filled(area, 14, theme::accent().gamma_multiply(0.12));
            theme::accent()
        } else {
            rgb(0x243043)
        };
        match step {
            0 => {
                p.text(
                    center,
                    Align2::CENTER_CENTER,
                    size.to_string(),
                    FontId::proportional(14.),
                    ink,
                );
            }
            1 => crate::glyph::draw(&p, center, 18., "plus", ink),
            _ => {
                p.hline(
                    center.x - 6. ..=center.x + 6.,
                    center.y,
                    Stroke::new(1.3_f32, ink),
                );
            }
        }
    }
}

fn handle_input(ctx: &Context, session: Option<&PtySession>, follow: bool) {
    let Some(session) = session else { return };
    let events = ctx.input(|input| input.events.clone());
    let mut sent = false;
    for event in events {
        let bytes = match event {
            Event::Copy => vec![3],
            Event::Text(text) => text.into_bytes(),
            Event::Paste(text) => text.replace('\n', "\r").into_bytes(),
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => {
                let Some(bytes) = key_bytes(key, modifiers) else {
                    continue;
                };
                bytes
            }
            _ => continue,
        };
        if !sent
            && follow
            && let Ok(mut parser) = session.parser.lock()
        {
            parser.set_scrollback(0);
        }
        session.write(&bytes);
        sent = true;
    }
}

fn key_bytes(key: Key, modifiers: egui::Modifiers) -> Option<Vec<u8>> {
    if modifiers.ctrl || modifiers.command {
        let code = match key {
            Key::A => 1,
            Key::B => 2,
            Key::C => 3,
            Key::D => 4,
            Key::E => 5,
            Key::F => 6,
            Key::H => 8,
            Key::K => 11,
            Key::L => 12,
            Key::N => 14,
            Key::P => 16,
            Key::R => 18,
            Key::T => 20,
            Key::U => 21,
            Key::W => 23,
            Key::Z => 26,
            _ => return None,
        };
        return Some(vec![code]);
    }

    let bytes = match key {
        Key::Enter => b"\r".to_vec(),
        Key::Tab => b"\t".to_vec(),
        Key::Backspace => vec![0x7f],
        Key::Escape => vec![0x1b],
        Key::ArrowUp => b"\x1b[A".to_vec(),
        Key::ArrowDown => b"\x1b[B".to_vec(),
        Key::ArrowRight => b"\x1b[C".to_vec(),
        Key::ArrowLeft => b"\x1b[D".to_vec(),
        Key::Home => b"\x1b[H".to_vec(),
        Key::End => b"\x1b[F".to_vec(),
        Key::Insert => b"\x1b[2~".to_vec(),
        Key::Delete => b"\x1b[3~".to_vec(),
        Key::PageUp => b"\x1b[5~".to_vec(),
        Key::PageDown => b"\x1b[6~".to_vec(),
        Key::F1 => b"\x1bOP".to_vec(),
        Key::F2 => b"\x1bOQ".to_vec(),
        Key::F3 => b"\x1bOR".to_vec(),
        Key::F4 => b"\x1bOS".to_vec(),
        Key::F5 => b"\x1b[15~".to_vec(),
        Key::F6 => b"\x1b[17~".to_vec(),
        Key::F7 => b"\x1b[18~".to_vec(),
        Key::F8 => b"\x1b[19~".to_vec(),
        Key::F9 => b"\x1b[20~".to_vec(),
        Key::F10 => b"\x1b[21~".to_vec(),
        Key::F11 => b"\x1b[23~".to_vec(),
        Key::F12 => b"\x1b[24~".to_vec(),
        _ => return None,
    };
    Some(bytes)
}

fn handle_scroll(ctx: &Context, session: Option<&PtySession>, line_height: f32) {
    let Some(session) = session else { return };
    let delta = ctx.input(|input| input.smooth_scroll_delta.y);
    if delta.abs() < 0.5 {
        return;
    }
    let step = (delta.abs() / line_height).round().max(1.0) as usize;
    if let Ok(mut parser) = session.parser.lock() {
        let offset = parser.screen().scrollback();
        parser.set_scrollback(if delta > 0. {
            offset.saturating_add(step)
        } else {
            offset.saturating_sub(step)
        });
    }
}

fn draw_terminal(
    p: &egui::Painter,
    text_rect: Rect,
    grid: &Grid,
    screen: Option<&vt100::Screen>,
    error: Option<&str>,
    background: Color32,
    foreground: Color32,
    cursor: Option<Cursor>,
) {
    let Some(screen) = screen else {
        p.text(
            text_rect.left_top(),
            Align2::LEFT_TOP,
            error.unwrap_or(tr("Unable to start bash")),
            grid.font.clone(),
            Color32::from_rgb(255, 130, 130),
        );
        return;
    };
    let light = background.intensity() > 0.55;
    let (rows, cols) = screen.size();
    for row in 0..rows {
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            let mut fg = vt_color(cell.fgcolor(), foreground, light);
            let mut bg = vt_color(cell.bgcolor(), background, light);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            let cell_rect = Rect::from_min_size(
                text_rect.left_top()
                    + Vec2::new(col as f32 * grid.cell.x, row as f32 * grid.cell.y),
                grid.cell,
            );
            if bg != background {
                p.rect_filled(cell_rect, 0.0, bg);
            }
            let contents = cell.contents();
            if !contents.trim().is_empty() {
                let text = p.layout_no_wrap(contents, grid.font.clone(), fg);
                let pos = cell_rect.left_center() - Vec2::new(0., text.size().y * 0.5);
                if cell.bold() {
                    p.galley(pos + Vec2::new(0.75, 0.), text.clone(), fg);
                }
                p.galley(pos, text, fg);
            }
            if cell.underline() {
                p.line_segment(
                    [
                        Pos2::new(cell_rect.left(), cell_rect.bottom() - 2.0),
                        Pos2::new(cell_rect.right(), cell_rect.bottom() - 2.0),
                    ],
                    Stroke::new(1_f32, fg),
                );
            }
        }
    }
    if let Some(cursor) = cursor {
        let (cursor_row, cursor_col) = screen.cursor_position();
        if cursor_row < rows && cursor_col < cols {
            let cursor_rect = Rect::from_min_size(
                text_rect.left_top()
                    + Vec2::new(
                        cursor_col as f32 * grid.cell.x,
                        cursor_row as f32 * grid.cell.y,
                    ),
                grid.cell,
            );
            paint_cursor(p, cursor_rect, cursor, foreground);
        }
    }
}

fn paint_cursor(p: &egui::Painter, cell: Rect, cursor: Cursor, foreground: Color32) {
    let ink = theme::accent().lerp_to_gamma(foreground, 0.48);
    let mut rect = cell;
    rect.max.y -= 2.;
    let fill = match cursor {
        Cursor::Bar => {
            rect.max.x = rect.min.x + 1.7;
            ink
        }
        Cursor::Underline => {
            rect.min.y = rect.max.y - 2.;
            ink
        }
        Cursor::Block => ink.gamma_multiply(0.55),
    };
    p.rect_filled(rect, 0.5, fill);
}

fn vt_color(color: vt100::Color, default: Color32, light: bool) -> Color32 {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(index) => indexed_color(index, light),
    }
}

fn indexed_color(index: u8, light: bool) -> Color32 {
    const BASIC: [[u8; 3]; 16] = [
        [13, 19, 31],
        [255, 95, 91],
        [53, 207, 107],
        [255, 199, 83],
        [84, 145, 255],
        [192, 121, 255],
        [65, 211, 214],
        [218, 226, 241],
        [86, 103, 130],
        [255, 126, 122],
        [105, 235, 145],
        [255, 217, 128],
        [127, 177, 255],
        [221, 165, 255],
        [108, 231, 234],
        [255, 255, 255],
    ];
    const LIGHT: [[u8; 3]; 16] = [
        [20, 28, 42],
        [164, 28, 39],
        [15, 107, 55],
        [126, 77, 2],
        [27, 73, 164],
        [115, 41, 156],
        [0, 100, 114],
        [202, 208, 219],
        [93, 102, 119],
        [196, 43, 50],
        [14, 125, 63],
        [155, 96, 0],
        [24, 92, 200],
        [140, 53, 187],
        [0, 116, 132],
        [255, 255, 255],
    ];
    if index < 16 {
        let [r, g, b] = if light { &LIGHT } else { &BASIC }[index as usize];
        return Color32::from_rgb(r, g, b);
    }
    if index < 232 {
        let n = index - 16;
        let channel = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
        return Color32::from_rgb(channel(n / 36), channel((n / 6) % 6), channel(n % 6));
    }
    let shade = 8 + (index - 232) * 10;
    Color32::from_rgb(shade, shade, shade)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_keys() {
        assert_eq!(key_bytes(Key::C, egui::Modifiers::CTRL), Some(vec![3]));
        assert_eq!(
            key_bytes(Key::ArrowUp, egui::Modifiers::NONE).unwrap(),
            b"\x1b[A"
        );
        assert!(key_bytes(Key::A, egui::Modifiers::NONE).is_none());
    }
    #[test]
    fn pty_color_and_unicode() {
        let mut p = vt100::Parser::new(3, 30, 16);
        p.process("\x1b[32mПривет\x1b[0m".as_bytes());
        assert_eq!(p.screen().contents(), "Привет");
        assert_eq!(
            p.screen().cell(0, 0).unwrap().fgcolor(),
            vt100::Color::Idx(2)
        );
    }
}
