//! Decoded pictures as RGBA and PNG: a video frame's YCbCr planes (ITU-R BT.601, BT.709 and BT.2020 matrices, in
//! limited or full range) or a picture's RGBA, scaled to fit a thumbnail, and the PNG the thumbnail cache keeps
//! (PNG, W3C 2003: IHDR, one zlib IDAT, IEND).

use std::io::Write;

/// How a frame lays out its samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Layout {
    /// 8-bit luma, then interleaved Cb and Cr at half size.
    Nv12,
    /// As NV12 with little-endian 16-bit samples holding 10 bits at the top.
    P010,
    /// 8-bit luma, then Cb and Cr planes at half size.
    I420,
    Rgba,
    Bgra,
}

/// One frame's samples, `stride` bytes per luma or RGBA row.
pub struct Frame<'a> {
    pub layout: Layout,
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

/// The YCbCr to RGB rows of a matrix with its red and blue weights `(kr, kb)`, in full or limited range.
pub fn matrix((kr, kb): (f32, f32), full: bool) -> [[f32; 4]; 3] {
    let (luma, chroma, black) = match full {
        true => (1.0, 1.0, 0.0),
        false => (255.0 / 219.0, 255.0 / 224.0, 16.0 / 255.0),
    };
    let kg = 1.0 - kr - kb;
    [
        (0.0, 2.0 * (1.0 - kr)),
        (-2.0 * kb * (1.0 - kb) / kg, -2.0 * kr * (1.0 - kr) / kg),
        (2.0 * (1.0 - kb), 0.0),
    ]
    .map(|(cb, cr)| {
        let (cb, cr) = (cb * chroma, cr * chroma);
        [luma, cb, cr, -luma * black - (cb + cr) * 128.0 / 255.0]
    })
}

/// `(width, height)` fitted in `side` pixels, proportions kept, never enlarged; a `side` of 0 keeps it.
pub fn fit((width, height): (u32, u32), side: u32) -> (u32, u32) {
    let longer = width.max(height).max(1);
    if side == 0 || longer <= side {
        return (width.max(1), height.max(1));
    }
    let scale = |length: u32| {
        ((u64::from(length) * u64::from(side)).div_ceil(u64::from(longer)) as u32).max(1)
    };
    (scale(width), scale(height))
}

/// `frame` as RGBA `size` pixels big, each pixel the frame's nearest sample; None when its data is short.
pub fn rgba(frame: &Frame, matrix: &[[f32; 4]; 3], (width, height): (u32, u32)) -> Option<Vec<u8>> {
    let (w, h, stride) = (
        frame.width as usize,
        frame.height as usize,
        frame.stride as usize,
    );
    let rows = match frame.layout {
        Layout::Rgba | Layout::Bgra => h,
        _ => h + h.div_ceil(2),
    };
    let row_bytes = match frame.layout {
        Layout::Nv12 | Layout::I420 => w,
        Layout::P010 => w * 2,
        Layout::Rgba | Layout::Bgra => w * 4,
    };
    if w == 0 || h == 0 || stride < row_bytes || frame.data.len() < stride * (rows - 1) + row_bytes
    {
        return None;
    }
    // A decoder's plane may end short of its last stride: a sample past it reads 0, never panics.
    let at = |index: usize| frame.data.get(index).copied().unwrap_or(0);
    let sample = |index: usize| match frame.layout {
        Layout::P010 => at(index + 1),
        _ => at(index),
    };
    let mut out = Vec::with_capacity(width as usize * height as usize * 4);
    for row in 0..height as usize {
        let y = row * h / height as usize;
        for column in 0..width as usize {
            let x = column * w / width as usize;
            let pixel = match frame.layout {
                Layout::Rgba | Layout::Bgra => {
                    let start = y * stride + x * 4;
                    let [r, g, b] = [start, start + 1, start + 2].map(at);
                    match frame.layout {
                        Layout::Rgba => [r, g, b],
                        _ => [b, g, r],
                    }
                }
                layout => {
                    let (luma, cb, cr) = match layout {
                        Layout::Nv12 => {
                            (y * stride + x, h * stride + y / 2 * stride + x / 2 * 2, 1)
                        }
                        Layout::P010 => (
                            y * stride + x * 2,
                            h * stride + y / 2 * stride + x / 2 * 4,
                            2,
                        ),
                        _ => {
                            let half = stride / 2;
                            let u = h * stride + y / 2 * half + x / 2;
                            (y * stride + x, u, h.div_ceil(2) * half)
                        }
                    };
                    let yuv =
                        [sample(luma), sample(cb), sample(cb + cr)].map(|v| f32::from(v) / 255.0);
                    matrix.map(|weights| {
                        let value = weights[0] * yuv[0]
                            + weights[1] * yuv[1]
                            + weights[2] * yuv[2]
                            + weights[3];
                        (value.clamp(0.0, 1.0) * 255.0).round() as u8
                    })
                }
            };
            out.extend(pixel);
            out.push(255);
        }
    }
    Some(out)
}

/// An RGBA picture as an 8-bit truecolour-with-alpha PNG.
pub fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut rows = Vec::with_capacity(rgba.len() + height as usize);
    for row in rgba.chunks(width as usize * 4) {
        rows.push(0);
        rows.extend_from_slice(row);
    }
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    let _ = packed.write_all(&rows);
    let idat = packed.finish().unwrap_or_default();
    let mut header = Vec::with_capacity(13);
    header.extend(width.to_be_bytes());
    header.extend(height.to_be_bytes());
    header.extend([8, 6, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [
        (&b"IHDR"[..], &header[..]),
        (b"IDAT", &idat),
        (b"IEND", &[]),
    ] {
        png.extend((data.len() as u32).to_be_bytes());
        let start = png.len();
        png.extend_from_slice(kind);
        png.extend_from_slice(data);
        let crc = crc32fast::hash(&png[start..]);
        png.extend(crc.to_be_bytes());
    }
    png
}

#[cfg(test)]
mod tests {
    use super::*;

    const BT709: (f32, f32) = (0.2126, 0.0722);

    #[test]
    fn a_frame_fits_its_thumbnail_and_is_never_enlarged() {
        assert_eq!(fit((1920, 1080), 256), (256, 144));
        assert_eq!(fit((1080, 1920), 256), (144, 256));
        assert_eq!(fit((100, 50), 256), (100, 50));
        assert_eq!(fit((4032, 3024), 0), (4032, 3024));
    }

    #[test]
    fn limited_range_white_and_black_turn_to_rgb_white_and_black() {
        // 2×2 NV12: luma 235 (white) on the top row and 16 (black) below, neutral chroma.
        let data = [235, 235, 16, 16, 128, 128];
        let frame = Frame {
            layout: Layout::Nv12,
            data: &data,
            width: 2,
            height: 2,
            stride: 2,
        };
        let rgba = rgba(&frame, &matrix(BT709, false), (2, 2)).unwrap();
        assert_eq!(&rgba[..4], &[255, 255, 255, 255]);
        assert_eq!(&rgba[8..12], &[0, 0, 0, 255]);
        let p010: Vec<u8> = data.iter().flat_map(|&v| [0, v]).collect();
        let frame = Frame {
            layout: Layout::P010,
            data: &p010,
            width: 2,
            height: 2,
            stride: 4,
        };
        assert_eq!(
            super::rgba(&frame, &matrix(BT709, false), (1, 1)).unwrap(),
            [255, 255, 255, 255]
        );
        let short = Frame {
            layout: Layout::Nv12,
            data: &data[..4],
            width: 2,
            height: 2,
            stride: 2,
        };
        assert!(super::rgba(&short, &matrix(BT709, false), (2, 2)).is_none());
    }

    #[test]
    fn bgra_swaps_to_rgba() {
        let frame = Frame {
            layout: Layout::Bgra,
            data: &[1, 2, 3, 9],
            width: 1,
            height: 1,
            stride: 4,
        };
        assert_eq!(
            rgba(&frame, &matrix(BT709, true), (1, 1)).unwrap(),
            [3, 2, 1, 255]
        );
    }

    #[test]
    fn a_png_carries_its_size_and_checksummed_chunks() {
        let png = png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]);
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x02\0\0\0\x01\x08\x06"));
        assert!(png.ends_with(b"IEND\xaeB`\x82"));
    }
}
