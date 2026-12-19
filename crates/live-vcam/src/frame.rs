//! Pixel formats: Live draws BGRA, the camera delivers NV12 or YUY2 (BT.601, limited range).

use crate::{HEIGHT, WIDTH};

const W: usize = WIDTH as usize;
const H: usize = HEIGHT as usize;
pub(crate) const NV12_LEN: usize = W * H * 3 / 2;
pub(crate) const YUY2_LEN: usize = W * H * 2;

pub(crate) fn black_nv12() -> Vec<u8> {
    let mut out = vec![128; NV12_LEN];
    out[..W * H].fill(16);
    out
}

fn luma(b: i32, g: i32, r: i32) -> u8 {
    (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8
}

fn chroma(b: i32, g: i32, r: i32) -> (u8, u8) {
    let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
    let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
    (u as u8, v as u8)
}

/// Write a `width` x `height` BGRA picture (both even, no larger than the camera's) centred on
/// black into `out`, which holds `NV12_LEN` bytes. Anything else leaves it black.
pub(crate) fn bgra_to_nv12(bgra: &[u8], width: u32, height: u32, out: &mut [u8]) {
    let (w, h) = (width as usize, height as usize);
    let (y_plane, uv_plane) = out.split_at_mut(W * H);
    y_plane.fill(16);
    uv_plane.fill(128);
    if w > W || h > H || w % 2 != 0 || h % 2 != 0 || bgra.len() < w * h * 4 || w == 0 {
        return;
    }
    let (left, top) = (((W - w) / 2) & !1, ((H - h) / 2) & !1);
    for (row, pair) in bgra[..w * h * 4].chunks_exact(w * 8).enumerate() {
        let (upper, lower) = pair.split_at(w * 4);
        for (line, pixels) in [upper, lower].into_iter().enumerate() {
            let start = (top + row * 2 + line) * W + left;
            for (y, p) in y_plane[start..start + w].iter_mut().zip(pixels.chunks_exact(4)) {
                *y = luma(p[0] as i32, p[1] as i32, p[2] as i32);
            }
        }
        let start = (top / 2 + row) * W + left;
        for ((uv, a), b) in uv_plane[start..start + w].chunks_exact_mut(2).zip(upper.chunks_exact(8)).zip(lower.chunks_exact(8)) {
            let mean = |i: usize| (a[i] as i32 + a[i + 4] as i32 + b[i] as i32 + b[i + 4] as i32 + 2) / 4;
            let (u, v) = chroma(mean(0), mean(1), mean(2));
            (uv[0], uv[1]) = (u, v);
        }
    }
}

pub(crate) fn nv12_to_yuy2(nv12: &[u8], out: &mut [u8]) {
    let (y_plane, uv_plane) = nv12.split_at(W * H);
    for (row, line) in out.chunks_exact_mut(W * 2).take(H).enumerate() {
        let y = &y_plane[row * W..][..W];
        let uv = &uv_plane[row / 2 * W..][..W];
        for ((o, y), uv) in line.chunks_exact_mut(4).zip(y.chunks_exact(2)).zip(uv.chunks_exact(2)) {
            o.copy_from_slice(&[y[0], uv[0], y[1], uv[1]]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_picture_is_centred_on_black() {
        let white = vec![255u8; 2 * HEIGHT as usize * 4];
        let mut out = vec![0; NV12_LEN];
        bgra_to_nv12(&white, 2, HEIGHT, &mut out);
        let left = (W - 2) / 2 & !1;
        assert_eq!((out[0], out[left], out[left + 1], out[left + 2]), (16, 235, 235, 16));
        assert_eq!(out[W * H + left], 128);
    }

    #[test]
    fn yuy2_interleaves_the_planes() {
        let mut nv12 = black_nv12();
        nv12[1] = 200;
        nv12[W * H] = 90;
        let mut out = vec![0; YUY2_LEN];
        nv12_to_yuy2(&nv12, &mut out);
        assert_eq!(out[..4], [16, 90, 200, 128]);
        // The second line shares the chroma.
        assert_eq!(out[W * 2 + 1], 90);
    }
}
