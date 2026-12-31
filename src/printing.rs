//! Vetrune Print. All device access and rendering runs outside the egui thread.
mod cups;
mod document;
mod scan;
mod view;

use crate::i18n::{self, tr};
use cups::{Action, Reply, Snapshot};
use eframe::egui::*;
use std::{
    ffi::OsString,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};
use tempfile::TempDir;

const TEXT_LIMIT: u64 = 16 * 1024 * 1024;
pub fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "pdf" | "png" | "jpg" | "jpeg" | "txt"
            )
        })
}
pub fn open_file(path: &Path) -> Result<(), String> {
    if !supported(path) {
        return Err(tr("cups.invalid_file").into());
    }
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .arg("--print")
        .arg(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

// Send the current editor buffer without exposing its contents in argv or
// changing the document on disk. The receiving process owns the temporary file.
pub fn open_text(text: &str) -> Result<(), String> {
    if text.is_empty() || text.len() as u64 > TEXT_LIMIT {
        return Err(tr("print.text_limit").into());
    }
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["--print", "--stdin"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let bytes = text.as_bytes().to_vec();
    std::thread::spawn(move || {
        if let Some(mut pipe) = child.stdin.take() {
            let _ = pipe.write_all(&bytes);
        }
        let _ = child.wait();
    });
    Ok(())
}

pub fn run(arg: Option<OsString>) -> eframe::Result {
    i18n::refresh();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_app_id("vetrune-print")
            .with_title(tr("print.title"))
            .with_inner_size(crate::display::window([952., 640.]))
            .with_min_inner_size(crate::display::minimum([760., 500.]))
            .with_transparent(true)
            .with_decorations(false),
        ..Default::default()
    };
    eframe::run_native(
        "vetrune-print",
        options,
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            let mut app = PrintApp::default();
            let ctx = &cc.egui_ctx;
            app.command(ctx, Action::Refresh);
            if let Some(input) = arg {
                if input == "--stdin" {
                    let draft = tempfile::tempdir().and_then(|dir| {
                        let path = dir.path().join("Document.txt");
                        let mut file = std::fs::File::create(&path)?;
                        let n = std::io::copy(
                            &mut std::io::stdin().lock().take(TEXT_LIMIT + 1),
                            &mut file,
                        )?;
                        if n == 0 || n > TEXT_LIMIT {
                            return Err(std::io::Error::other(tr("print.text_limit")));
                        }
                        Ok((dir, path))
                    });
                    match draft {
                        Ok((dir, path)) => {
                            app.draft = Some(dir);
                            app.select(ctx, path);
                        }
                        Err(e) => app.error = e.to_string(),
                    }
                } else if let Ok(path) = std::path::absolute(input) {
                    app.select(ctx, path);
                }
            }
            Ok(Box::new(app))
        }),
    )
}

type Worker<T> = Option<Receiver<Result<T, String>>>;
fn spawn<T: Send + 'static>(
    ctx: &Context,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Worker<T> {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(work());
        ctx.request_repaint();
    });
    Some(rx)
}
fn take<T>(worker: &mut Worker<T>) -> Option<Result<T, String>> {
    let r = match worker.as_ref()?.try_recv() {
        Ok(r) => r,
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(_) => Err(tr("print.failed").into()),
    };
    *worker = None;
    Some(r)
}
#[cfg(target_os = "linux")]
use crate::portal::print_file;
#[cfg(not(target_os = "linux"))]
fn print_file(_: bool) -> Result<Option<PathBuf>, String> {
    Err(tr("device.linux").into())
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Tab {
    #[default]
    Print,
    Queue,
    Printers,
    Scan,
}
enum Confirm {
    Remove(String),
    Cancel(String),
    Clear,
    Close,
}
#[derive(Default)]
struct PrintApp {
    tab: Tab,
    watch: crate::watch::Watch,
    snapshot: Snapshot,
    printer: String,
    cups: Worker<Reply>,
    refresh: Option<Instant>,
    cups_error: String,
    refreshing: bool,
    printing: bool,
    select_after_success: Option<String>,
    notice: String,
    error: String,
    confirm: Option<Confirm>,
    adding: bool,
    printer_name: String,
    uri: String,
    discovery: Vec<String>,
    file: Option<PathBuf>,
    draft: Option<TempDir>,
    preview: document::Preview,
    chooser: Worker<Option<PathBuf>>,
    options: Options,
    scanner: Scanner,
    closing: bool,
}
struct Options {
    copies: u32,
    color: bool,
    duplex: bool,
    pages: String,
    paper: String,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            copies: 1,
            color: true,
            duplex: false,
            pages: String::new(),
            paper: String::new(),
        }
    }
}
enum ScanResult {
    Devices(Vec<scan::Device>),
    Page(PathBuf, u32, TextureHandle),
    Saved(Option<PathBuf>),
}
struct Page {
    file: PathBuf,
    dpi: u32,
    texture: TextureHandle,
}
struct Scanner {
    worker: Worker<ScanResult>,
    stop: Option<Arc<AtomicBool>>,
    devices: Vec<scan::Device>,
    id: String,
    dpi: u32,
    color: bool,
    pages: Vec<Page>,
    index: usize,
    cache: Option<Arc<TempDir>>,
    dirty: bool,
    saved: Option<PathBuf>,
}
impl Default for Scanner {
    fn default() -> Self {
        Self {
            worker: None,
            stop: None,
            devices: vec![],
            id: String::new(),
            dpi: 300,
            color: true,
            pages: vec![],
            index: 0,
            cache: None,
            dirty: false,
            saved: None,
        }
    }
}

impl PrintApp {
    fn clear(&mut self) {
        self.error.clear();
        self.notice.clear();
    }
    fn select(&mut self, ctx: &Context, path: PathBuf) {
        self.clear();
        if !supported(&path) {
            self.error = tr("cups.invalid_file").into();
            return;
        }
        self.options.pages.clear();
        self.preview.load(ctx, path.clone(), 1);
        self.file = Some(path);
    }
    fn command(&mut self, ctx: &Context, action: Action) {
        if self.cups.is_some() && (!self.refreshing || matches!(action, Action::Refresh)) {
            return;
        }
        // A user action supersedes a pending read-only refresh. Dropping its
        // receiver prevents a stale result from replacing the new queue.
        self.select_after_success = match &action {
            Action::Add(name, _) | Action::Default(name) => Some(name.clone()),
            _ => None,
        };
        self.refreshing = matches!(action, Action::Refresh);
        self.printing = matches!(action, Action::Print(_));
        if !self.refreshing {
            self.clear();
        }
        self.cups = spawn(ctx, move || cups::execute(action));
    }
    fn list_scanners(&mut self, ctx: &Context) {
        if self.scanner.worker.is_some() {
            return;
        }
        self.clear();
        self.scanner.devices.clear();
        self.scanner.worker = spawn(ctx, || scan::devices().map(ScanResult::Devices));
    }
    fn capture(&mut self, ctx: &Context) {
        self.clear();
        let scanner = &mut self.scanner;
        if scanner.cache.is_none() {
            let Ok(dir) = tempfile::tempdir() else {
                self.error = tr("scan.temp_failed").into();
                return;
            };
            scanner.cache = Some(Arc::new(dir));
        }
        let dir = scanner.cache.clone().unwrap();
        let (id, dpi, color) = (scanner.id.clone(), scanner.dpi, scanner.color);
        let stop = Arc::new(AtomicBool::new(false));
        scanner.stop = Some(stop.clone());
        let upload = ctx.clone();
        scanner.worker = spawn(ctx, move || {
            let file = scan::capture(&id, dpi, color, dir.path(), &stop)?;
            let texture = document::image_texture(&upload, &file, 600).inspect_err(|_| {
                let _ = std::fs::remove_file(&file);
            })?;
            Ok(ScanResult::Page(file, dpi, texture))
        });
    }
    fn save_pdf(&mut self, ctx: &Context) {
        self.clear();
        let pages: Vec<_> = self
            .scanner
            .pages
            .iter()
            .map(|p| (p.file.clone(), p.dpi))
            .collect();
        self.scanner.worker = spawn(ctx, move || {
            let path = print_file(true)?;
            if let Some(path) = &path {
                crate::places::check_path(path).map_err(|e| e.to_string())?;
                scan::save(&pages, path)?;
            }
            Ok(ScanResult::Saved(path))
        });
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some(result) = take(&mut self.cups) {
            let sent = std::mem::take(&mut self.printing);
            let refresh = std::mem::take(&mut self.refreshing);
            self.refresh = Some(Instant::now());
            match result {
                Ok(Reply::Snapshot(snapshot)) => {
                    self.cups_error.clear();
                    let printers = &snapshot.printers;
                    if !printers.iter().any(|p| p.name == self.printer) {
                        self.printer = printers
                            .iter()
                            .find(|p| p.default)
                            .or_else(|| printers.first())
                            .map(|p| p.name.clone())
                            .unwrap_or_default();
                    }
                    self.snapshot = snapshot;
                }
                Ok(Reply::Discovered(uris)) => {
                    if uris.is_empty() {
                        self.notice = tr("print.none_discovered").into();
                    }
                    self.discovery = uris;
                }
                Ok(Reply::Done(message)) => {
                    if let Some(printer) = self.select_after_success.take() {
                        self.printer = printer;
                    }
                    self.notice = if sent {
                        self.tab = Tab::Queue;
                        format!("{} · {message}", tr("print.sent"))
                    } else {
                        message
                    };
                    self.adding = false;
                    self.printer_name.clear();
                    self.uri.clear();
                    self.discovery.clear();
                    self.command(ctx, Action::Refresh);
                }
                Err(e) if refresh => self.cups_error = e,
                Err(e) => self.error = e,
            }
        }
        if let Some(result) = take(&mut self.chooser) {
            match result {
                Ok(Some(file)) => self.select(ctx, file),
                Err(e) => self.error = e,
                _ => {}
            }
        }
        self.preview.poll();
        if let Some(result) = take(&mut self.scanner.worker) {
            let s = &mut self.scanner;
            s.stop = None;
            match result {
                Ok(ScanResult::Devices(devices)) => {
                    if !devices.iter().any(|d| d.id == s.id) {
                        s.id = devices.first().map(|d| d.id.clone()).unwrap_or_default();
                    }
                    s.devices = devices;
                }
                Ok(ScanResult::Page(file, dpi, texture)) => {
                    s.index = s.pages.len();
                    s.pages.push(Page { file, dpi, texture });
                    s.dirty = true;
                }
                Ok(ScanResult::Saved(Some(path))) => {
                    self.notice = format!("{} · {}", tr("print.saved"), path.display());
                    s.dirty = false;
                    s.saved = Some(path);
                }
                Ok(ScanResult::Saved(None)) => {}
                Err(e) => self.error = e,
            }
        }
        if self.tab == Tab::Queue
            && !ctx.input(|i| i.viewport().minimized.unwrap_or(false))
            && self.cups.is_none()
            && self.confirm.is_none()
        {
            let interval = Duration::from_secs(if self.snapshot.jobs.is_empty() { 12 } else { 3 });
            let remaining =
                interval.saturating_sub(self.refresh.map(|t| t.elapsed()).unwrap_or_default());
            if remaining.is_zero() {
                self.command(ctx, Action::Refresh);
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
    }
    fn switch(&mut self, ctx: &Context, tab: Tab) {
        self.tab = tab;
        self.clear();
        if tab == Tab::Scan {
            if self.scanner.devices.is_empty() {
                self.list_scanners(ctx);
            }
        } else {
            self.command(ctx, Action::Refresh);
        }
    }
    fn request_close(&mut self, ctx: &Context) {
        if self.scanner.worker.is_some()
            || (self.cups.is_some() && !self.refreshing)
            || self.chooser.is_some()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.error = tr("print.busy").into();
        } else if self.scanner.dirty {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.confirm = Some(Confirm::Close);
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}
impl Drop for PrintApp {
    fn drop(&mut self) {
        if let Some(stop) = &self.scanner.stop {
            stop.store(true, Ordering::Relaxed);
        }
    }
}
impl eframe::App for PrintApp {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if i18n::changed(&mut self.watch, ctx, vec![]) {
            i18n::refresh();
            ctx.send_viewport_cmd(ViewportCommand::Title(tr("print.title").into()));
        }
        self.poll(ctx);
        if !self.closing
            && (ctx.input(|i| i.viewport().close_requested())
                || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W)))
        {
            self.request_close(ctx);
        }
        if self.confirm.is_none()
            && self.chooser.is_none()
            && self.tab == Tab::Print
            && !self.printing
        {
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
                self.chooser = spawn(ctx, || print_file(false));
            }
            if let Some(path) =
                ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()))
            {
                self.select(ctx, path);
            }
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::TRANSPARENT).inner_margin(7))
            .show(ctx, |ui| self.panel(ui));
        self.confirmation(ctx);
    }
}
