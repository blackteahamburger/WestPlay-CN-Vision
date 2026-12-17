//! Compile the bundled displays into static tables. Neither the game plugin
//! nor the host needs a JSON parser on the render thread.
use std::{collections::BTreeMap, env, fmt::Write, fs, path::PathBuf};

use indexmap::IndexMap;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Display {
    slot: u16,
    page_height: u32,
    scripts: Vec<String>,
    #[serde(default)]
    bus: bool,
    models: Option<IndexMap<String, Model>>,
    // Presentation overrides are type checked by the cabin UI.
    #[serde(rename = "profile")]
    _profile: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    glass: Option<Glass>,
    #[serde(rename = "profile")]
    _profile: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Glass {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    width_cm: f64,
    height_cm: f64,
}

fn main() {
    let mut slots = BTreeMap::new();
    let mut ids = std::collections::HashSet::new();
    let mut scripts = std::collections::HashSet::new();
    for path in ["screens/stock.json", "screens/addons.json"] {
        println!("cargo:rerun-if-changed={path}");
        let entries: IndexMap<String, Display> =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap_or_else(|err| panic!("{path}: {err}"));
        for (id, display) in entries {
            assert!(
                !id.is_empty() && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "invalid layout name {id}"
            );
            assert!(ids.insert(id.replace('-', "_")), "duplicate layout {id}");
            assert_ne!(id, "adaptive", "reserved layout name");
            assert!(display.page_height > 0, "{id}: empty page");
            // The ETS2 compatibility adapter supplies its own ui/gps.sii in place
            // of the factory script. The factory binding stays on the generic slot.
            let no_factory_script = matches!(id.as_str(), "tablet" | "cluster" | "gps-compat");
            assert_eq!(display.scripts.is_empty(), no_factory_script, "{id}: GPS scripts");
            assert!(display.scripts.iter().all(|s| s.starts_with("ui/") && s.ends_with(".sii")), "{id}: GPS path");
            for path in &display.scripts {
                assert!(scripts.insert(path.clone()), "{id}: duplicate GPS script {path}");
            }
            let slot = display.slot;
            assert!(slots.insert(slot, (id, display)).is_none(), "duplicate screen slot {slot}");
        }
    }

    // Sort by the explicit texture slot. Dense array indices remain process-local.
    let mut out = String::from("static LAYOUTS: &[ScreenLayout] = &[\n");
    for (slot, (id, display)) in &slots {
        let mut models = Vec::new();
        let mut glass = String::new();
        if let Some(entries) = &display.models {
            assert!(!entries.is_empty(), "{id}: empty vehicle allowlist");
            for (model, entry) in entries {
                assert!(!model.is_empty() && !model.starts_with("vehicle."), "{id}: expected a bare model id");
                models.push(model);
                if let Some(g) = &entry.glass {
                    assert!(
                        0.0 <= g.left
                            && g.left < g.right
                            && g.right <= 1.0
                            && 0.0 <= g.top
                            && g.top < g.bottom
                            && g.bottom <= 1.0
                            && g.width_cm > 0.0
                            && g.height_cm > 0.0,
                        "{id}/{model}: invalid glass"
                    );
                    writeln!(glass,
                        "({model:?}, Glass {{ left: {:?}, right: {:?}, top: {:?}, bottom: {:?}, width_cm: {:?}, height_cm: {:?} }}),",
                        g.left, g.right, g.top, g.bottom, g.width_cm, g.height_cm
                    ).unwrap();
                }
            }
        }
        writeln!(
            out,
            "ScreenLayout {{ id: {id:?}, slot: {slot}, gps_scripts: &{:?}, page_height: {}, bus: {},
             models: &{models:?}, glasses: &[{glass}] }},",
            display.scripts, display.page_height, display.bus,
        )
        .unwrap();
    }
    out.push_str("];\n");
    for name in ["tablet", "cluster"] {
        let index = slots.values().position(|(id, _)| id == name).unwrap_or_else(|| panic!("missing {name}"));
        writeln!(out, "const {}_INDEX: usize = {index};", name.to_uppercase()).unwrap();
    }
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("screens.rs"), out).unwrap();
}
