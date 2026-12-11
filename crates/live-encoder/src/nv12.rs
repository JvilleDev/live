//! BGRA to NV12 on the CPU (Rec.709, limited range), for the software encoder.

/// `bgra` holds `height` rows of `pitch` bytes. `width` and `height` are even.
pub fn from_bgra(bgra: &[u8], pitch: usize, width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 3 / 2];
    let (luma, chroma) = out.split_at_mut(width * height);
    let pairs = luma.chunks_exact_mut(width * 2).zip(chroma.chunks_exact_mut(width));
    for (row, (y_rows, uv_row)) in pairs.enumerate() {
        let (y0, y1) = y_rows.split_at_mut(width);
        let top = &bgra[row * 2 * pitch..][..width * 4];
        let bottom = &bgra[(row * 2 + 1) * pitch..][..width * 4];
        let blocks = top.chunks_exact(8).zip(bottom.chunks_exact(8));
        let targets = y0.chunks_exact_mut(2).zip(y1.chunks_exact_mut(2)).zip(uv_row.chunks_exact_mut(2));
        for ((a, b), ((y0, y1), uv)) in blocks.zip(targets) {
            let ([y00, y01], [y10, y11]) = (y0, y1) else { continue };
            let mut sum = (0i32, 0i32, 0i32);
            for (pixel, y) in [&a[0..4], &a[4..8], &b[0..4], &b[4..8]].into_iter().zip([y00, y01, y10, y11]) {
                let (blue, green, red) = (pixel[0] as i32, pixel[1] as i32, pixel[2] as i32);
                *y = (((47 * red + 157 * green + 16 * blue + 128) >> 8) + 16) as u8;
                sum = (sum.0 + red, sum.1 + green, sum.2 + blue);
            }
            // One chroma sample for the four pixels: their average, hence the extra shift by 2.
            let (red, green, blue) = sum;
            uv[0] = (((-26 * red - 86 * green + 112 * blue + 512) >> 10) + 128) as u8;
            uv[1] = (((112 * red - 102 * green - 10 * blue + 512) >> 10) + 128) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(b: u8, g: u8, r: u8) -> Vec<u8> {
        // Two rows of two pixels, with 4 bytes of padding per row.
        [b, g, r, 255, b, g, r, 255, 9, 9, 9, 9].repeat(2)
    }

    #[test]
    fn limited_range_black_white_and_red() {
        assert_eq!(from_bgra(&solid(0, 0, 0), 12, 2, 2), [16, 16, 16, 16, 128, 128]);
        assert_eq!(from_bgra(&solid(255, 255, 255), 12, 2, 2), [235, 235, 235, 235, 128, 128]);
        assert_eq!(from_bgra(&solid(0, 0, 255), 12, 2, 2), [63, 63, 63, 63, 102, 240]);
    }
}
