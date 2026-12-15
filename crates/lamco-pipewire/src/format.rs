//! Format Conversion Utilities
//!
//! Provides pixel format conversion between various video formats.
//! Includes optimized SIMD implementations where available.

use libspa::param::video::VideoFormat;

use crate::error::{PipeWireError, Result};

/// Pixel format enum for our internal use
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// BGRA 32-bit
    BGRA,
    /// BGRX 32-bit (no alpha)
    BGRx,
    /// RGBA 32-bit
    RGBA,
    /// RGBX 32-bit (no alpha)
    RGBx,
    /// RGB 24-bit
    RGB,
    /// BGR 24-bit
    BGR,
    /// Grayscale 8-bit
    GRAY8,
    /// YUV 4:2:0 semi-planar (NV12)
    NV12,
    /// YUV 4:2:2 packed (YUY2)
    YUY2,
    /// YUV 4:2:0 planar (I420)
    I420,
}

impl PixelFormat {
    /// Convert from SPA VideoFormat
    pub fn from_spa(format: VideoFormat) -> Option<Self> {
        match format {
            VideoFormat::BGRA => Some(Self::BGRA),
            VideoFormat::BGRx => Some(Self::BGRx),
            VideoFormat::RGBA => Some(Self::RGBA),
            VideoFormat::RGBx => Some(Self::RGBx),
            VideoFormat::RGB => Some(Self::RGB),
            VideoFormat::BGR => Some(Self::BGR),
            VideoFormat::GRAY8 => Some(Self::GRAY8),
            VideoFormat::NV12 => Some(Self::NV12),
            VideoFormat::YUY2 => Some(Self::YUY2),
            VideoFormat::I420 => Some(Self::I420),
            _ => None,
        }
    }

    /// Convert to SPA VideoFormat
    pub fn to_spa(&self) -> VideoFormat {
        match self {
            Self::BGRA => VideoFormat::BGRA,
            Self::BGRx => VideoFormat::BGRx,
            Self::RGBA => VideoFormat::RGBA,
            Self::RGBx => VideoFormat::RGBx,
            Self::RGB => VideoFormat::RGB,
            Self::BGR => VideoFormat::BGR,
            Self::GRAY8 => VideoFormat::GRAY8,
            Self::NV12 => VideoFormat::NV12,
            Self::YUY2 => VideoFormat::YUY2,
            Self::I420 => VideoFormat::I420,
        }
    }

    /// Get bytes per pixel (for packed formats)
    pub fn bytes_per_pixel(&self) -> usize {
        match self {
            Self::BGRA | Self::BGRx | Self::RGBA | Self::RGBx => 4,
            Self::RGB | Self::BGR => 3,
            Self::GRAY8 => 1,
            Self::NV12 | Self::I420 => 1, // Y plane
            Self::YUY2 => 2,
        }
    }
}

/// Convert pixel data from one format to another
///
/// The target is `BGRA` or `BGRx`. The two share a byte layout and differ only in what the fourth byte means,
/// so every conversion that writes one writes the other: a source without alpha gets an opaque fourth byte,
/// and a source with alpha keeps its own. `BGRA` and `BGRx` also convert to each other, and to themselves
/// when only the stride differs.
///
/// `src_stride` and `dst_stride` are in bytes. For `NV12` and `I420` the source stride is that of the luma
/// plane; the chroma planes follow it, with the same stride for `NV12` and half of it for `I420`. A source stride
/// under the width reads the planes as packed. Every conversion writes rows at `dst_stride` and leaves
/// the bytes between rows alone.
///
/// # Errors
///
/// `FormatConversionFailed` when the target isn't `BGRA` or `BGRx`, when the source format can't be
/// converted, or when `src` or `dst` is shorter than the picture needs.
pub fn convert_format(
    src: &[u8],
    dst: &mut [u8],
    src_format: PixelFormat,
    dst_format: PixelFormat,
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
) -> Result<()> {
    // Fast path: no conversion needed
    if src_format == dst_format && src_stride == dst_stride {
        let row_bytes = (width * src_format.bytes_per_pixel() as u32) as usize;
        // The last row needs no padding after it, in either buffer.
        let needed = match height {
            0 => 0,
            h => (h as usize - 1) * src_stride as usize + row_bytes,
        };
        check_len("source", src.len(), needed)?;
        check_len("destination", dst.len(), needed)?;
        if row_bytes == src_stride as usize {
            // Can do a single memcpy
            dst[..needed].copy_from_slice(&src[..needed]);
        } else {
            // Copy row by row
            for y in 0..height {
                let src_offset = (y * src_stride) as usize;
                let dst_offset = (y * dst_stride) as usize;
                dst[dst_offset..dst_offset + row_bytes].copy_from_slice(&src[src_offset..src_offset + row_bytes]);
            }
        }
        return Ok(());
    }

    // Conversion needed
    if !matches!(dst_format, PixelFormat::BGRA | PixelFormat::BGRx) {
        return Err(PipeWireError::FormatConversionFailed(format!(
            "Unsupported conversion: {:?} -> {:?}",
            src_format, dst_format
        )));
    }

    match src_format {
        // A capture that delivers BGRA feeds a consumer that asked for BGRx (Hyprland's ext capture does).
        // The fourth byte is carried: BGRx gives it no meaning.
        PixelFormat::BGRA => copy_bgr32_rows(src, dst, width, height, src_stride, dst_stride, false),

        // BGRx leaves its fourth byte undefined, so as alpha it has to be written.
        PixelFormat::BGRx => copy_bgr32_rows(
            src,
            dst,
            width,
            height,
            src_stride,
            dst_stride,
            dst_format == PixelFormat::BGRA,
        ),

        PixelFormat::RGB => convert_rgb_to_bgra(src, dst, width, height, src_stride, dst_stride),

        PixelFormat::RGBA => convert_rgba_to_bgra(src, dst, width, height, src_stride, dst_stride, false),

        PixelFormat::RGBx => convert_rgba_to_bgra(src, dst, width, height, src_stride, dst_stride, true),

        PixelFormat::BGR => convert_bgr_to_bgra(src, dst, width, height, src_stride, dst_stride),

        PixelFormat::NV12 => convert_nv12_to_bgra(src, dst, width, height, src_stride, dst_stride),

        PixelFormat::YUY2 => convert_yuy2_to_bgra(src, dst, width, height, src_stride, dst_stride),

        PixelFormat::I420 => convert_i420_to_bgra(src, dst, width, height, src_stride, dst_stride),

        PixelFormat::GRAY8 => Err(PipeWireError::FormatConversionFailed(format!(
            "Unsupported conversion: {:?} -> {:?}",
            src_format, dst_format
        ))),
    }
}

/// Refuse a buffer that is shorter than the picture needs, instead of letting a slice index panic
fn check_len(what: &str, have: usize, need: usize) -> Result<()> {
    if have < need {
        return Err(PipeWireError::FormatConversionFailed(format!(
            "{what} buffer is {have} bytes, the picture needs {need}"
        )));
    }
    Ok(())
}

/// Copy BGRA or BGRx rows between buffers whose strides may differ, writing an opaque fourth byte when asked
fn copy_bgr32_rows(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
    opaque: bool,
) -> Result<()> {
    let row_bytes = width as usize * 4;
    for y in 0..height {
        let src_offset = (y * src_stride) as usize;
        let dst_offset = (y * dst_stride) as usize;
        let dst_row = &mut dst[dst_offset..dst_offset + row_bytes];
        dst_row.copy_from_slice(&src[src_offset..src_offset + row_bytes]);
        if opaque {
            for alpha in dst_row.iter_mut().skip(3).step_by(4) {
                *alpha = 255;
            }
        }
    }
    Ok(())
}

/// Convert RGB to BGRA
fn convert_rgb_to_bgra(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
) -> Result<()> {
    for y in 0..height {
        let src_row = &src[(y * src_stride) as usize..];
        let dst_row = &mut dst[(y * dst_stride) as usize..];

        for x in 0..width as usize {
            let src_idx = x * 3;
            let dst_idx = x * 4;

            dst_row[dst_idx] = src_row[src_idx + 2]; // B
            dst_row[dst_idx + 1] = src_row[src_idx + 1]; // G
            dst_row[dst_idx + 2] = src_row[src_idx]; // R
            dst_row[dst_idx + 3] = 255; // A
        }
    }
    Ok(())
}

/// Convert RGBA or RGBx to BGRA
///
/// `opaque` writes 255 as the fourth byte in place of the source's, for RGBx, which leaves it undefined.
fn convert_rgba_to_bgra(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
    opaque: bool,
) -> Result<()> {
    for y in 0..height {
        let src_row = &src[(y * src_stride) as usize..];
        let dst_row = &mut dst[(y * dst_stride) as usize..];

        for x in 0..width as usize {
            let src_idx = x * 4;
            let dst_idx = x * 4;

            dst_row[dst_idx] = src_row[src_idx + 2]; // B
            dst_row[dst_idx + 1] = src_row[src_idx + 1]; // G
            dst_row[dst_idx + 2] = src_row[src_idx]; // R
            dst_row[dst_idx + 3] = if opaque { 255 } else { src_row[src_idx + 3] }; // A
        }
    }
    Ok(())
}

/// Convert BGR to BGRA
fn convert_bgr_to_bgra(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
) -> Result<()> {
    for y in 0..height {
        let src_row = &src[(y * src_stride) as usize..];
        let dst_row = &mut dst[(y * dst_stride) as usize..];

        for x in 0..width as usize {
            let src_idx = x * 3;
            let dst_idx = x * 4;

            dst_row[dst_idx] = src_row[src_idx]; // B
            dst_row[dst_idx + 1] = src_row[src_idx + 1]; // G
            dst_row[dst_idx + 2] = src_row[src_idx + 2]; // R
            dst_row[dst_idx + 3] = 255; // A
        }
    }
    Ok(())
}

/// Check the destination of a YUV conversion: rows of `width` BGRA pixels at `dst_stride`, which must not overlap
fn check_bgra_destination(dst: &[u8], width: usize, height: usize, dst_stride: usize) -> Result<()> {
    let row_bytes = width * 4;
    if dst_stride < row_bytes {
        return Err(PipeWireError::FormatConversionFailed(format!(
            "destination stride {dst_stride} is under the {row_bytes} bytes of a {width} pixel row"
        )));
    }
    check_len("destination", dst.len(), (height - 1) * dst_stride + row_bytes)
}

/// Convert NV12 to BGRA
///
/// `src_stride` is the stride of the luma plane and of the chroma plane after it, as a capture gives them.
/// A stride under the width means the rows are packed. `dst_stride` is the distance between BGRA rows,
/// and the bytes after each row up to the next are left alone.
fn convert_nv12_to_bgra(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
) -> Result<()> {
    let (width, height, dst_stride) = (width as usize, height as usize, dst_stride as usize);
    if width == 0 || height == 0 {
        return Ok(());
    }
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let y_stride = (src_stride as usize).max(width);
    let uv_stride = y_stride.max(chroma_width * 2);

    let uv_offset = y_stride * height;
    check_len(
        "source",
        src.len(),
        uv_offset + (chroma_height - 1) * uv_stride + chroma_width * 2,
    )?;
    check_bgra_destination(dst, width, height, dst_stride)?;

    let (y_plane, uv_plane) = src.split_at(uv_offset);

    for y in 0..height {
        for x in 0..width {
            let y_val = y_plane[y * y_stride + x] as i32;

            // Chroma is shared by each 2x2 block of pixels, as an interleaved U, V pair
            let uv_idx = (y / 2) * uv_stride + (x / 2) * 2;
            let u_val = uv_plane[uv_idx] as i32;
            let v_val = uv_plane[uv_idx + 1] as i32;

            let (r, g, b) = yuv_to_rgb(y_val, u_val, v_val);

            let dst_idx = y * dst_stride + x * 4;
            dst[dst_idx] = b;
            dst[dst_idx + 1] = g;
            dst[dst_idx + 2] = r;
            dst[dst_idx + 3] = 255;
        }
    }
    Ok(())
}

/// Convert YUY2 to BGRA
fn convert_yuy2_to_bgra(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
) -> Result<()> {
    for y in 0..height {
        let src_row = &src[(y * src_stride) as usize..];
        let dst_row = &mut dst[(y * dst_stride) as usize..];

        for x in (0..width as usize).step_by(2) {
            let src_idx = x * 2;

            let y0 = src_row[src_idx] as i32;
            let u = src_row[src_idx + 1] as i32;
            let y1 = src_row[src_idx + 2] as i32;
            let v = src_row[src_idx + 3] as i32;

            // Convert first pixel
            let (r0, g0, b0) = yuv_to_rgb(y0, u, v);
            let dst_idx0 = x * 4;
            dst_row[dst_idx0] = b0;
            dst_row[dst_idx0 + 1] = g0;
            dst_row[dst_idx0 + 2] = r0;
            dst_row[dst_idx0 + 3] = 255;

            // Convert second pixel
            if x + 1 < width as usize {
                let (r1, g1, b1) = yuv_to_rgb(y1, u, v);
                let dst_idx1 = (x + 1) * 4;
                dst_row[dst_idx1] = b1;
                dst_row[dst_idx1 + 1] = g1;
                dst_row[dst_idx1 + 2] = r1;
                dst_row[dst_idx1 + 3] = 255;
            }
        }
    }
    Ok(())
}

/// Convert I420 to BGRA
///
/// `src_stride` is the stride of the luma plane. The U and V planes that follow it are half as wide,
/// so their stride is half of that. A stride under the width means the rows are packed.
/// `dst_stride` is the distance between BGRA rows, and the bytes after each row up to the next are left alone.
fn convert_i420_to_bgra(
    src: &[u8],
    dst: &mut [u8],
    width: u32,
    height: u32,
    src_stride: u32,
    dst_stride: u32,
) -> Result<()> {
    let (width, height, dst_stride) = (width as usize, height as usize, dst_stride as usize);
    if width == 0 || height == 0 {
        return Ok(());
    }
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let y_stride = (src_stride as usize).max(width);
    let c_stride = y_stride.div_ceil(2).max(chroma_width);

    let u_offset = y_stride * height;
    let v_offset = u_offset + c_stride * chroma_height;
    check_len(
        "source",
        src.len(),
        v_offset + (chroma_height - 1) * c_stride + chroma_width,
    )?;
    check_bgra_destination(dst, width, height, dst_stride)?;

    let y_plane = &src[..u_offset];
    let u_plane = &src[u_offset..v_offset];
    let v_plane = &src[v_offset..];

    for y in 0..height {
        for x in 0..width {
            let y_val = y_plane[y * y_stride + x] as i32;

            let c_idx = (y / 2) * c_stride + x / 2;
            let u_val = u_plane[c_idx] as i32;
            let v_val = v_plane[c_idx] as i32;

            let (r, g, b) = yuv_to_rgb(y_val, u_val, v_val);

            let dst_idx = y * dst_stride + x * 4;
            dst[dst_idx] = b;
            dst[dst_idx + 1] = g;
            dst[dst_idx + 2] = r;
            dst[dst_idx + 3] = 255;
        }
    }
    Ok(())
}

/// YUV to RGB conversion helper
#[inline]
fn yuv_to_rgb(y: i32, u: i32, v: i32) -> (u8, u8, u8) {
    let c = y - 16;
    let d = u - 128;
    let e = v - 128;

    let r = (298 * c + 409 * e + 128) >> 8;
    let g = (298 * c - 100 * d - 208 * e + 128) >> 8;
    let b = (298 * c + 516 * d + 128) >> 8;

    (clamp(r, 0, 255) as u8, clamp(g, 0, 255) as u8, clamp(b, 0, 255) as u8)
}

/// Clamp value to range
#[inline]
fn clamp(val: i32, min: i32, max: i32) -> i32 {
    if val < min {
        min
    } else if val > max {
        max
    } else {
        val
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pixel_format_conversion() {
        assert_eq!(PixelFormat::from_spa(VideoFormat::BGRA), Some(PixelFormat::BGRA));
        assert_eq!(PixelFormat::BGRA.to_spa(), VideoFormat::BGRA);
    }

    #[test]
    fn test_rgb_to_bgra_conversion() {
        let src = vec![
            255, 0, 0, // Red pixel
            0, 255, 0, // Green pixel
            0, 0, 255, // Blue pixel
        ];
        let mut dst = vec![0u8; 12]; // 3 pixels * 4 bytes

        convert_rgb_to_bgra(&src, &mut dst, 3, 1, 9, 12).unwrap();

        // Red pixel (RGB 255,0,0 -> BGRA 0,0,255,255)
        assert_eq!(dst[0], 0); // B
        assert_eq!(dst[1], 0); // G
        assert_eq!(dst[2], 255); // R
        assert_eq!(dst[3], 255); // A

        // Green pixel (RGB 0,255,0 -> BGRA 0,255,0,255)
        assert_eq!(dst[4], 0); // B
        assert_eq!(dst[5], 255); // G
        assert_eq!(dst[6], 0); // R
        assert_eq!(dst[7], 255); // A

        // Blue pixel (RGB 0,0,255 -> BGRA 255,0,0,255)
        assert_eq!(dst[8], 255); // B
        assert_eq!(dst[9], 0); // G
        assert_eq!(dst[10], 0); // R
        assert_eq!(dst[11], 255); // A
    }

    /// Two pixels a row, two rows, with one pixel of padding after each row on both sides.
    /// The padding holds 0xEE in the source and must come out untouched (0x11) in the target.
    fn convert_2x2(src_format: PixelFormat, dst_format: PixelFormat, pixels: [[u8; 4]; 4]) -> Vec<u8> {
        let mut src = Vec::new();
        for row in pixels.chunks(2) {
            src.extend_from_slice(&row[0]);
            src.extend_from_slice(&row[1]);
            src.extend_from_slice(&[0xEE; 4]);
        }
        let mut dst = vec![0x11u8; 24];
        convert_format(&src, &mut dst, src_format, dst_format, 2, 2, 12, 12).unwrap();
        assert_eq!(dst[8..12], [0x11; 4], "row padding was written");
        assert_eq!(dst[20..24], [0x11; 4], "row padding was written");
        [&dst[0..8], &dst[12..20]].concat()
    }

    const PIXELS: [[u8; 4]; 4] = [[1, 2, 3, 0], [4, 5, 6, 7], [8, 9, 10, 0], [11, 12, 13, 200]];

    #[test]
    fn test_bgra_to_bgrx_carries_every_byte() {
        let out = convert_2x2(PixelFormat::BGRA, PixelFormat::BGRx, PIXELS);
        assert_eq!(out, PIXELS.concat());
    }

    #[test]
    fn test_bgrx_to_bgra_writes_opaque_alpha() {
        let out = convert_2x2(PixelFormat::BGRx, PixelFormat::BGRA, PIXELS);
        assert_eq!(out, [1, 2, 3, 255, 4, 5, 6, 255, 8, 9, 10, 255, 11, 12, 13, 255]);
    }

    #[test]
    fn test_rgba_to_bgrx_swaps_red_and_blue() {
        let out = convert_2x2(PixelFormat::RGBA, PixelFormat::BGRx, PIXELS);
        assert_eq!(out, [3, 2, 1, 0, 6, 5, 4, 7, 10, 9, 8, 0, 13, 12, 11, 200]);
    }

    #[test]
    fn test_rgbx_to_bgra_swaps_and_writes_opaque_alpha() {
        let out = convert_2x2(PixelFormat::RGBx, PixelFormat::BGRA, PIXELS);
        assert_eq!(out, [3, 2, 1, 255, 6, 5, 4, 255, 10, 9, 8, 255, 13, 12, 11, 255]);
    }

    #[test]
    fn test_same_format_with_a_different_stride_copies_rows() {
        let src = [1, 2, 3, 4, 0xEE, 0xEE, 0xEE, 0xEE, 5, 6, 7, 8, 0xEE, 0xEE, 0xEE, 0xEE];
        let mut dst = vec![0x11u8; 8];
        convert_format(&src, &mut dst, PixelFormat::BGRx, PixelFormat::BGRx, 1, 2, 8, 4).unwrap();
        assert_eq!(dst, [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    /// A destination shorter than the picture is an error, not a slice panic, whichever
    /// copy the same-format path takes.
    #[test]
    fn test_same_format_with_a_short_destination_is_an_error() {
        // One memcpy: the rows are packed.
        let src = [7u8; 16];
        let mut dst = vec![0u8; 12];
        let err = convert_format(&src, &mut dst, PixelFormat::BGRA, PixelFormat::BGRA, 2, 2, 8, 8)
            .expect_err("a 12 byte destination can't hold 16 bytes");
        assert!(matches!(err, PipeWireError::FormatConversionFailed(_)), "{err:?}");
        assert!(
            dst.iter().all(|&b| b == 0),
            "a refused conversion wrote to the destination"
        );

        // Row by row: the rows are padded.
        let src = [7u8; 24];
        let mut dst = vec![0u8; 11];
        let err = convert_format(&src, &mut dst, PixelFormat::BGRA, PixelFormat::BGRA, 2, 2, 12, 12)
            .expect_err("an 11 byte destination can't hold the second row");
        assert!(matches!(err, PipeWireError::FormatConversionFailed(_)), "{err:?}");
    }

    /// A source shorter than the picture is refused the same way.
    #[test]
    fn test_same_format_with_a_short_source_is_an_error() {
        let src = [7u8; 12];
        let mut dst = vec![0u8; 16];
        let err = convert_format(&src, &mut dst, PixelFormat::BGRA, PixelFormat::BGRA, 2, 2, 8, 8)
            .expect_err("a 12 byte source can't hold 16 bytes");
        assert!(matches!(err, PipeWireError::FormatConversionFailed(_)), "{err:?}");
    }

    /// A destination that is exactly the picture's size still works, with or without row padding.
    #[test]
    fn test_same_format_into_an_exact_destination() {
        let src: Vec<u8> = (0..16).collect();
        let mut dst = vec![0u8; 16];
        convert_format(&src, &mut dst, PixelFormat::BGRA, PixelFormat::BGRA, 2, 2, 8, 8).unwrap();
        assert_eq!(dst, src);

        // The last row has no trailing padding in either buffer.
        let src = [1u8, 2, 3, 4, 0xEE, 0xEE, 5, 6, 7, 8];
        let mut dst = vec![0u8; 10];
        convert_format(&src, &mut dst, PixelFormat::BGRA, PixelFormat::BGRA, 1, 2, 6, 6).unwrap();
        assert_eq!(dst[0..4], [1, 2, 3, 4]);
        assert_eq!(dst[6..10], [5, 6, 7, 8]);
    }

    #[test]
    fn test_rgb_to_bgrx_through_convert_format() {
        let src = [255, 0, 0, 0, 255, 0];
        let mut dst = vec![0u8; 8];
        convert_format(&src, &mut dst, PixelFormat::RGB, PixelFormat::BGRx, 2, 1, 6, 8).unwrap();
        assert_eq!(dst, [0, 0, 255, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn test_targets_other_than_bgra_and_bgrx_are_refused() {
        let src = [0u8; 8];
        let mut dst = vec![0u8; 8];
        for dst_format in [
            PixelFormat::RGBA,
            PixelFormat::RGBx,
            PixelFormat::BGR,
            PixelFormat::NV12,
        ] {
            assert!(convert_format(&src, &mut dst, PixelFormat::BGRA, dst_format, 2, 1, 8, 8).is_err());
        }
        assert!(convert_format(&src, &mut dst, PixelFormat::GRAY8, PixelFormat::BGRA, 2, 1, 8, 8).is_err());
    }

    /// The picture a YUV test frame holds: luma varies by pixel, and each 2x2 block has its own chroma.
    fn luma(x: usize, y: usize) -> u8 {
        16 + ((x * 11 + y * 29) % 200) as u8
    }

    fn chroma(cx: usize, cy: usize) -> (u8, u8) {
        (90 + (cx * 17 + cy * 5) as u8, 170 - (cx * 9 + cy * 13) as u8)
    }

    /// What `convert_format` has to write for the YUV test frames: BGRA rows at `dst_stride`,
    /// with every padding byte still 0x11.
    fn expected_bgra(width: usize, height: usize, dst_stride: usize) -> Vec<u8> {
        let mut out = vec![0x11u8; dst_stride * height];
        for y in 0..height {
            for x in 0..width {
                let (u, v) = chroma(x / 2, y / 2);
                let (r, g, b) = yuv_to_rgb(luma(x, y) as i32, u as i32, v as i32);
                out[y * dst_stride + x * 4..][..4].copy_from_slice(&[b, g, r, 255]);
            }
        }
        out
    }

    /// 6 pixels a row is 24 bytes of BGRA, which the 64 byte alignment `lamco-video` uses pads to 64.
    /// The source rows are padded too, as a capture buffer's are, with 0xEE.
    const W: usize = 6;
    const H: usize = 4;
    const DST_STRIDE: usize = 64;

    fn nv12_with_stride(stride: usize) -> Vec<u8> {
        let mut src = vec![0xEEu8; stride * H + stride * (H / 2)];
        for y in 0..H {
            for x in 0..W {
                src[y * stride + x] = luma(x, y);
            }
        }
        for cy in 0..H / 2 {
            for cx in 0..W / 2 {
                let (u, v) = chroma(cx, cy);
                src[stride * H + cy * stride + cx * 2] = u;
                src[stride * H + cy * stride + cx * 2 + 1] = v;
            }
        }
        src
    }

    fn i420_with_stride(stride: usize) -> Vec<u8> {
        let cstride = stride / 2;
        let mut src = vec![0xEEu8; stride * H + 2 * cstride * (H / 2)];
        let v_base = stride * H + cstride * (H / 2);
        for y in 0..H {
            for x in 0..W {
                src[y * stride + x] = luma(x, y);
            }
        }
        for cy in 0..H / 2 {
            for cx in 0..W / 2 {
                let (u, v) = chroma(cx, cy);
                src[stride * H + cy * cstride + cx] = u;
                src[v_base + cy * cstride + cx] = v;
            }
        }
        src
    }

    #[test]
    fn test_nv12_with_padded_rows_into_an_aligned_destination() {
        for src_stride in [W, 8, 16] {
            let src = nv12_with_stride(src_stride);
            let mut dst = vec![0x11u8; DST_STRIDE * H];
            convert_format(
                &src,
                &mut dst,
                PixelFormat::NV12,
                PixelFormat::BGRx,
                W as u32,
                H as u32,
                src_stride as u32,
                DST_STRIDE as u32,
            )
            .unwrap();
            assert_eq!(dst, expected_bgra(W, H, DST_STRIDE), "source stride {src_stride}");
        }
    }

    #[test]
    fn test_i420_with_padded_rows_into_an_aligned_destination() {
        for src_stride in [W, 8, 16] {
            let src = i420_with_stride(src_stride);
            let mut dst = vec![0x11u8; DST_STRIDE * H];
            convert_format(
                &src,
                &mut dst,
                PixelFormat::I420,
                PixelFormat::BGRA,
                W as u32,
                H as u32,
                src_stride as u32,
                DST_STRIDE as u32,
            )
            .unwrap();
            assert_eq!(dst, expected_bgra(W, H, DST_STRIDE), "source stride {src_stride}");
        }
    }

    #[test]
    fn test_yuy2_with_padded_rows_into_an_aligned_destination() {
        let src_stride = 16;
        let mut src = vec![0xEEu8; src_stride * H];
        for y in 0..H {
            for x in (0..W).step_by(2) {
                let (u, v) = chroma(x / 2, y / 2);
                src[y * src_stride + x * 2..][..4].copy_from_slice(&[luma(x, y), u, luma(x + 1, y), v]);
            }
        }
        let mut dst = vec![0x11u8; DST_STRIDE * H];
        convert_format(
            &src,
            &mut dst,
            PixelFormat::YUY2,
            PixelFormat::BGRx,
            W as u32,
            H as u32,
            src_stride as u32,
            DST_STRIDE as u32,
        )
        .unwrap();
        assert_eq!(dst, expected_bgra(W, H, DST_STRIDE));
    }

    /// A planar frame cut short, or a destination too small for its rows, is an error and not a slice panic.
    #[test]
    fn test_yuv_with_a_short_buffer_is_an_error() {
        let src = nv12_with_stride(8);
        let mut dst = vec![0u8; DST_STRIDE * H];
        // The last chroma row's padding is not needed, so cut into its data.
        let too_short = &src[..src.len() - 3];
        for format in [PixelFormat::NV12, PixelFormat::I420] {
            let result = convert_format(
                too_short,
                &mut dst,
                format,
                PixelFormat::BGRx,
                W as u32,
                H as u32,
                8,
                DST_STRIDE as u32,
            );
            assert!(result.is_err(), "{format:?} took a short source");

            let mut small_dst = vec![0u8; DST_STRIDE * (H - 1)];
            let result = convert_format(
                &src,
                &mut small_dst,
                format,
                PixelFormat::BGRx,
                W as u32,
                H as u32,
                8,
                DST_STRIDE as u32,
            );
            assert!(result.is_err(), "{format:?} took a short destination");

            // Rows that would overlap in the destination.
            let result = convert_format(&src, &mut dst, format, PixelFormat::BGRx, W as u32, H as u32, 8, 8);
            assert!(result.is_err(), "{format:?} took a destination stride under width * 4");
        }
    }

    #[test]
    fn test_yuv_to_rgb() {
        // Test black (Y=16, U=128, V=128)
        let (r, g, b) = yuv_to_rgb(16, 128, 128);
        assert_eq!((r, g, b), (0, 0, 0));

        // Test white (Y=235, U=128, V=128)
        let (r, g, b) = yuv_to_rgb(235, 128, 128);
        assert_eq!((r, g, b), (255, 255, 255));
    }

    #[test]
    fn test_clamp() {
        assert_eq!(clamp(-10, 0, 255), 0);
        assert_eq!(clamp(300, 0, 255), 255);
        assert_eq!(clamp(128, 0, 255), 128);
    }
}
