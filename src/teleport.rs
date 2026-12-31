//! Share one window with a paired Vetrune peer or a local browser audience.
pub(crate) mod lan;
pub(crate) mod session;
pub(crate) mod tls;

use crate::{appicons, display, i18n::tr};
use eframe::egui::*;
use session::{ClassAccess, ClassCommand, Event, Job, Session, Window};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
};
use vetrune_ui::{rgb, window};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const ID: &str = "vetrune-teleport";
pub const TITLE: &str = "Vetrune Teleport";

pub fn launch() -> std::io::Result<()> {
    let mut child = std::process::Command::new(std::env::current_exe()?)
        .arg("--teleport")
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
pub fn run(share: bool) -> eframe::Result {
    let (id, title) = if share {
        (crate::share::ID, crate::share::TITLE)
    } else {
        (ID, TITLE)
    };
    let viewport = ViewportBuilder::default()
        .with_app_id(id)
        .with_title(title)
        .with_icon(crate::brand::icon())
        .with_decorations(false)
        .with_transparent(true)
        .with_inner_size(display::window([802., 566.]))
        .with_min_inner_size(display::minimum([550., 435.]));
    eframe::run_native(
        id,
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            Ok(Box::new(Teleport::new(
                &cc.egui_ctx,
                if share { Job::Sources } else { Job::List },
                share,
            )))
        }),
    )
}

enum Page {
    Choose,
    Connecting,
    Invite(String),
    ClassPreview,
    Pair(String, bool),
    Live,
    Classroom,
    End(&'static str),
}
struct Teleport {
    output_watch: crate::watch::Watch,
    share: bool,
    screen: bool,
    tab: u8,
    projector: crate::share::projector::Projector,
    join: crate::share::Join,
    session: Session,
    page: Page,
    viewing: bool,
    windows: Vec<Window>,
    lans: Vec<lan::Lan>,
    selected: usize,
    peers: Vec<lan::Peer>,
    texture: Option<TextureHandle>,
    source: String,
    peer: String,
    classroom: bool,
    classroom_access: Option<ClassAccess>,
    classroom_code: String,
    classroom_viewers: usize,
    classroom_open: bool,
    classroom_paused: bool,
    classroom_save_rx: Option<Receiver<std::result::Result<PathBuf, String>>>,
    classroom_saved_path: Option<PathBuf>,
    classroom_save_error: Option<String>,
    classroom_open_error: Option<String>,
}
fn heading(ui: &mut Ui, label: &str, description: &str) {
    ui.add_space(16.);
    ui.label(RichText::new(tr(label)).size(25.).strong());
    ui.add_space(4.);
    ui.label(
        RichText::new(tr(description))
            .size(15.)
            .color(rgb(0x50617d)),
    );
    ui.add_space(16.);
}
impl Teleport {
    fn new(ctx: &Context, job: Job, share: bool) -> Self {
        let viewing = matches!(job, Job::Browse | Job::Receive(_));
        let classroom = share || matches!(job, Job::Classroom(_, _));
        let screen = matches!(&job,Job::Classroom(w,_) if w.id.starts_with("screen-"));
        let page = if matches!(job, Job::Browse | Job::List | Job::Sources | Job::Idle) {
            Page::Choose
        } else {
            Page::Connecting
        };
        let source = match &job {
            Job::Share(w, _) | Job::Classroom(w, _) => w.title.clone(),
            Job::Receive(p) => p.name.clone(),
            _ => String::new(),
        };
        Self {
            output_watch: Default::default(),
            share,
            screen,
            tab: 0,
            projector: Default::default(),
            join: Default::default(),
            session: Session::start(ctx, job),
            page,
            viewing,
            windows: vec![],
            lans: vec![],
            selected: 0,
            peers: vec![],
            texture: None,
            source,
            peer: String::new(),
            classroom,
            classroom_access: None,
            classroom_code: String::new(),
            classroom_viewers: 0,
            classroom_open: false,
            classroom_paused: false,
            classroom_save_rx: None,
            classroom_saved_path: None,
            classroom_save_error: None,
            classroom_open_error: None,
        }
    }
    fn set_mode(&mut self, ctx: &Context, classroom: bool, viewing: bool) {
        let job = if viewing { Job::Browse } else { Job::List };
        self.session = Session::start(ctx, job);
        self.page = Page::Choose;
        self.viewing = viewing;
        self.classroom = classroom;
        self.windows.clear();
        self.lans.clear();
        self.peers.clear();
        self.selected = 0;
        self.texture = None;
        self.source.clear();
        self.peer.clear();
        self.classroom_access = None;
        self.classroom_code.clear();
        self.classroom_viewers = 0;
        self.classroom_open = false;
        self.classroom_paused = false;
        self.classroom_save_rx = None;
        self.classroom_saved_path = None;
        self.classroom_save_error = None;
        self.classroom_open_error = None;
    }
    fn clear_classroom_save(&mut self) {
        self.classroom_save_rx = None;
        self.classroom_saved_path = None;
        self.classroom_save_error = None;
        self.classroom_open_error = None;
    }
    fn save_classroom_invitation(&mut self, ctx: &Context) {
        let Some(access) = self.classroom_access.clone() else {
            return;
        };
        if self.classroom_save_rx.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.classroom_save_rx = Some(receiver);
        self.classroom_saved_path = None;
        self.classroom_save_error = None;
        self.classroom_open_error = None;
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = access.save().map_err(|error| error.to_string());
            let _ = sender.send(result);
            repaint.request_repaint();
        });
    }
    fn open_classroom_invitation_folder(&mut self, path: &Path) {
        let Some(directory) = path.parent() else {
            return;
        };
        if let Err(error) = crate::session_proxy::command("vetrune-files")
            .arg(directory)
            .spawn()
        {
            self.classroom_open_error = Some(error.to_string());
        } else {
            self.classroom_open_error = None;
        }
    }
    fn poll(&mut self, ctx: &Context) {
        let save_result =
            self.classroom_save_rx
                .as_ref()
                .and_then(|receiver| match receiver.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some(Err("invitation save worker stopped".into()))
                    }
                });
        if let Some(result) = save_result {
            self.classroom_save_rx = None;
            match result {
                Ok(path) => {
                    self.classroom_saved_path = Some(path);
                    self.classroom_save_error = None;
                }
                Err(error) => {
                    self.classroom_saved_path = None;
                    self.classroom_save_error = Some(error);
                }
            }
            ctx.request_repaint();
        }
        while let Ok(event) = self.session.events.try_recv() {
            match event {
                Event::Windows(w, l) => {
                    self.windows = w;
                    if self.lans != l {
                        self.selected = 0;
                        self.lans = l;
                    }
                }
                Event::Nearby(peers) => self.peers = peers,
                Event::Invite(name) => self.page = Page::Invite(name),
                Event::ClassPreview => {
                    self.page = Page::ClassPreview;
                    self.texture = None;
                }
                Event::Pair(code, ip) => {
                    self.page = Page::Pair(code, false);
                    self.peer = ip;
                    self.texture = None;
                    if !self.viewing {
                        self.session.frame.lock().unwrap().take();
                    }
                }
                Event::Live => {
                    self.page = Page::Live;
                    if !self.viewing {
                        self.texture = None;
                    }
                }
                Event::Classroom {
                    access,
                    code,
                    viewers,
                    open,
                    paused,
                } => {
                    self.page = Page::Classroom;
                    if self
                        .classroom_access
                        .as_ref()
                        .is_some_and(|previous| previous != &access)
                    {
                        self.clear_classroom_save();
                    }
                    self.classroom_access = Some(access);
                    self.classroom_code = code;
                    self.classroom_viewers = viewers;
                    self.classroom_open = open;
                    self.classroom_paused = paused;
                }
                Event::End(key) => {
                    self.page = Page::End(key);
                    self.session.frame.lock().unwrap().take();
                    self.texture = None;
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                }
            }
        }
        if (matches!(self.page, Page::Invite(_))
            || matches!(self.page, Page::ClassPreview)
            || (self.viewing && matches!(self.page, Page::Live)))
            && let Some(image) = self.session.frame.lock().unwrap().take()
        {
            if let Some(tex) = &mut self.texture {
                tex.set(image, TextureOptions::LINEAR)
            } else {
                self.texture = Some(ctx.load_texture("teleport", image, TextureOptions::LINEAR))
            }
        }
    }
    fn picture(&self, ui: &mut Ui, size: Vec2) {
        let (r, _) = ui.allocate_exact_size(size.max(Vec2::splat(1.)), Sense::hover());
        ui.painter().rect_filled(r, 10, rgb(0x141c30));
        if let Some(tex) = &self.texture {
            let ratio = r.size() / tex.size_vec2();
            let target = Rect::from_center_size(r.center(), tex.size_vec2() * ratio.x.min(ratio.y));
            ui.painter().image(
                tex.id(),
                target,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        }
    }
    fn choose(&mut self, ctx: &Context, ui: &mut Ui) -> Option<Job> {
        let mut next = None;
        let mut switch = None;
        if self.share {
            let previous = self.tab;
            ui.horizontal_wrapped(|ui| {
                for (i, label) in ["share.show", "share.projector", "share.join"]
                    .into_iter()
                    .enumerate()
                {
                    let active = self.tab == i as u8;
                    let button = if active {
                        crate::theme::palette().primary_action(tr(label))
                    } else {
                        vetrune_ui::action(tr(label))
                    };
                    if ui
                        .add_enabled(!self.projector.active() || active, button)
                        .clicked()
                    {
                        self.tab = i as u8;
                    }
                }
            });
            if previous != self.tab {
                self.windows.clear();
                self.session = Session::start(
                    ctx,
                    if self.tab == 0 {
                        Job::Sources
                    } else {
                        Job::Idle
                    },
                );
            }
            if self.tab != 0 {
                ui.add_space(10.);
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.tab == 1 {
                            self.projector.tick(ctx);
                            self.projector.ui(ui);
                        } else {
                            self.join.ui(ui);
                        }
                    });
                return None;
            }
        } else {
            ui.horizontal(|ui| {
                for (mode, label) in [
                    (0_u8, "teleport.share"),
                    (1, "teleport.receive"),
                    (2, "teleport.class"),
                ] {
                    let active = match mode {
                        1 => self.viewing,
                        2 => self.classroom,
                        _ => !self.viewing && !self.classroom,
                    };
                    if ui
                        .add(
                            Button::new(RichText::new(tr(label)).size(15.).color(if active {
                                Color32::WHITE
                            } else {
                                rgb(0x354b71)
                            }))
                            .stroke(Stroke::NONE)
                            .fill(rgb(if active { 0x395ae3 } else { 0xe5ebf7 }))
                            .corner_radius(10)
                            .min_size(vec2(142., 36.)),
                        )
                        .clicked()
                        && !active
                    {
                        switch = Some(mode);
                    }
                }
            });
        }
        if let Some(mode) = switch {
            if mode == 2 {
                let _ = crate::share::launch();
                return None;
            }
            self.set_mode(ctx, mode == 2, mode == 1);
            return None;
        }
        if self.viewing {
            heading(ui, "teleport.search", "teleport.searchhint");
        } else if self.classroom {
            heading(ui, "teleport.classPick", "share.pick");
        } else {
            heading(ui, "teleport.pick", "teleport.pickhint");
        }
        if !self.viewing && self.lans.len() > 1 {
            ComboBox::from_id_salt("lan")
                .selected_text(&self.lans[self.selected].name)
                .show_ui(ui, |ui| {
                    for (idx, lan) in self.lans.iter().enumerate() {
                        ui.selectable_value(
                            &mut self.selected,
                            idx,
                            format!("{} · {}", lan.name, lan.ip),
                        );
                    }
                });
        }
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.viewing {
                    if self.peers.is_empty() {
                        ui.add_space(20.);
                        ui.label(tr("teleport.searching"));
                        ui.add_space(12.);
                        ui.label(
                            RichText::new(tr("teleport.firewall"))
                                .color(rgb(0x62718a))
                                .size(14.),
                        );
                    }
                    for p in &self.peers {
                        if row(
                            ui,
                            &p.name,
                            &format!("{}    ·    {}", p.addr.ip(), p.lan.name),
                            "teleport",
                        ) {
                            next = Some(Job::Receive(p.clone()));
                        }
                    }
                } else if let Some(lan) = self.lans.get(self.selected) {
                    if self.windows.is_empty() {
                        ui.label(tr("teleport.empty"));
                    }
                    for w in &self.windows {
                        let monitor = w.id.starts_with("screen-");
                        let icon = if monitor {
                            "share-output"
                        } else {
                            w.app.strip_prefix("vetrune-").unwrap_or("teleport")
                        };
                        let detail = if monitor {
                            format!("{}  ·  {}", tr("share.screen"), w.app)
                        } else {
                            w.app.clone()
                        };
                        if row(
                            ui,
                            if w.title.is_empty() { &w.app } else { &w.title },
                            &detail,
                            icon,
                        ) {
                            next = Some(if self.classroom {
                                Job::Classroom(w.clone(), lan.clone())
                            } else {
                                Job::Share(w.clone(), lan.clone())
                            });
                        }
                    }
                } else {
                    ui.label(tr("teleport.network"));
                }
            });
        next
    }
    fn body(&mut self, ctx: &Context, ui: &mut Ui) -> Option<Job> {
        if matches!(self.page, Page::Choose) {
            return self.choose(ctx, ui);
        }
        let mut back = false;
        let return_job = if self.viewing { Job::Browse } else { Job::List };
        let mut class_start = false;
        let mut class_action = None;
        if self.classroom && matches!(self.page, Page::Classroom) {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(tr(if self.classroom_paused {
                        "teleport.classPaused"
                    } else {
                        "teleport.classLive"
                    }))
                    .strong()
                    .color(rgb(0x007966))
                    .size(16.),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            crate::theme::palette().primary_action(tr(if self.classroom_paused {
                                "teleport.classResume"
                            } else {
                                "teleport.classPause"
                            })),
                        )
                        .clicked()
                    {
                        class_action = Some(ClassCommand::Pause(!self.classroom_paused));
                    }
                    if ui
                        .add(crate::theme::palette().destructive_action(tr("teleport.stop")))
                        .clicked()
                    {
                        back = true;
                    }
                });
            });
            ui.add_space(10.);
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        let invitation = matches!(
                            self.classroom_access.as_ref(),
                            Some(ClassAccess::Invitation { .. })
                        );
                        heading(
                            ui,
                            if self.screen && self.classroom_paused {
                                "share.waiting"
                            } else if self.screen {
                                "share.live"
                            } else if self.classroom_paused {
                                "teleport.classPaused"
                            } else {
                                "teleport.classTitle"
                            },
                            if self.screen && !self.classroom_paused {
                                "share.pauseToInvite"
                            } else if invitation {
                                "teleport.classInviteHint"
                            } else if self.screen {
                                "share.linkHint"
                            } else {
                                "teleport.classHint"
                            },
                        );
                        ui.label(RichText::new(&self.source).strong());
                        ui.label(format!(
                            "{} / {}",
                            self.classroom_viewers,
                            session::CLASS_CAPACITY
                        ));
                        ui.add_space(8.);
                        if self.screen && !self.classroom_paused {
                            return;
                        }
                        if self.screen {
                            ui.strong(tr("share.waitHint"));
                        }
                        match self.classroom_access.clone() {
                            Some(ClassAccess::Link(url)) => {
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [(ui.available_width() - 185.).clamp(100., 510.), 28.],
                                        Label::new(RichText::new(&url).monospace()),
                                    );
                                    if ui
                                        .add(vetrune_ui::action(tr("teleport.classCopy")))
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(url.clone());
                                    }
                                });
                            }
                            Some(ClassAccess::Invitation { ip, .. }) => {
                                ui.label(format!("{}: {}", tr("teleport.classAddress"), ip));
                                ui.add_space(8.);
                                if self.classroom_save_rx.is_some() {
                                    ui.label(tr("teleport.classSavingInvite"));
                                } else if let Some(path) = self.classroom_saved_path.clone() {
                                    ui.label(tr("teleport.classInviteSaved"));
                                    ui.label(
                                        RichText::new(path.display().to_string())
                                            .monospace()
                                            .small(),
                                    );
                                    if ui
                                        .add(vetrune_ui::action(tr("teleport.classOpenFolder")))
                                        .clicked()
                                    {
                                        self.open_classroom_invitation_folder(&path);
                                    }
                                } else if ui
                                    .add(
                                        crate::theme::palette()
                                            .primary_action(tr("teleport.classSaveInvite")),
                                    )
                                    .clicked()
                                {
                                    self.save_classroom_invitation(ui.ctx());
                                }
                                if let Some(error) = &self.classroom_save_error {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {error}",
                                            tr("teleport.classSaveFailed")
                                        ))
                                        .color(rgb(0x993451)),
                                    );
                                }
                                if let Some(error) = &self.classroom_open_error {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {error}",
                                            tr("teleport.classOpenFolderFailed")
                                        ))
                                        .color(rgb(0x993451)),
                                    );
                                }
                            }
                            None => {}
                        }
                        if self.classroom_open {
                            ui.add_space(12.);
                            ui.label(
                                RichText::new(&self.classroom_code)
                                    .monospace()
                                    .size(38.)
                                    .strong(),
                            );
                            ui.small(tr(if invitation {
                                "teleport.classInviteCodeHint"
                            } else {
                                "teleport.classCodeHint"
                            }));
                            ui.add_space(12.);
                            if ui
                                .add(vetrune_ui::action(tr("teleport.classClose")))
                                .clicked()
                            {
                                class_action = Some(ClassCommand::Admission(false));
                            }
                        } else if self.classroom_viewers < session::CLASS_CAPACITY
                            && ui
                                .add(
                                    crate::theme::palette()
                                        .primary_action(tr("teleport.classReopen")),
                                )
                                .clicked()
                        {
                            class_action = Some(ClassCommand::Admission(true));
                        }
                    });
                });
            if let Some(command) = class_action {
                let _ = self.session.class.send(command);
            }
            if back {
                return Some(Job::List);
            }
        } else if self.viewing && matches!(self.page, Page::Live) {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{}  ·  {}",
                        tr("teleport.live"),
                        tr("teleport.view")
                    ))
                    .strong()
                    .color(rgb(0x007966))
                    .size(16.),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    back = ui
                        .add(crate::theme::palette().destructive_action(tr("teleport.leave")))
                        .clicked();
                    if ui
                        .add(crate::theme::palette().primary_action(tr("teleport.fullscreen")))
                        .clicked()
                    {
                        ui.ctx()
                            .send_viewport_cmd(ViewportCommand::Fullscreen(true));
                    }
                });
            });
            ui.add_space(10.);
            self.picture(ui, ui.available_size());
        } else {
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        let mut action = "teleport.cancel";
                        match &mut self.page {
                            Page::Connecting => {
                                ui.add_space(50.);
                                ui.label(tr("teleport.connecting"));
                            }
                            Page::Invite(name) => {
                                heading(ui, "teleport.invite", "teleport.invitehint");
                                ui.label(
                                    RichText::new(name.as_str())
                                        .strong()
                                        .size(21.)
                                        .color(rgb(0x385de8)),
                                );
                                ui.add_space(8.);
                                ui.label(tr("teleport.preview"));
                                ui.add_space(8.);
                                self.picture(
                                    ui,
                                    vec2(
                                        ui.available_width().min(430.),
                                        (ui.available_height() - 68.).clamp(100., 240.),
                                    ),
                                );
                            }
                            Page::ClassPreview => {
                                heading(
                                    ui,
                                    "teleport.classPreview",
                                    if self.screen {
                                        "share.warning"
                                    } else {
                                        "teleport.classPreviewHint"
                                    },
                                );
                                ui.label(RichText::new(&self.source).size(22.).strong());
                                ui.add_space(8.);
                                self.picture(
                                    ui,
                                    vec2(
                                        ui.available_width().min(430.),
                                        (ui.available_height() - 110.).clamp(100., 240.),
                                    ),
                                );
                                ui.add_space(14.);
                                if ui
                                    .add(
                                        crate::theme::palette()
                                            .primary_action(tr("teleport.classStart")),
                                    )
                                    .clicked()
                                {
                                    class_start = true;
                                }
                            }
                            Page::Pair(code, accepted) => {
                                ui.add_space(20.);
                                heading(ui, "teleport.pair", "teleport.pairhint");
                                ui.label(RichText::new(&self.peer).color(rgb(0x546385)));
                                ui.add_space(12.);
                                ui.label(
                                    RichText::new(format!("{}  {}", &code[..3], &code[3..]))
                                        .monospace()
                                        .size(56.)
                                        .strong()
                                        .color(rgb(0x395ae3)),
                                );
                                ui.add_space(20.);
                                if *accepted {
                                    ui.label(tr("teleport.waiting"));
                                } else if ui
                                    .add(
                                        crate::theme::palette()
                                            .primary_action(tr("teleport.accept")),
                                    )
                                    .clicked()
                                {
                                    *accepted = true;
                                    let _ = self.session.accept.send(());
                                }
                            }
                            Page::Live => {
                                ui.add_space(32.);
                                let (r, _) = ui.allocate_exact_size(vec2(90., 90.), Sense::hover());
                                appicons::draw(ui.painter(), r, "teleport");
                                heading(ui, "teleport.sharing", "teleport.private");
                                ui.label(RichText::new(&self.source).size(22.).strong());
                                ui.label(format!("{}   ·   {}", self.peer, tr("teleport.view")));
                                ui.small(tr("teleport.stopHint"));
                                action = "teleport.stop";
                            }
                            Page::Classroom => {}
                            Page::End(key) => {
                                ui.add_space(54.);
                                ui.label(RichText::new(tr(key)).size(22.).strong());
                                action = "teleport.back";
                            }
                            Page::Choose => {}
                        }
                        ui.add_space(16.);
                        back = ui
                            .add(if action == "teleport.stop" {
                                crate::theme::palette().destructive_action(tr(action))
                            } else {
                                vetrune_ui::action(tr(action))
                            })
                            .clicked();
                    })
                });
        }
        if class_start {
            let _ = self.session.accept.send(());
            self.texture = None;
            self.page = Page::Connecting;
        }
        back.then_some(return_job)
    }
}
fn row(ui: &mut Ui, title: &str, detail: &str, icon: &str) -> bool {
    let size = vec2(ui.available_width(), 70.);
    let (r, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
    ui.painter().rect_filled(
        r,
        14,
        if response.hovered() {
            rgb(0xe2ecff)
        } else {
            Color32::WHITE
        },
    );
    let center = r.left_center() + vec2(40., 0.);
    if icon == "share-output" {
        ui.painter().rect_filled(
            Rect::from_center_size(center, Vec2::splat(40.)),
            12,
            rgb(0x3456de),
        );
        crate::glyph::draw(ui.painter(), center, 26., "monitor", Color32::WHITE);
    } else {
        appicons::draw(
            ui.painter(),
            Rect::from_center_size(center, Vec2::splat(46.)),
            icon,
        );
    }
    let p = ui
        .painter()
        .with_clip_rect(r.intersect(ui.clip_rect()).shrink2(vec2(50., 0.)));
    for (text, dy, size, color) in [(title, -11., 17., 0x203052), (detail, 12., 13., 0x657790)] {
        p.text(
            r.left_center() + vec2(80., dy),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(size),
            rgb(color),
        );
    }
    ui.painter().arrow(
        r.right_center() - vec2(36., 0.),
        vec2(16., 0.),
        Stroke::new(2.0_f32, rgb(0x395ae3)),
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
impl eframe::App for Teleport {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        display::watch_output(ctx, &mut self.output_watch);
        self.poll(ctx);
        let full = ctx.input(|i| i.viewport().fullscreen == Some(true));
        CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
            if full && self.viewing && matches!(self.page, Page::Live) {
                self.picture(ui, ui.available_size());
                if ctx.input(|i| i.key_pressed(Key::Escape) || i.pointer.primary_clicked()) {
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                }
                return;
            }
            let area = ui.max_rect().shrink(6.);
            ui.painter().rect_filled(area, 20, rgb(0xf2f5fc));
            window::resizable_frame(ui);
            let header = Rect::from_min_size(area.min, vec2(area.width(), 62.));
            let drag = Rect::from_min_max(header.min + vec2(100., 6.), header.max - vec2(8., 0.));
            window::title_bar(&ui.interact(drag, ui.id().with("title"), Sense::click_and_drag()));
            crate::accessibility::window_controls(ui, header.left_center() + vec2(23., 0.));
            appicons::draw(
                ui.painter(),
                Rect::from_center_size(header.left_center() + vec2(121., 0.), vec2(36., 36.)),
                "teleport",
            );
            ui.painter().text(
                header.left_center() + vec2(145., 0.),
                Align2::LEFT_CENTER,
                if self.share {
                    crate::share::TITLE
                } else {
                    TITLE
                },
                FontId::proportional(18.),
                rgb(0x162448),
            );
            ui.painter().text(
                header.right_center() - vec2(24., 0.),
                Align2::RIGHT_CENTER,
                tr("teleport.lan"),
                FontId::proportional(14.),
                rgb(0x167562),
            );
            ui.painter().hline(
                header.x_range(),
                header.bottom(),
                Stroke::new(1.0_f32, rgb(0xdce3f1)),
            );
            let content = Rect::from_min_max(
                header.left_bottom() + vec2(24., 18.),
                area.max - vec2(24., 20.),
            );
            ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
                ui.spacing_mut().button_padding = vec2(15., 8.);
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                ui.visuals_mut().override_text_color = Some(rgb(0x182a4e));
                if let Some(next) = self.body(ctx, ui) {
                    let classroom = self.classroom;
                    let next = if self.share && matches!(next, Job::List) {
                        Job::Sources
                    } else {
                        next
                    };
                    *self = Self::new(ctx, next, self.share);
                    self.classroom = classroom;
                }
            });
        });
    }
}
