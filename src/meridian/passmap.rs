//! PLAYERPASSMAP v3: два бита на клетку, Z меняется быстрее X.
pub(crate) fn walls(side: usize, bits: &[u32]) -> Option<Vec<(u32, u32)>> {
    if !(1..=4096).contains(&side) || bits.len() != (side * side).div_ceil(16) {
        return None;
    }
    let mut walls = Vec::new();
    for i in 0..side * side {
        match (bits[i / 16] >> (2 * (i % 16))) & 3 {
            0 | 1 => {} // Проезд и глубина запретной зоны.
            2 => walls.push(((i / side) as u32, (i % side) as u32)),
            _ => return None,
        }
    }
    Some(walls)
}

#[cfg(test)]
mod tests {
    #[test]
    fn contour_in_xz_order_across_words() {
        let bits = [0x8000_0009, 2, 0, 0];
        assert_eq!(super::walls(8, &bits).unwrap(), [(0, 1), (1, 7), (2, 0)]);
        assert!(super::walls(8, &bits[..3]).is_none());
        assert!(super::walls(4, &[3]).is_none());
    }
}
