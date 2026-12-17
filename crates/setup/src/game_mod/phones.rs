//! Keep the phone GPS script's logical window and UVs. Increase only the
//! game's intermediate render target, which otherwise downsamples text twice.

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
    paths
        .into_iter()
        .filter_map(|path| {
            let entry = zip.by_name(&path).ok()?;
            if entry.size() > 1_048_576 {
                return None;
            }
            let mut text = String::new();
            entry.take(1_048_577).read_to_string(&mut text).ok()?;
            Some((path, sharpen(&text)?.into_bytes()))
        })
        .collect()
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
    let mut paths: Vec<_> = zip.file_names().filter(|p| definition(p)).map(str::to_owned).collect();
    paths.sort();
    paths.retain(|p| {
        zip.by_name(p).ok().is_some_and(|entry| {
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
