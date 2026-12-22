//! English UI strings are also the fallback keys. Do not translate paths,
//! commands, document names or user-provided text.
use eframe::egui::{self, Ui};
use std::{
    collections::HashMap,
    fs, io,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

static RUSSIAN: AtomicBool = AtomicBool::new(false);
macro_rules! tables {
    ($lang:literal) => {
        [
            include_str!(concat!("../locales/", $lang, "/shell.tsv")),
            include_str!(concat!("../locales/", $lang, "/files.tsv")),
            include_str!(concat!("../locales/", $lang, "/terminal.tsv")),
            include_str!(concat!("../locales/", $lang, "/settings.tsv")),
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
            include_str!(concat!("../locales/", $lang, "/accessibility.tsv")),
            include_str!(concat!("../locales/", $lang, "/portal.tsv")),
            include_str!(concat!("../locales/", $lang, "/wallpapers.tsv")),
        ]
    };
}
const TABLES: [&str; 26] = tables!("ru");
const EN_TABLES: [&str; 26] = tables!("en");
type Catalog = HashMap<&'static str, &'static str>;
fn catalog(ru: bool) -> &'static Catalog {
    static RU: OnceLock<Catalog> = OnceLock::new();
    static EN: OnceLock<Catalog> = OnceLock::new();
    let (cache, source) = if ru {
        (&RU, &TABLES)
    } else {
        (&EN, &EN_TABLES)
    };
    cache.get_or_init(|| {
        source
            .iter()
            .flat_map(|s| s.lines())
            .filter_map(|line| line.split_once('\t'))
            .collect()
    })
}
pub fn select_for_process(russian: bool) {
    RUSSIAN.store(russian, Ordering::Relaxed);
}
pub fn ru() -> bool {
    RUSSIAN.load(Ordering::Relaxed)
}
pub fn tr(key: &str) -> &str {
    for_language(key, ru())
}
pub fn for_language(key: &str, ru: bool) -> &str {
    catalog(ru)
        .get(key)
        .or_else(|| catalog(false).get(key))
        .copied()
        .unwrap_or(key)
}
pub fn russian(key: &str) -> &str {
    for_language(key, true)
}

fn config_path() -> PathBuf {
    crate::preferences::path("language")
}

fn is_russian(locale: &str) -> bool {
    locale
        .trim()
        .split(['.', '_', '-', '@'])
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("ru"))
}

pub fn changed(
    watch: &mut crate::watch::Watch,
    ctx: &egui::Context,
    mut paths: Vec<PathBuf>,
) -> bool {
    paths.push(config_path());
    paths.push(crate::settings::config_path());
    let changed = watch.update(ctx, &paths);
    if changed {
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
    let next = is_russian(&language);
    RUSSIAN.swap(next, Ordering::Relaxed) != next
}

fn save(russian: bool) -> io::Result<()> {
    crate::preferences::write("language", if russian { b"ru\n" } else { b"en\n" })?;
    RUSSIAN.store(russian, Ordering::Relaxed);
    Ok(())
}

pub fn picker(ui: &mut Ui) {
    let id = ui.make_persistent_id("language-save-error");
    ui.horizontal(|ui| {
        ui.set_min_height(32.);
        ui.label(tr("Language"));
        for (russian, name) in [
            (true, for_language("language.name", true)),
            (false, for_language("language.name", false)),
        ] {
            if ui.selectable_label(ru() == russian, name).clicked() {
                let error = save(russian)
                    .err()
                    .map(|e| e.to_string())
                    .unwrap_or_default();
                ui.data_mut(|data| data.insert_temp(id, error));
                ui.ctx().request_repaint();
            }
        }
    });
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
        for line in TABLES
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
