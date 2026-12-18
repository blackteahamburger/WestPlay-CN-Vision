//! Keep the native GPS map and add a direct display surface for phone and tablet hookups.
//! Using only the UI render target downsamples text and leaves some dashboard slots blank.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;

use crate::game::Kind;

const ITEM: &str = "3702788497";
const ROOT: &str = "def/vehicle/addon_hookups/";

fn phone_ui(value: &str) -> bool {
    matches!(
        value.trim_matches('"'),
        "/ui/dashboard/gps_h_apple.sii"
            | "/ui/dashboard/gps_v_apple.sii"
            | "/ui/dashboard/gps_h_sams.sii"
            | "/ui/dashboard/gps_v_sams.sii"
    )
}

/// A file can also contain clocks, wallpapers and off states. Preserve every
/// byte outside the size field of a complete, recognized phone GPS unit.
fn sharpen(text: &str) -> Option<String> {
    let mut output = text.to_owned();
    let mut in_unit = false;
    let mut gps = false;
    let mut size = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("accessory_hookup_int_ui_data ") {
            in_unit = true;
            gps = false;
            size = None;
        } else if in_unit && trimmed == "}" {
            if gps && let Some(at) = size {
                output.replace_range(at..at + "(1024, 1024)".len(), "(2048, 2048)");
            }
            in_unit = false;
        } else if in_unit && let Some((field, value)) = trimmed.split_once(':') {
            match (field.trim(), value.trim()) {
                ("ui_path", path) => gps = phone_ui(path),
                ("ui_drawable_size", "(1024, 1024)") => size = line.find("(1024, 1024)").map(|i| offset + i),
                _ => {}
            }
        }
        offset += line.len();
    }
    (output != text).then_some(output)
}

fn definition(path: &str) -> bool {
    path.starts_with(ROOT) && path.ends_with(".sui") && !path.contains("..") && !path.contains('\\')
}

const MODELS: &str = "vehicle/truck/upgrade/interior_decors/toystand/";
const OFF: &str = "material/ui/westplay/gps_off.dds";

fn read(zip: &mut ZipArchive<File>, path: &str, limit: u64) -> Option<Vec<u8>> {
    let mut entry = zip.by_name(path).ok()?;
    if entry.size() > limit {
        return None;
    }
    let mut data = Vec::new();
    (&mut entry).take(limit + 1).read_to_end(&mut data).ok()?;
    (entry.size() == data.len() as u64).then_some(data)
}

// Read the receiver sizes from exactly the scripts used to build this game's UI.
fn receivers() -> BTreeMap<String, [u32; 2]> {
    let mut screens = BTreeMap::new();
    let Ok(mut archive) = ZipArchive::new(std::io::Cursor::new(super::ADDONS)) else { return screens };
    for i in 0..archive.len() {
        let Ok(mut entry) = archive.by_index(i) else { continue };
        let Some(path) = entry.name().strip_prefix("ets2-phones/") else { continue };
        if !super::ui_script(path) {
            continue;
        }
        let path = format!("/{path}");
        let mut bytes = Vec::new();
        if entry.read_to_end(&mut bytes).is_ok()
            && let Some((_, (w, h))) = super::fit_portable_script(&bytes)
        {
            screens.insert(path, [w, h]);
        }
    }
    screens
}

fn path_in_pack(value: &str) -> Option<&str> {
    let path = value.strip_prefix('/')?;
    (path.starts_with(MODELS)
        && !path.contains("..")
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b)))
    .then_some(path)
}

/// Only GPS units. One definition can also contain wallpaper, clock and
/// powered-off variants. Never replace a model or texture shared with those.
#[derive(Default)]
struct Displays {
    models: BTreeMap<String, (String, [u32; 2])>,
    shared: BTreeSet<String>,
}

impl Displays {
    fn scan(&mut self, text: &str, sizes: &BTreeMap<String, [u32; 2]>) {
        for unit in text.split("accessory_hookup_int_ui_data ").skip(1) {
            let Some((unit, _)) = unit.split_once('}') else { continue };
            let Some(model) = super::ythq_quoted(unit, "model") else { continue };
            let Some(model) = path_in_pack(&model) else { continue };
            let target = super::ythq_texture_path(unit);
            let texture = target.as_deref().and_then(path_in_pack);
            let size = super::ythq_quoted(unit, "ui_path").and_then(|s| sizes.get(&s).copied());
            if let (Some(t), Some(size)) = (texture, size)
                && model.ends_with("_gps.pmd")
                && t.ends_with(".tobj")
            {
                let next = (t.to_owned(), size);
                if self.models.get(model).is_some_and(|prior| prior != &next) {
                    self.shared.insert(model.to_owned());
                }
                self.models.insert(model.to_owned(), next);
            } else {
                self.shared.insert(model.to_owned());
                if let Some(t) = texture {
                    self.shared.insert(t.to_owned());
                }
            }
        }
    }

    fn build(self, zip: &mut ZipArchive<File>, files: &mut Vec<(String, Vec<u8>)>) {
        let mut extra = BTreeMap::new();
        for (model, (texture, size)) in self.models {
            if self.shared.contains(&model) || self.shared.contains(&texture) {
                continue;
            }
            let geometry = format!("{}g", &model[..model.len() - 1]);
            let Some(md) = read(zip, &model, 65536) else { continue };
            let Some(mg) = read(zip, &geometry, 4 * 1024 * 1024) else { continue };
            let [w, h] = size;
            let glass = format!("{}/glass_{w}_{h}.mat", super::SCREEN_DIR);
            let material = format!("/{glass}");
            let Some((md, mg)) = crate::tablet::phone::overlay(md, mg, &material, size, |path| {
                if !path.starts_with("/automat/") || !path.ends_with(".mat") || path.contains("..") {
                    return false;
                }
                read(zip, &path[1..], 65536).and_then(|b| String::from_utf8(b).ok()).is_some_and(|s| {
                    s.lines().any(|line| {
                        line.trim().split_once(':').is_some_and(|(k, v)| {
                            k.trim() == "source" && v.trim().trim_matches('"').strip_prefix('/') == Some(&texture)
                        })
                    })
                })
            }) else {
                continue;
            };
            files.push((model, md));
            files.push((geometry, mg));
            extra.entry(glass).or_insert_with(|| {
                let target = format!("/{}/flex_{w}_{h}.tobj", super::SCREEN_DIR);
                crate::tablet::screen_material(&target).replace("dif.lum.rfx", "dif.lum.over.rfx").into_bytes()
            });
            // The accessory's texture object is the drawable's name. In the
            // shop it falls back to this black image. Keep the original DDS
            // itself untouched, as live navigation uses it for its backdrop.
            extra.entry(texture).or_insert_with(|| super::tobj(&format!("/{OFF}")));
        }
        if !extra.is_empty() {
            files.push((OFF.into(), super::screen_dds(16, 16, &[0, 0, 0, 255].repeat(256))));
            files.extend(extra);
        }
    }
}

fn generated(path: &str) -> bool {
    path == OFF
        || path.starts_with("material/ui/westplay/glass_")
        || (path.starts_with(MODELS)
            && (path.ends_with("_gps.pmd") || path.ends_with("_gps.pmg") || path.ends_with(".tobj")))
}

pub(super) fn overrides(kind: Kind, workshop: Option<&Path>) -> Vec<(String, Vec<u8>)> {
    if kind != Kind::Ets2 {
        return Vec::new();
    }
    let Some(item) = workshop.map(|dir| dir.join(ITEM)) else { return Vec::new() };
    let Ok(versions) = std::fs::read_to_string(item.join("versions.sii")) else { return Vec::new() };
    // Avoid choosing the wrong definitions if a future release ships several game versions.
    let packages: Vec<_> = versions
        .lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == "package_name").then(|| value.trim().trim_matches('"'))
        })
        .collect();
    let [package] = packages.as_slice() else { return Vec::new() };
    if package.is_empty() || !package.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
        return Vec::new();
    }
    let Ok(file) = File::open(item.join(format!("{package}.zip"))) else { return Vec::new() };
    let Ok(mut zip) = ZipArchive::new(file) else { return Vec::new() };
    let mut paths: Vec<_> = zip.file_names().filter(|p| definition(p)).map(str::to_owned).collect();
    paths.sort();
    let mut files = Vec::new();
    let mut displays = Displays::default();
    let sizes = receivers();
    for path in paths {
        let Some(bytes) = read(&mut zip, &path, 1_048_576) else { continue };
        let Ok(text) = std::str::from_utf8(&bytes) else { continue };
        displays.scan(text, &sizes);
        if let Some(fitted) = sharpen(text) {
            files.push((path, fitted.into_bytes()));
        }
    }
    displays.build(&mut zip, &mut files);
    files
}

/// Installing, updating or removing the Workshop item must also update the
/// generated overrides. The Workshop archive itself is always read-only.
pub fn phone_screens_current(kind: Kind, workshop: Option<&Path>, built: &Path) -> bool {
    if kind != Kind::Ets2 {
        return true;
    }
    let Ok(file) = File::open(built) else { return false };
    let Ok(mut zip) = ZipArchive::new(file) else { return false };
    let expected = overrides(kind, workshop);
    let mut paths: Vec<_> = zip.file_names().filter(|p| definition(p) || generated(p)).map(str::to_owned).collect();
    paths.retain(|p| {
        generated(p)
            || zip.by_name(p).ok().is_some_and(|entry| {
                let mut s = String::new();
                entry.take(1_048_577).read_to_string(&mut s).is_ok()
                    && s.lines()
                        .any(|line| line.trim().strip_prefix("ui_path:").is_some_and(|value| phone_ui(value.trim())))
            })
    });
    if paths.len() != expected.len() {
        return false;
    }
    expected.into_iter().all(|(path, bytes)| {
        let mut data = Vec::new();
        zip.by_name(&path).ok().is_some_and(|mut entry| {
            entry.size() == bytes.len() as u64 && entry.read_to_end(&mut data).is_ok() && data == bytes
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_only_dedicated_models_for_the_bundled_phone_screens() {
        let sizes = receivers();
        assert!(sizes.contains_key("/ui/dashboard/gps_h_apple.sii"));
        let unit = |model: &str, texture: &str, page: &str| {
            format!(
                "accessory_hookup_int_ui_data : x.part\n{{\n model: \"/{MODELS}{model}.pmd\"\n ui_drawable_texture_path: \"/{MODELS}{texture}.tobj\"\n ui_path: \"/ui/dashboard/{page}.sii\"\n}}\n"
            )
        };
        let mut found = Displays::default();
        found.scan(&unit("phone_gps", "gps", "gps_h_apple"), &sizes);
        let model = format!("{MODELS}phone_gps.pmd");
        let texture = format!("{MODELS}gps.tobj");
        assert_eq!(found.models[&model], (texture.clone(), sizes["/ui/dashboard/gps_h_apple.sii"]));
        assert!(found.shared.is_empty());
        found.scan(&unit("clock", "gps", "clock"), &sizes);
        assert!(found.shared.contains(&texture));
        found.scan(&unit("phone_gps", "off", "off"), &sizes);
        assert!(found.shared.contains(&model));
        found.scan(&unit("../escape_gps", "gps", "gps_h_apple"), &sizes);
        assert_eq!(found.models.len(), 1);
        assert!(overrides(Kind::Ats, None).is_empty());
        assert!(overrides(Kind::Ets2, None).is_empty());
    }

    #[test]
    fn raises_only_complete_phone_gps_units_and_preserves_the_script_and_uvs() {
        let unit = |page: &str| {
            format!(
                "accessory_hookup_int_ui_data : example.part\r\n{{\r\n  ui_path: \"/ui/dashboard/{page}.sii\"\r\n  ui_drawable_size: (1024, 1024)\r\n}}\r\n"
            )
        };
        let wallpaper = unit("slp_apple");
        let tablet = unit("gps_ipad");
        let h = unit("gps_h_apple");
        let v = unit("gps_v_sams");
        let text = format!("{wallpaper}{h}{tablet}{v}");
        let fixed = sharpen(&text).unwrap();
        assert_eq!(fixed, format!("{wallpaper}{}{tablet}{}", h.replace("1024", "2048"), v.replace("1024", "2048")));
        assert_eq!(sharpen(&fixed), None);
        assert_eq!(sharpen(h.trim_end().trim_end_matches('}')), None);
        assert_eq!(sharpen(&h.replace("1024", "4096")), None);
    }
}
