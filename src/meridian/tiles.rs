//! В NMC индекс грунта лежит в каждом узле сетки высот, включая дальние края.
use crate::formats::{tagged::Reader, xml};
use crate::level::{TileMap, CELL};
use anyhow::{ensure, Context, Result};
use std::path::Path;

pub(crate) fn load(root: &Path, data: Reader<'_>, n: usize) -> Result<TileMap> {
    let catalog = xml::load(&root.join("data/tiles/tileinfo.xml"))?;
    parse(data, n, catalog.child("LandTypes").context("нет LandTypes в tileinfo.xml")?)
}

fn parse(mut data: Reader<'_>, n: usize, types: &xml::Element) -> Result<TileMap> {
    let side = n + 1;
    let cells = data.bytes(side * side)?;
    let count = data.u32()? as usize;
    ensure!(count <= 256 && data.remaining() == count * 30, "NMC: неверный размер палитры");
    ensure!(cells.iter().all(|&i| (i as usize) < count), "NMC: индекс вне палитры");
    let mut palette = Vec::with_capacity(count);
    for i in 0..count {
        let name = data.fixed_str(30)?;
        // В r6m1 вместо имён №0 и №6 записан 0x01. Сохраняем индексы и штатный серый слой.
        if name == "\x01" {
            eprintln!("NMC: грунт №{i} без имени (0x01), используем нейтральный слой");
            palette.push(String::new());
            continue;
        }
        let file = types.children_named("type")
            .find(|t| t.attr("name").is_some_and(|s| s.eq_ignore_ascii_case(&name)))
            .and_then(|t| t.child("tile")?.attr("file"))
            .with_context(|| format!("NMC: грунт №{i} {name:?} не найден в tileinfo.xml"))?;
        palette.push(file.to_owned());
    }
    Ok(TileMap { side, step: CELL, palette, cells: cells.to_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nmc_grid_and_palette() {
        let types = xml::parse(r#"<LandTypes><type name="sand_2"><tile file="region4\sand2.dds"/></type>
            <type name="stone"><tile file="stone.dds"/></type></LandTypes>"#).unwrap();
        let mut b = vec![0, 1, 0, 1, 0, 0, 0, 1, 1];
        b.extend(2u32.to_le_bytes());
        for name in ["Stone", "Sand_2"] {
            let mut field = [0xff; 30];
            field[..name.len()].copy_from_slice(name.as_bytes());
            field[name.len()] = 0;
            b.extend(field);
        }
        let map = parse(Reader::new(&b), 2, &types).unwrap();
        assert_eq!((map.side, map.step), (3, 8.0));
        assert_eq!(map.cells, b[..9]);
        assert_eq!(map.palette, ["stone.dds", r"region4\sand2.dds"]);
        assert!(parse(Reader::new(&b[..b.len() - 1]), 2, &types).is_err());
        b[13..15].copy_from_slice(b"\x01\0");
        assert_eq!(parse(Reader::new(&b), 2, &types).unwrap().palette, ["", r"region4\sand2.dds"]);
        b[13] = b'x';
        assert!(parse(Reader::new(&b), 2, &types).is_err());
        b[13] = 1;
        b[8] = 2;
        assert!(parse(Reader::new(&b), 2, &types).is_err());
    }
}
