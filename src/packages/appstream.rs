//! Optional hints from local AppStream data. Only the package manager decides
//! whether a package is available and what version to offer.
use super::Distro;
use flate2::read::GzDecoder;
use std::{collections::HashSet, fs, io::Read};

pub(super) fn valid_name(name: &str) -> bool {
    super::valid_package_name(name)
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-._".contains(&b))
}

pub(super) fn desktop_packages(distro: Distro) -> HashSet<String> {
    let mut result = HashSet::new();
    let (dir, suffix) = match distro {
        Distro::Debian => ("/var/lib/swcatalog/yaml", ".yml.gz"),
        Distro::Arch | Distro::Fedora => ("/usr/share/swcatalog/xml", ".xml.gz"),
        Distro::Unsupported => return result,
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return result;
    };
    let mut budget = 96 * 1024 * 1024;
    for entry in entries.flatten().take(64) {
        let path = entry.path();
        if !entry.file_name().to_string_lossy().ends_with(suffix)
            || !path
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= 32 * 1024 * 1024)
        {
            continue;
        }
        let Ok(file) = fs::File::open(path) else {
            continue;
        };
        let mut text = String::new();
        let mut reader = GzDecoder::new(file).take(budget);
        let read = reader.read_to_string(&mut text);
        budget = reader.limit();
        if budget == 0 {
            break;
        }
        if read.is_err() {
            continue;
        }
        let mut add = |name: &str| {
            if valid_name(name) && result.len() < 16384 {
                result.insert(name.to_owned());
            }
        };
        if distro == Distro::Debian {
            // DEP-11 uses one YAML document per component, with top-level
            // scalar Type and Package fields. Ignore nested translations.
            for doc in text.split("\n---\n") {
                let mut desktop = false;
                let mut package = None;
                for line in doc.lines() {
                    if let Some(kind) = line.strip_prefix("Type: ") {
                        desktop = kind.trim() == "desktop-application";
                    } else if let Some(name) = line.strip_prefix("Package: ") {
                        package = Some(name.trim().trim_matches(['\'', '"']));
                    }
                    if let (true, Some(name)) = (desktop, package) {
                        add(name);
                        break;
                    }
                }
            }
        } else {
            for component in text.split("<component ").skip(1) {
                if let Some((attrs, body)) = component.split_once('>')
                    && attrs.contains("type=\"desktop-application\"")
                    && let Some((_, value)) = body.split_once("<pkgname>")
                    && let Some((name, _)) = value.split_once("</pkgname>")
                {
                    add(name.trim());
                }
            }
        }
    }
    result
}
