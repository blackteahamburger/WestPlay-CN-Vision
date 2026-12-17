//! Builds WestPlay's mod with its own MAN TGX 2020 script (and the interior pointing at it), so the
//! game's DLC script can't win: the DLC loads before the mod and the game kept its own screen.
use std::io::{Cursor, Read, Write};
use std::path::Path;

use westplay_mapdata::files::GameFiles;
use westplay_setup::{cab_mark::Marks, game::Kind, game_mod};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const SCRIPT: &str = "ui/dashboard/man_tgx_2020_gps.sii";
    const OWN: &str = "ui/dashboard/westplay_man_tgx_2020_gps.sii";
    const INTERIOR: &str = "def/vehicle/truck/man.tgx_2020/interior/computers.sui";
    let dir = std::env::args().nth(1).expect("game dir");
    let out = std::env::args().nth(2).expect("mod dir");
    let files = GameFiles::install(Path::new(&dir))?;
    let (bytes, _) = game_mod::build(&files, &[], &Marks::default(), Kind::Ets2, None)?;

    // Reuse the installed layout's texture slot and crop. Keep a single copy of the interior.
    let mut source = ZipArchive::new(Cursor::new(bytes))?;
    let mut script = Vec::new();
    source.by_name(SCRIPT)?.read_to_end(&mut script)?;
    let mut interior = String::new();
    if let Ok(mut file) = source.by_name(INTERIOR) {
        file.read_to_string(&mut interior)?;
    } else {
        interior = String::from_utf8(files.read(INTERIOR)?.ok_or("missing MAN interior")?)?;
    }
    if !interior.contains(SCRIPT) {
        return Err("MAN interior no longer uses the expected GPS script".into());
    }
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..source.len() {
        let file = source.by_index(i)?;
        if !matches!(file.name(), INTERIOR | OWN) {
            output.raw_copy_file(file)?;
        }
    }
    output.start_file(OWN, SimpleFileOptions::default())?;
    output.write_all(&script)?;
    output.start_file(INTERIOR, SimpleFileOptions::default())?;
    output.write_all(interior.replace(SCRIPT, OWN).as_bytes())?;
    let path = game_mod::install(&output.finish()?.into_inner(), Path::new(&out), Kind::Ets2)?;
    println!("  written: {}", path.display());
    Ok(())
}
