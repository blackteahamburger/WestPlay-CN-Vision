//! Put a second, transparent screen directly over a GPS accessory's own map.
//! The game does not always run the UI of a dashboard hookup. Its model,
//! however, is drawn even then, just like the standalone tablet.
use super::*;

/// Only the single-look, unskinned v4/v21 models we can check completely.
/// Build both files locally. An unknown layout keeps the Workshop originals.
pub(crate) fn overlay(
    mut descriptor: Vec<u8>,
    mut model: Vec<u8>,
    material: &str,
    size: [u32; 2],
    mut displays_map: impl FnMut(&str) -> bool,
) -> Option<(Vec<u8>, Vec<u8>)> {
    let md = |index| word(&descriptor, index).ok().map(|v| v as usize);
    let slots = md(1)?;
    let parts = md(5)?;
    let variants = md(4)?;
    let table = md(14)?;
    let strings = md(15)?;
    let values = md(12)?;
    if md(0)? != 4
        || md(2)? != 1
        || !(1..=128).contains(&slots)
        || !(1..=64).contains(&parts)
        || !(1..=64).contains(&variants)
        || md(7)? != parts * 4
        || values % 4 != 0
        || table < 64
        || table % 4 != 0
        || table + slots * 4 != strings
        || strings + md(8)? != descriptor.len()
    {
        return None;
    }
    let mut map = None;
    for i in 0..slots {
        let offset = md(table / 4 + i)?;
        if offset < strings {
            return None;
        }
        let tail = descriptor.get(offset..)?;
        let name = std::str::from_utf8(tail.get(..tail.iter().position(|&b| b == 0)?)?).ok()?;
        if displays_map(name) && map.replace(i).is_some() {
            return None;
        }
    }
    let map = map?;
    let field = |index| word(&model, index).ok().map(|v| v as usize);
    let count = field(PIECES)?;
    let pieces = field(PIECES_AT)?;
    let vertices = field(VERTICES_AT)?;
    let indices = field(INDICES_AT)?;
    if field(0)? != PMG_MAGIC as usize
        || field(PARTS)? != parts
        || !(1..=256).contains(&count)
        || model.get(12..32)? != [0; 20]
        || field(PARTS_AT)? != HEADER_SIZE
        || pieces != HEADER_SIZE + parts * PART_SIZE
        || field(LOCATORS_AT)? != pieces
        || field(STRINGS_AT)? != vertices
        || field(STRINGS_AT + 1)? != 0
        || vertices != pieces + count * PIECE_SIZE
        || vertices + field(VERTICES_AT + 1)? != indices
        || indices + field(INDICES_AT + 1)? != model.len()
    {
        return None;
    }
    let mut screen = None;
    for i in 0..count {
        let p = (pieces + i * PIECE_SIZE) / 4;
        if field(p + PIECE_MATERIAL)? == map && screen.replace(i).is_some() {
            return None;
        }
    }
    let screen = screen?;
    let mut part = None;
    let mut end = 0;
    for i in 0..parts {
        let p = (HEADER_SIZE + i * PART_SIZE) / 4;
        if field(p + 3)? != end {
            return None;
        }
        end += field(p + 2)?;
        if part.is_none() && screen < end {
            part = Some((i, end));
        }
    }
    let (owner, at) = part?;
    if end != count || (0..variants).any(|v| md(values / 4 + v * parts + owner) != Some(1)) {
        return None;
    }
    let mut glass = read_piece(&model, screen).ok()?;
    if word(&glass.record, 2).ok()? != (-16i32 as u32)
        || word(&glass.record, 3).ok()? != 1
        || !(3 * 36..=512 * 36).contains(&glass.vertices.len())
        || glass.indices.is_empty()
        || glass.indices.len() % 6 != 0
        || glass.indices.chunks_exact(2).any(|b| u16::from_le_bytes([b[0], b[1]]) as usize >= glass.vertices.len() / 36)
    {
        return None;
    }
    project(&mut glass, size)?;
    set(&mut glass.record, PIECE_MATERIAL * 4, slots as u32);
    glass.indices.resize(glass.indices.len().next_multiple_of(4), 0);
    // Keep the pieces, vertex streams and index streams in the same order.
    let insert = pieces + at * PIECE_SIZE;
    let v = if at == count { indices } else { field(insert / 4 + PIECE_POSITIONS)? };
    let f = if at == count { model.len() } else { field(insert / 4 + PIECE_INDEX_AT)? };
    if !(vertices..=indices).contains(&v) || !(indices..=model.len()).contains(&f) || f % 2 != 0 {
        return None;
    }
    let dv = glass.vertices.len();
    let df = glass.indices.len();
    let vbase = vertices + PIECE_SIZE;
    let ibase = indices + PIECE_SIZE + dv;
    let ilen = model.len() - indices + df;
    for i in 0..count {
        let p = pieces + i * PIECE_SIZE;
        for j in PIECE_POSITIONS..PIECE_INDEX_AT {
            let offset = word(&model[p..], j).ok()?;
            if offset == u32::MAX {
                continue;
            }
            let x = offset as usize;
            if !(vertices..indices).contains(&x) {
                return None;
            }
            set(&mut model, p + j * 4, (x + PIECE_SIZE + if x >= v { dv } else { 0 }) as u32);
        }
        let x = word(&model[p..], PIECE_INDEX_AT).ok()? as usize;
        if !(indices..model.len()).contains(&x) {
            return None;
        }
        set(&mut model, p + PIECE_INDEX_AT * 4, (x + PIECE_SIZE + dv + if x >= f { df } else { 0 }) as u32);
    }
    for (j, delta) in [(PIECE_POSITIONS, 0), (PIECE_NORMALS, 12), (PIECE_UVS, 28), (PIECE_COLOURS, 24)] {
        set(&mut glass.record, j * 4, (v + PIECE_SIZE + delta) as u32);
    }
    set(&mut glass.record, PIECE_INDEX_AT * 4, (f + PIECE_SIZE + dv) as u32);
    for i in owner..parts {
        let at = HEADER_SIZE + i * PART_SIZE + if i == owner { 8 } else { 12 };
        let n = word(&model, at / 4).ok()?;
        set(&mut model, at, n + 1);
    }
    for (i, value) in [
        (PIECES, count + 1),
        (STRINGS_AT, vbase),
        (VERTICES_AT, vbase),
        (VERTICES_AT + 1, ibase - vbase),
        (INDICES_AT, ibase),
        (INDICES_AT + 1, ilen),
    ] {
        set(&mut model, i * 4, value as u32);
    }
    // Expand the model bounds by at most the displacement of the added glass.
    for (i, delta) in [(3, OFFSET), (4, -OFFSET), (5, -OFFSET), (6, -OFFSET), (7, OFFSET), (8, OFFSET), (9, OFFSET)] {
        let pos = (BOUNDS + i) * 4;
        let current = float(&model, pos).ok()?;
        set_float(&mut model, pos, current + delta);
    }
    model.reserve(PIECE_SIZE + dv + df);
    model.splice(f..f, glass.indices);
    model.splice(v..v, glass.vertices);
    model.splice(insert..insert, glass.record);

    // One new pointer before the string table, one new string at its end.
    let last = (descriptor.len() + 4) as u32;
    for i in 0..slots {
        let old = word(&descriptor, table / 4 + i).ok()?;
        set(&mut descriptor, table + i * 4, old + 4);
    }
    descriptor.splice(strings..strings, last.to_le_bytes());
    descriptor.extend_from_slice(material.as_bytes());
    descriptor.push(0);
    let len = descriptor.len() - strings - 4;
    set(&mut descriptor, 4, (slots + 1) as u32);
    set(&mut descriptor, 32, len as u32);
    set(&mut descriptor, 60, (strings + 4) as u32);
    Some((descriptor, model))
}

const OFFSET: f32 = 0.00012;

fn project(glass: &mut Piece, [w, h]: [u32; 2]) -> Option<()> {
    let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
    for v in glass.vertices.chunks_exact(36) {
        for i in 0..2 {
            let x = float(v, 28 + 4 * i).ok()?;
            if !x.is_finite() {
                return None;
            }
            low[i] = low[i].min(x);
            high[i] = high[i].max(x);
        }
    }
    if (0..2).any(|i| !(0.2..=1.01).contains(&(high[i] - low[i]))) {
        return None;
    }
    for v in glass.vertices.chunks_exact_mut(36) {
        for i in [0, 4, 8] {
            let n = float(v, i + 12).ok()?;
            let x = float(v, i).ok()? + n * OFFSET;
            if !x.is_finite() || n.abs() > 1.001 {
                return None;
            }
            set_float(v, i, x);
        }
        // SCS's UI render target uses the opposite vertical direction to a static texture.
        let u = (float(v, 28).ok()? - low[0]) / (high[0] - low[0]);
        let t = (float(v, 32).ok()? - low[1]) / (high[1] - low[1]);
        set_float(v, 28, (0.5 + (westplay_shared::SCREEN_WIDTH - 1) as f32 * u) / w as f32);
        set_float(v, 32, (0.5 + (westplay_shared::SCREEN_HEIGHT - 1) as f32 * (1.0 - t)) / h as f32);
    }
    set_bounds(glass).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_glass_preserves_the_factory_geometry_and_uses_the_whole_page() {
        let original = model(727, Origin::Base(0.0)).unwrap();
        let md = descriptor().unwrap();
        let mat = "/material/ui/westplay/glass_1387_779.mat";
        let is_screen = |p: &str| p.ends_with("/screen.mat");
        let size = [1387, 779];
        let (new_md, new_model) = overlay(md.clone(), original.clone(), mat, size, is_screen).unwrap();
        assert_eq!(word(&new_md, 1), Ok(3));
        assert!(new_md.ends_with(format!("{mat}\0").as_bytes()));
        let count = word(&original, PIECES).unwrap() as usize;
        assert_eq!(word(&new_model, PIECES), Ok(count as u32 + 1));
        for i in 0..count {
            let src = read_piece(&original, i).unwrap();
            let dst = read_piece(&new_model, i).unwrap();
            assert_eq!(src.vertices, dst.vertices);
            assert_eq!(src.indices, dst.indices);
            assert_eq!(src.record[..64], dst.record[..64]);
        }
        let glass = read_piece(&new_model, count).unwrap();
        let screen = read_piece(&original, SCREEN).unwrap();
        assert_eq!(glass.indices, screen.indices);
        let mut min = [f32::MAX; 2];
        let mut max = [f32::MIN; 2];
        for (before, after) in screen.vertices.chunks_exact(36).zip(glass.vertices.chunks_exact(36)) {
            for axis in [0, 4, 8] {
                assert_eq!(
                    float(after, axis).unwrap(),
                    float(before, axis).unwrap() + OFFSET * float(before, axis + 12).unwrap()
                );
            }
            for i in 0..2 {
                let px = float(after, 28 + i * 4).unwrap() * size[i] as f32;
                min[i] = min[i].min(px);
                max[i] = max[i].max(px);
            }
        }
        for (value, expected) in [(min[0], 0.5), (min[1], 0.5), (max[0], 1279.5), (max[1], 719.5)] {
            assert!((value - expected).abs() < 0.001);
        }
        assert!(overlay(md.clone(), original.clone(), mat, size, |_| true).is_none());
        assert!(overlay(md.clone(), original[..original.len() - 1].to_vec(), mat, size, is_screen).is_none());
        assert!(overlay(md[..55].to_vec(), original, mat, size, is_screen).is_none());
    }
}
