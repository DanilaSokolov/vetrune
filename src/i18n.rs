//! English UI strings are also the fallback keys. Do not translate paths,
//! commands, document names or user-provided text.
use eframe::egui::{self, ComboBox, Ui};
use std::{
    collections::HashMap,
    fs, io,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Debug)]
struct Language {
    code: &'static str,
    tables: &'static [&'static str],
    catalog: OnceLock<Catalog>,
}

macro_rules! tables {
    ($lang:literal) => {
        [
            include_str!(concat!("../locales/", $lang, "/shell.tsv")),
            include_str!(concat!("../locales/", $lang, "/files.tsv")),
            include_str!(concat!("../locales/", $lang, "/places.tsv")),
            include_str!(concat!("../locales/", $lang, "/nearby.tsv")),
            include_str!(concat!("../locales/", $lang, "/printing.tsv")),
            include_str!(concat!("../locales/", $lang, "/cups.tsv")),
            include_str!(concat!("../locales/", $lang, "/scan.tsv")),
            include_str!(concat!("../locales/", $lang, "/terminal.tsv")),
            include_str!(concat!("../locales/", $lang, "/settings.tsv")),
            include_str!(concat!("../locales/", $lang, "/mixer.tsv")),
            include_str!(concat!("../locales/", $lang, "/bluetooth.tsv")),
            include_str!(concat!("../locales/", $lang, "/network.tsv")),
            include_str!(concat!("../locales/", $lang, "/network_modes.tsv")),
            include_str!(concat!("../locales/", $lang, "/connectivity.tsv")),
            include_str!(concat!("../locales/", $lang, "/fingerprint.tsv")),
            include_str!(concat!("../locales/", $lang, "/lock.tsv")),
            include_str!(concat!("../locales/", $lang, "/store.tsv")),
            include_str!(concat!("../locales/", $lang, "/login.tsv")),
            include_str!(concat!("../locales/", $lang, "/editor.tsv")),
            include_str!(concat!("../locales/", $lang, "/arch_install.tsv")),
            include_str!(concat!("../locales/", $lang, "/layout.tsv")),
            include_str!(concat!("../locales/", $lang, "/tour.tsv")),
            include_str!(concat!("../locales/", $lang, "/monitor.tsv")),
            include_str!(concat!("../locales/", $lang, "/power.tsv")),
            include_str!(concat!("../locales/", $lang, "/calendar.tsv")),
            include_str!(concat!("../locales/", $lang, "/notes.tsv")),
            include_str!(concat!("../locales/", $lang, "/mail.tsv")),
            include_str!(concat!("../locales/", $lang, "/notifications.tsv")),
            include_str!(concat!("../locales/", $lang, "/launcher.tsv")),
            include_str!(concat!("../locales/", $lang, "/setup.tsv")),
            include_str!(concat!("../locales/", $lang, "/setup_backend.tsv")),
            include_str!(concat!("../locales/", $lang, "/selection.tsv")),
            include_str!(concat!("../locales/", $lang, "/gallery.tsv")),
            include_str!(concat!("../locales/", $lang, "/teleport.tsv")),
            include_str!(concat!("../locales/", $lang, "/share.tsv")),
            include_str!(concat!("../locales/", $lang, "/projector.tsv")),
            include_str!(concat!("../locales/", $lang, "/profile.tsv")),
            include_str!(concat!("../locales/", $lang, "/scale.tsv")),
            include_str!(concat!("../locales/", $lang, "/glyphs.tsv")),
            include_str!(concat!("../locales/", $lang, "/accessibility.tsv")),
            include_str!(concat!("../locales/", $lang, "/portal.tsv")),
            include_str!(concat!("../locales/", $lang, "/wallpapers.tsv")),
            include_str!(concat!("../locales/", $lang, "/security.tsv")),
        ]
    };
}
type Catalog = HashMap<&'static str, &'static str>;
const EN_INDEX: usize = 0;
const RU_INDEX: usize = 1;

// Add a language and its `tables!()` source in this one array. Each catalog
// is initialized lazily and independently on first use.
static LANGUAGES: [Language; 2] = [
    Language {
        code: "en",
        tables: &tables!("en"),
        catalog: OnceLock::new(),
    },
    Language {
        code: "ru",
        tables: &tables!("ru"),
        catalog: OnceLock::new(),
    },
];
static LANGUAGE: AtomicU8 = AtomicU8::new(EN_INDEX as u8);

fn catalog(index: usize) -> &'static Catalog {
    let language = &LANGUAGES[index.min(LANGUAGES.len() - 1)];
    let tables = language.tables;
    language.catalog.get_or_init(|| {
        tables
            .iter()
            .flat_map(|s| s.lines())
            .filter_map(|line| line.split_once('\t'))
            .collect()
    })
}
pub fn select_for_process(russian: bool) {
    set_language(if russian { RU_INDEX } else { EN_INDEX });
}
pub fn ru() -> bool {
    current_index() == RU_INDEX
}
pub fn tr(key: &str) -> &str {
    language_text(key, current_index())
}
pub fn for_language(key: &str, ru: bool) -> &str {
    language_text(key, if ru { RU_INDEX } else { EN_INDEX })
}
fn language_text(key: &str, index: usize) -> &str {
    catalog(index)
        .get(key)
        .or_else(|| catalog(EN_INDEX).get(key))
        .copied()
        .unwrap_or(key)
}
pub fn russian(key: &str) -> &str {
    language_text(key, RU_INDEX)
}

fn config_path() -> PathBuf {
    crate::preferences::path("language")
}

fn current_index() -> usize {
    (LANGUAGE.load(Ordering::Relaxed) as usize).min(LANGUAGES.len() - 1)
}

fn set_language(index: usize) {
    LANGUAGE.store(index.min(LANGUAGES.len() - 1) as u8, Ordering::Relaxed);
}

fn language_index(locale: &str) -> usize {
    let code = locale
        .trim()
        .split(['.', '_', '-', '@'])
        .next()
        .unwrap_or_default();
    LANGUAGES
        .iter()
        .position(|language| language.code.eq_ignore_ascii_case(code))
        .unwrap_or(0)
}

#[cfg(test)]
fn is_russian(locale: &str) -> bool {
    language_index(locale) == RU_INDEX
}

pub fn changed(
    watch: &mut crate::watch::Watch,
    ctx: &egui::Context,
    mut paths: Vec<PathBuf>,
) -> bool {
    paths.push(config_path());
    paths.push(crate::settings::config_path());
    let output = crate::display::output_path();
    paths.push(crate::display::scale_path());
    paths.extend(output.iter().cloned());
    let changed = watch.update(ctx, &paths);
    if changed {
        crate::display::sync_output(ctx, output.as_deref());
        crate::theme::refresh(ctx);
    }
    changed
}

pub fn refresh() -> bool {
    let language = fs::read_to_string(config_path())
        .ok()
        .or_else(|| {
            ["VETRUNE_LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
                .into_iter()
                .find_map(|name| std::env::var(name).ok().filter(|s| !s.is_empty()))
        })
        .unwrap_or_default();
    let next = language_index(&language);
    let changed = current_index() != next;
    set_language(next);
    changed
}

fn save(index: usize) -> io::Result<()> {
    let language = &LANGUAGES[index.min(LANGUAGES.len() - 1)];
    crate::preferences::write("language", format!("{}\n", language.code).as_bytes())?;
    set_language(index);
    Ok(())
}

pub fn picker(ui: &mut Ui) {
    let id = ui.make_persistent_id("language-save-error");
    let mut selected = current_index();
    ui.horizontal(|ui| {
        ui.set_min_height(32.);
        ui.label(tr("Language"));
        ComboBox::from_id_salt("settings-language")
            .selected_text(language_text("language.name", current_index()))
            .width(ui.available_width().clamp(96., 190.))
            .show_ui(ui, |ui| {
                for index in 0..LANGUAGES.len() {
                    let name = language_text("language.name", index);
                    ui.selectable_value(&mut selected, index, name);
                }
            });
    });
    if selected != current_index() {
        let error = save(selected)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        ui.data_mut(|data| data.insert_temp(id, error));
        ui.ctx().request_repaint();
    }
    if let Some(error) = ui
        .data(|data| data.get_temp::<String>(id))
        .filter(|s| !s.is_empty())
    {
        ui.colored_label(egui::Color32::DARK_RED, error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locale_and_fallback() {
        for locale in ["ru_RU.UTF-8", "RU", "ru-RU", "ru\n"] {
            assert!(is_russian(locale));
        }
        for locale in ["en_GB", "C.UTF-8", "run", ""] {
            assert!(!is_russian(locale));
        }
        assert_eq!(russian("Language"), "Язык");
        assert_eq!(russian("Unknown key"), "Unknown key");
    }

    #[test]
    fn consistent_catalogs() {
        let mut seen = HashMap::new();
        for line in LANGUAGES[RU_INDEX]
            .tables
            .iter()
            .flat_map(|s| s.lines())
            .filter(|s| !s.is_empty())
        {
            let (key, text) = line.split_once('\t').expect("expected a translation");
            assert!(
                !key.is_empty() && !text.is_empty() && !text.contains('\t'),
                "{key}"
            );
            if let Some(old) = seen.insert(key, text) {
                assert_eq!(text, old, "conflicting translations of {key}");
            }
        }
    }
}

pub fn item_count(n: usize) -> String {
    let unit = if ru() {
        ru_item(n)
    } else if n == 1 {
        tr("items.one")
    } else {
        tr("items.many")
    };
    format!("{n} {unit}")
}

fn ru_item(n: usize) -> &'static str {
    russian(match (n % 100, n % 10) {
        (11..=14, _) => "items.many",
        (_, 1) => "items.one",
        (_, 2..=4) => "items.few",
        _ => "items.many",
    })
}

#[test]
fn russian_count_forms() {
    assert_eq!(
        [1, 2, 5, 11, 21, 114].map(ru_item),
        [
            "элемент",
            "элемента",
            "элементов",
            "элементов",
            "элемент",
            "элементов"
        ]
    );
}
