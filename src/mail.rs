//! IMAP inbox and SMTP composer. Only account settings and local outgoing
//! messages are persisted. Incoming messages and the password stay in memory.
mod transport;
mod ui;

use crate::{
    app_data,
    i18n::{self, tr},
    notifications,
};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::{
    io,
    sync::mpsc,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-mail")
            .with_title(tr("Mail"))
            .with_inner_size(crate::display::window([960., 630.]))
            .with_min_inner_size(crate::display::window([760., 510.]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-mail",
        options,
        Box::new(|cc| {
            crate::install_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(Visuals::light());
            Ok(Box::new(Mail::load()))
        }),
    )
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Account {
    email: String,
    login: String,
    imap: String,
    imap_port: u16,
    smtp: String,
    smtp_port: u16,
    starttls: bool,
}
impl Default for Account {
    fn default() -> Self {
        Self {
            email: String::new(),
            login: String::new(),
            imap: String::new(),
            imap_port: 993,
            smtp: String::new(),
            smtp_port: 465,
            starttls: false,
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct Draft {
    to: String,
    subject: String,
    body: String,
    #[serde(default)]
    sender: String,
    #[serde(default)]
    date: i64,
    #[serde(default)]
    uncertain: bool,
}
#[derive(Default, Serialize, Deserialize)]
struct Local {
    account: Account,
    drafts: Vec<Draft>,
    sent: Vec<Draft>,
}
struct Message {
    uid: u32,
    from: String,
    address: String,
    subject: String,
    date: i64,
    unread: bool,
}
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Folder {
    #[default]
    Inbox,
    Drafts,
    Sent,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Connect,
    Refresh,
    Read(u32),
    Send,
}
enum Data {
    List(u32, Vec<Message>),
    Body(String),
    Sent,
}
type Reply = Result<Data, &'static str>;

#[derive(Default)]
struct Mail {
    store: Option<app_data::Store>,
    local: Local,
    form: Account,
    secret: Zeroizing<String>,
    password: Zeroizing<String>,
    setup: bool,
    inbox: Vec<Message>,
    validity: u32,
    high_uid: u32,
    folder: Folder,
    index: Option<usize>,
    body: Option<String>,
    query: String,
    job: Option<(Job, mpsc::Receiver<Reply>)>,
    next_check: Option<Instant>,
    due: Option<Instant>,
    dirty: bool,
    failed_save: bool,
    status: &'static str,
    fatal: Option<String>,
    confirm: Option<bool>,
    watch: crate::watch::Watch,
}

impl Mail {
    fn load() -> Self {
        let data = app_data::open("mail").and_then(|(store, text)| {
            let local = text
                .as_deref()
                .map(serde_json::from_str::<Local>)
                .transpose()
                .map_err(io::Error::other)?
                .unwrap_or_default();
            Ok((store, local))
        });
        match data {
            Ok((store, local)) => Self {
                store: Some(store),
                form: local.account.clone(),
                local,
                setup: true,
                ..Default::default()
            },
            Err(e) => Self {
                fatal: Some(e.to_string()),
                ..Default::default()
            },
        }
    }
    fn save(&mut self) -> bool {
        self.due = None;
        if !self.dirty {
            return true;
        }
        let Some(store) = &self.store else {
            return false;
        };
        let saved = serde_json::to_string(&self.local)
            .map_err(io::Error::other)
            .and_then(|json| store.save(&json))
            .is_ok();
        self.failed_save = !saved;
        self.dirty = !saved;
        saved
    }
    fn changed(&mut self) {
        self.dirty = true;
        self.due = Some(Instant::now() + Duration::from_millis(750));
    }
    fn disconnect(&mut self) {
        self.password.zeroize();
        self.secret.zeroize();
        self.inbox.clear();
        self.next_check = None;
        self.high_uid = 0;
        self.validity = 0;
        self.body = None;
        self.index = None;
        self.status = "";
    }
    fn start(&mut self, ctx: &Context, job: Job) {
        if self.job.is_some() {
            return;
        }
        let (mut account, pw) = if job == Job::Connect {
            (self.form.clone(), self.secret.clone())
        } else {
            (self.local.account.clone(), self.password.clone())
        };
        if account.login.is_empty() {
            account.login = account.email.clone();
        }
        let validity = self.validity;
        let draft = if job == Job::Send {
            let Some(i) = self.index else { return };
            // Persist an indeterminate delivery state before touching SMTP. A
            // crash after acceptance must not cause an automatic resend.
            self.local.drafts[i].uncertain = true;
            self.local.drafts[i].sender = account.email.clone();
            self.changed();
            if !self.save() {
                self.local.drafts[i].uncertain = false;
                return;
            }
            Some(self.local.drafts[i].clone())
        } else {
            None
        };
        let (tx, rx) = mpsc::sync_channel(1);
        self.job = Some((job, rx));
        self.status = "";
        self.next_check = None;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = match job {
                Job::Connect | Job::Refresh => {
                    transport::list(&account, &pw).map(|(v, list)| Data::List(v, list))
                }
                Job::Read(uid) => transport::read(&account, &pw, validity, uid).map(Data::Body),
                Job::Send => transport::send(&account, &pw, &draft.unwrap()).map(|_| Data::Sent),
            };
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some((job, rx)) = &self.job {
            let job = *job;
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_secs(2));
                    return;
                }
                Err(_) => Err(if job == Job::Send {
                    "uncertain"
                } else {
                    "network"
                }),
            };
            self.job = None;
            match result {
                Ok(Data::List(validity, list)) => {
                    if job == Job::Connect {
                        self.accept_account();
                        self.setup = false;
                        self.changed();
                        self.save();
                    }
                    let same = self.validity == validity && self.validity != 0;
                    let old = self.index.and_then(|i| self.inbox.get(i)).map(|m| m.uid);
                    if same
                        && let Some(new) = list.iter().find(|m| m.uid > self.high_uid && m.unread)
                    {
                        notifications::send("Mail", "mail", tr("New mail"), &new.from);
                    }
                    if self.folder == Folder::Inbox {
                        self.index = list.iter().position(|m| same && Some(m.uid) == old);
                        if self.index.is_none() {
                            self.body = None
                        }
                    }
                    self.high_uid = list.iter().map(|m| m.uid).max().unwrap_or(0).max(if same {
                        self.high_uid
                    } else {
                        0
                    });
                    self.validity = validity;
                    self.inbox = list;
                }
                Ok(Data::Body(body)) => {
                    if let Job::Read(uid) = job
                        && self.folder == Folder::Inbox
                        && self
                            .index
                            .and_then(|i| self.inbox.get(i))
                            .is_some_and(|m| m.uid == uid)
                    {
                        self.body = Some(body);
                    }
                }
                Ok(Data::Sent) => {
                    if let Some(i) = self.index.take() {
                        let mut d = self.local.drafts.remove(i);
                        d.uncertain = false;
                        d.date = chrono::Utc::now().timestamp();
                        self.local.sent.insert(0, d);
                        self.local.sent.truncate(50);
                        self.folder = Folder::Sent;
                        self.query.clear();
                        self.index = Some(0);
                        self.changed();
                        self.save();
                        self.status = "Accepted by the outgoing server";
                    }
                }
                Err(code) => {
                    if job == Job::Connect {
                        self.secret.zeroize();
                    }
                    if job == Job::Send
                        && let Some(i) = self.index
                    {
                        self.local.drafts[i].uncertain = code == "uncertain";
                        self.changed();
                        self.save();
                    }
                    self.status = match code {
                        "auth" => "Sign-in failed. Check your login and app password.",
                        "tls" => "TLS connection failed. Check the server and port.",
                        "oversize" => "This message exceeds 5 MiB.",
                        "changed" => "Inbox changed. Refresh to continue.",
                        "address" => "Enter one valid email address.",
                        "uncertain" => "Delivery unknown. Check before resending.",
                        "rejected" => "The outgoing server rejected this message.",
                        "protocol" => "Unexpected mail server response.",
                        _ => "Connection failed. Check the server and network.",
                    };
                    if code == "auth" && job != Job::Connect {
                        self.password.zeroize();
                    }
                }
            }
            if !self.password.is_empty() {
                self.next_check = Some(Instant::now() + Duration::from_secs(120));
            }
        }
        if let Some(at) = self.next_check
            && !self.setup
            && self.confirm.is_none()
        {
            if at <= Instant::now() {
                self.start(ctx, Job::Refresh)
            } else {
                ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
            }
        }
    }
    fn accept_account(&mut self) {
        let pw = std::mem::take(&mut self.secret);
        self.disconnect();
        self.password = pw;
        self.local.account = self.form.clone();
        self.folder = Folder::Inbox;
        self.query.clear();
    }
    fn select_folder(&mut self, f: Folder) {
        if self.save() {
            self.folder = f;
            self.query.clear();
            self.body = None;
            self.index = None;
            self.status = "";
        }
    }
    fn compose(&mut self, reply: bool) {
        if !self.save() {
            return;
        }
        let mut draft = Draft {
            sender: self.local.account.email.clone(),
            date: chrono::Utc::now().timestamp(),
            ..Default::default()
        };
        if reply && let Some(m) = self.index.and_then(|i| self.inbox.get(i)) {
            draft.to = m.address.clone();
            draft.subject = if m.subject.to_lowercase().starts_with("re:") {
                m.subject.clone()
            } else {
                format!("Re: {}", m.subject)
            };
        }
        self.select_folder(Folder::Drafts);
        self.local.drafts.insert(0, draft);
        self.index = Some(0);
        self.changed();
    }
}
impl eframe::App for Mail {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if i18n::changed(&mut self.watch, ctx, vec![]) {
            i18n::refresh();
            ctx.send_viewport_cmd(ViewportCommand::Title(tr("Mail").into()));
        }
        self.poll(ctx);
        if ctx.input(|i| i.viewport().close_requested())
            && (self.job.as_ref().is_some_and(|(job, _)| *job == Job::Send) || !self.save())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        self.show(ctx);
        if let Some(due) = self.due {
            if due <= Instant::now() {
                self.save();
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(due.saturating_duration_since(Instant::now()));
            }
        }
    }
}
