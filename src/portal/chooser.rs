use super::{Mode, Options, Selection};
use crate::{i18n::tr, theme};
use eframe::egui::*;
use std::{
    ffi::{CString, OsString},
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use url::Url;

pub(super) fn run(options: Options) -> eframe::Result {
    let parent_window = options.parent_window.clone();
    let viewport = ViewportBuilder::default()
        .with_app_id(if options.modal {
            "vetrune-portal-modal"
        } else {
            "vetrune-portal"
        })
        .with_title(tr("portal.title"))
        .with_inner_size(crate::display::window([780., 524.]))
        .with_min_inner_size(crate::display::minimum([580., 420.]))
        .with_decorations(false)
        .with_transparent(true);
    eframe::run_native(
        "vetrune-portal",
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |cc| {
            crate::theme::init(&cc.egui_ctx);
            let parent = super::parent::Binding::attach(&parent_window, cc);
            Ok(Box::new(Chooser::new(options, parent)))
        }),
    )
}

fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(
        bytes.strip_suffix(&[0]).unwrap_or(bytes).to_vec(),
    ))
}
fn basename(name: &Path) -> bool {
    name.file_name() == Some(name.as_os_str()) && !name.as_os_str().as_bytes().contains(&0)
}
fn matches(name: &Path, patterns: &[CString]) -> bool {
    if patterns.is_empty() {
        return true;
    }
    let Ok(name) = CString::new(name.as_os_str().as_bytes()) else {
        return false;
    };
    patterns.iter().any(|pat| {
        // Both C strings remain alive for the duration of fnmatch.
        unsafe { libc::fnmatch(pat.as_ptr(), name.as_ptr(), 0) == 0 }
    })
}

struct Chooser {
    watch: crate::watch::Watch,
    opt: Options,
    // Kept alive until the dialog closes. Dropping the imported object would
    // revoke the xdg-foreign parent relationship immediately.
    _parent: Option<super::parent::Binding>,
    folder: PathBuf,
    location: String,
    entries: Vec<(PathBuf, bool)>,
    picked: Vec<PathBuf>,
    hidden: bool,
    error: String,
    confirming: Option<Selection>,
    mime: String,
}
impl Chooser {
    fn new(mut opt: Options, parent: Option<super::parent::Binding>) -> Self {
        let file = path(&opt.file);
        let dir = path(&opt.folder);
        let folder = file
            .parent()
            .filter(|d| d.is_absolute() && d.is_dir())
            .map(Path::to_owned)
            .or_else(|| (dir.is_absolute() && dir.is_dir()).then_some(dir))
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
            })
            .unwrap_or_else(|| PathBuf::from("/"));
        if opt.name.is_empty()
            && let Some(name) = file.file_name()
        {
            opt.name = name.to_string_lossy().into_owned();
        }
        for (_, _, items, v) in &mut opt.choices {
            if items.is_empty() {
                if v != "true" {
                    *v = "false".into();
                }
            } else if !items.iter().any(|(key, _)| key == v) {
                *v = items[0].0.clone();
            }
        }
        let mime = if opt
            .filters
            .iter()
            .any(|(_, rules)| rules.iter().any(|(kind, _)| *kind == 1))
        {
            fs::read_to_string("/usr/share/mime/globs2").unwrap_or_default()
        } else {
            String::new()
        };
        let mut this = Self {
            watch: Default::default(),
            opt,
            _parent: parent,
            location: String::new(),
            folder,
            entries: vec![],
            picked: vec![],
            hidden: false,
            error: String::new(),
            confirming: None,
            mime,
        };
        this.refresh();
        this
    }
    fn patterns(&self) -> Vec<CString> {
        let Some((_, rules)) = self.opt.filters.get(self.opt.filter) else {
            return vec![];
        };
        let mut patterns = Vec::new();
        for (kind, value) in rules {
            if *kind == 0 {
                patterns.push(value.clone());
            } else if *kind == 1 {
                if value == "*/*" {
                    return vec![];
                }
                for line in self.mime.lines() {
                    let mut parts = line.split(':').skip(1);
                    if let (Some(mime), Some(glob)) = (parts.next(), parts.next())
                        && (mime == value
                            || value.strip_suffix('*').is_some_and(|v| mime.starts_with(v)))
                    {
                        patterns.push(glob.into());
                    }
                }
            }
        }
        patterns
            .into_iter()
            .filter_map(|s| CString::new(s).ok())
            .collect()
    }
    fn refresh(&mut self) {
        self.picked.clear();
        self.entries.clear();
        self.error.clear();
        self.location = self.folder.display().to_string();
        let patterns = self.patterns();
        match fs::read_dir(&self.folder) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let p = entry.path();
                    let name = entry.file_name();
                    if !self.hidden && name.as_bytes().starts_with(b".") {
                        continue;
                    }
                    let dir = p.is_dir();
                    if dir
                        || (!self.opt.directory
                            && self.opt.mode != Mode::Batch
                            && p.is_file()
                            && matches(Path::new(&name), &patterns))
                    {
                        self.entries.push((p, dir));
                    }
                }
                self.entries.sort_by_cached_key(|(p, dir)| {
                    (
                        !dir,
                        p.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_lowercase(),
                    )
                });
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn navigate(&mut self, folder: PathBuf) {
        match folder.canonicalize() {
            Ok(p) if p.is_dir() => {
                self.folder = p;
                self.refresh();
            }
            _ => self.error = tr("portal.invalid").into(),
        }
    }
    fn accept(&mut self, ui: &Ui) {
        let paths = match self.opt.mode {
            Mode::Open if self.opt.directory && self.picked.is_empty() => vec![self.folder.clone()],
            Mode::Open => self.picked.clone(),
            Mode::Save => vec![self.folder.join(&self.opt.name)],
            Mode::Batch => self
                .opt
                .files
                .iter()
                .map(|name| self.folder.join(path(name)))
                .collect(),
        };
        if paths.is_empty()
            || self.opt.mode == Mode::Save && !basename(Path::new(&self.opt.name))
            || self.opt.mode == Mode::Batch && self.opt.files.iter().any(|v| !basename(&path(v)))
            || paths.iter().any(|p| match self.opt.mode {
                Mode::Open => {
                    if self.opt.directory {
                        !p.is_dir()
                    } else {
                        !p.is_file()
                    }
                }
                _ => p.is_symlink() || p.exists() && !p.is_file(),
            })
        {
            self.error = tr("portal.invalid").into();
            return;
        }
        let Ok(uris) = paths
            .iter()
            .map(|p| Url::from_file_path(p).map(String::from))
            .collect::<Result<Vec<_>, _>>()
        else {
            self.error = tr("portal.invalid").into();
            return;
        };
        let selection = Selection {
            uris,
            filter: self.opt.filters.get(self.opt.filter).cloned(),
            choices: self
                .opt
                .choices
                .iter()
                .map(|(id, _, _, v)| (id.clone(), v.clone()))
                .collect(),
        };
        if self.opt.mode != Mode::Open && paths.iter().any(|p| p.exists()) {
            self.confirming = Some(selection);
        } else {
            finish(ui, selection);
        }
    }

    fn listing(&mut self, ui: &mut Ui) {
        let mut go = None;
        ui.horizontal_wrapped(|ui| {
            if ui.add(vetrune_ui::action(tr("portal.home"))).clicked() {
                go = std::env::var_os("HOME").map(PathBuf::from);
            }
            if ui.add(vetrune_ui::action(tr("portal.up"))).clicked() {
                go = self.folder.parent().map(Path::to_owned);
            }
            let available = ui.available_size_before_wrap().x
                - vetrune_ui::ActionButton::MIN_SIZE.x
                - ui.spacing().item_spacing.x;
            let edit = ui.add_sized(
                [available.max(75.), 28.],
                TextEdit::singleline(&mut self.location),
            );
            if ui.add(vetrune_ui::action(tr("portal.go"))).clicked()
                || edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
            {
                go = Some(PathBuf::from(&self.location));
            }
        });
        if ui.checkbox(&mut self.hidden, tr("portal.hidden")).changed() {
            self.refresh();
        }
        if self.opt.mode == Mode::Save {
            ui.horizontal(|ui| {
                let l = ui.label(tr("portal.filename"));
                ui.text_edit_singleline(&mut self.opt.name)
                    .labelled_by(l.id);
            });
        }
        if self.opt.mode == Mode::Batch {
            ui.label(tr("portal.batch"));
            ScrollArea::vertical()
                .id_salt("batch")
                .max_height(66.)
                .show(ui, |ui| {
                    for file in &self.opt.files {
                        ui.label(path(file).display().to_string());
                    }
                });
        }
        let previous = self.opt.filter;
        if let Some(filter) = self.opt.filters.get(previous) {
            ComboBox::from_id_salt("filter")
                .selected_text(&filter.0)
                .show_ui(ui, |ui| {
                    for (index, (title, _)) in self.opt.filters.iter().enumerate() {
                        ui.selectable_value(&mut self.opt.filter, index, title);
                    }
                });
        }
        if self.opt.filter != previous {
            self.refresh();
        }
        self.choices(ui);
        ui.separator();
        ScrollArea::vertical()
            .id_salt(&self.folder)
            .auto_shrink([false, false])
            .show_rows(ui, 30., self.entries.len(), |ui, range| {
                for i in range {
                    let (p, dir) = &self.entries[i];
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(24.), Sense::hover());
                        if *dir {
                            crate::foldericons::draw(
                                ui.ctx(),
                                ui.painter(),
                                r.center(),
                                22.,
                                Some(p),
                                theme::accent(),
                            );
                        } else {
                            vetrune_ui::glyph::draw(
                                ui.painter(),
                                r.center(),
                                22.,
                                "file",
                                theme::accent(),
                            );
                        }
                        let chosen = self.picked.contains(p);
                        let h = ui.add_sized(
                            [ui.available_width(), 27.],
                            Button::selectable(chosen, name.as_ref()).truncate(),
                        );
                        if *dir && (h.double_clicked() || h.clicked() && !self.opt.directory) {
                            go = Some(p.clone());
                        } else if h.clicked() {
                            if self.opt.mode == Mode::Save {
                                self.opt.name = name.into_owned();
                            }
                            if !self.opt.multiple {
                                self.picked.clear();
                            }
                            if chosen && self.opt.multiple {
                                self.picked.retain(|q| q != p);
                            } else {
                                self.picked.push(p.clone());
                            }
                        }
                    });
                }
            });
        if let Some(folder) = go {
            self.navigate(folder);
        }
    }
}
impl Chooser {
    fn choices(&mut self, ui: &mut Ui) {
        for (id, title, items, value) in &mut self.opt.choices {
            if items.is_empty() {
                let mut checked = value == "true";
                if ui.checkbox(&mut checked, title.as_str()).changed() {
                    *value = checked.to_string();
                }
            } else {
                ComboBox::from_id_salt(id.as_str())
                    .selected_text(
                        items
                            .iter()
                            .find(|(k, _)| k == value)
                            .map(|v| v.1.as_str())
                            .unwrap_or_default(),
                    )
                    .show_ui(ui, |ui| {
                        for (k, v) in items {
                            ui.selectable_value(value, k.clone(), v.as_str());
                        }
                    })
                    .response
                    .on_hover_text(title.as_str());
            }
        }
    }
    fn consent(&mut self, ui: &mut Ui) {
        let Some(c) = self.opt.consent.clone() else {
            return;
        };
        let ru = crate::i18n::ru();
        let deny = if c.deny.is_empty() {
            if ru { "Отказать" } else { "Deny" }
        } else {
            &c.deny
        };
        let grant = if self.opt.accept.is_empty() {
            if ru { "Разрешить" } else { "Allow" }
        } else {
            &self.opt.accept
        }
        .to_owned();
        ui.add_space(12.);
        if !self.opt.app.is_empty() {
            ui.strong(&self.opt.app);
        }
        let mut allowed = false;
        ui.with_layout(Layout::bottom_up(Align::Max), |ui| {
            ui.horizontal(|ui| {
                if ui.add(vetrune_ui::action(deny)).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape))
                {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                } else if ui.add(theme::palette().primary_action(grant)).clicked() {
                    allowed = true;
                }
            });
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ScrollArea::vertical().show(ui, |ui| {
                    ui.heading(&c.subtitle);
                    ui.label(&c.body);
                    self.choices(ui);
                });
            });
        });
        if allowed {
            finish(
                ui,
                Selection {
                    uris: vec![],
                    filter: None,
                    choices: self
                        .opt
                        .choices
                        .iter()
                        .map(|(id, _, _, v)| (id.clone(), v.clone()))
                        .collect(),
                },
            );
        }
    }
}
fn finish(ui: &Ui, selected: Selection) {
    if serde_json::to_writer(std::io::stdout().lock(), &selected).is_err() {
        std::process::exit(2);
    }
    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
}
impl eframe::App for Chooser {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if crate::i18n::changed(&mut self.watch, ctx, vec![]) {
            crate::i18n::refresh();
        }
        CentralPanel::default()
            .frame(vetrune_ui::frames::dialog())
            .show(ctx, |ui| {
                let (r, h) = ui.allocate_exact_size(vec2(ui.available_width(), 33.), Sense::drag());
                vetrune_ui::window::title_bar(&h);
                crate::accessibility::window_controls(ui, r.left_center() + vec2(6., 0.));
                let heading = if self.opt.title.is_empty() {
                    tr("portal.title")
                } else {
                    &self.opt.title
                };
                ui.painter().with_clip_rect(r).text(
                    r.left_center() + vec2(79., 0.),
                    Align2::LEFT_CENTER,
                    heading,
                    FontId::proportional(18.),
                    theme::rgb(0x1e3050),
                );
                if self.opt.consent.is_some() {
                    self.consent(ui);
                    return;
                }
                ui.label(format!(
                    "{}  ·  {}",
                    if self.opt.app.is_empty() {
                        tr("portal.title")
                    } else {
                        &self.opt.app
                    },
                    self.folder.display()
                ));
                ui.separator();
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        let accept = if self.opt.accept.is_empty() {
                            tr(if self.opt.mode == Mode::Open {
                                "Open"
                            } else {
                                "Save"
                            })
                            .into()
                        } else {
                            self.opt.accept.replace('_', "")
                        };
                        if ui
                            .add(
                                theme::palette()
                                    .primary_action(accept)
                                    .min_size(vec2(112., 32.)),
                            )
                            .clicked()
                        {
                            self.accept(ui);
                        }
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        if !self.error.is_empty() {
                            ui.colored_label(theme::rgb(0xac2334), &self.error);
                        } else if self.opt.multiple {
                            ui.label(format!("{} {}", tr("portal.selected"), self.picked.len()));
                        }
                    });
                    ui.separator();
                    ui.with_layout(Layout::top_down(Align::Min), |ui| self.listing(ui));
                });
            });
        if self.confirming.is_some() {
            let response = Modal::new(Id::new("overwrite"))
                .frame(vetrune_ui::frames::dialog())
                .show(ctx, |ui| {
                    ui.set_width(350.);
                    ui.heading(tr("portal.overwrite"));
                    if let Some(s) = &self.confirming {
                        ScrollArea::vertical().max_height(135.).show(ui, |ui| {
                            for uri in &s.uris {
                                ui.label(uri);
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        if ui.add(vetrune_ui::action(tr("Cancel"))).clicked() {
                            self.confirming = None;
                        }
                        if ui
                            .add(theme::palette().destructive_action(tr("portal.replace")))
                            .clicked()
                            && let Some(value) = self.confirming.take()
                        {
                            finish(ui, value);
                        }
                    });
                });
            if response.should_close() {
                self.confirming = None;
            }
        } else if ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}
