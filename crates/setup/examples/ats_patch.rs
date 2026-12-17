//! Patches each American Truck Simulator screen script the way the mod would, and says why one fails —
//! to find what a layout's script needs that the patcher doesn't find.
//!
//! `cargo run -p westplay-setup --example ats_patch -- "D:\SteamLibrary\steamapps\common\American Truck Simulator"`

use std::path::Path;

use westplay_mapdata::files::GameFiles;

fn main() {
    let dir = std::env::args().nth(1).expect("game dir");
    let files = GameFiles::install(Path::new(&dir)).expect("game files");

    let screens = ["bronco-24", "f150-2023", "cascadia", "vnl", "vnl-new", "westernstar-57x"];
    for (index, layout) in westplay_shared::screen_layouts().iter().enumerate() {
        if !screens.contains(&layout.id) {
            continue;
        }
        let texture = westplay_setup::game_mod::texture_name(layout);
        let rows = westplay_shared::ScreenLayout::texture_height(index);
        for &script in layout.gps_scripts {
            let Ok(Some(bytes)) = files.read(script) else {
                println!("  {}: {script} 读不到", layout.id);
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            match westplay_setup::game_mod::patch_gps_script(&text, &texture, None, rows) {
                Ok(patched) => println!("  ✓ {}: {} 字节 → {} 字节", layout.id, text.len(), patched.len()),
                Err(why) => println!("  ✗ {}: {why}", layout.id),
            }
        }
    }
}
