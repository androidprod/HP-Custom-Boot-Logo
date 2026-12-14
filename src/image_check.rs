use crate::error::LogoError;
use crate::protocol::MAX_LOGO_SIZE;

/// Maximum recommended boot logo width documented by HP / upstream README.
pub const MAX_LOGO_WIDTH: u32 = 1024;

/// Maximum recommended boot logo height documented by HP / upstream README.
pub const MAX_LOGO_HEIGHT: u32 = 768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Jpeg,
    Bmp,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageInfo {
    pub format: ImageFormat,
    pub size_bytes: usize,
    pub dimensions: Option<(u32, u32)>,
}

/// Inspects raw logo bytes for size, format (JPEG / BMP), and pixel dimensions.
pub fn inspect_image(data: &[u8]) -> ImageInfo {
    if let Some(dims) = parse_jpeg_dimensions(data) {
        return ImageInfo {
            format: ImageFormat::Jpeg,
            size_bytes: data.len(),
            dimensions: Some(dims),
        };
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        return ImageInfo {
            format: ImageFormat::Jpeg,
            size_bytes: data.len(),
            dimensions: None,
        };
    }
    if let Some(dims) = parse_bmp_dimensions(data) {
        return ImageInfo {
            format: ImageFormat::Bmp,
            size_bytes: data.len(),
            dimensions: Some(dims),
        };
    }
    ImageInfo {
        format: ImageFormat::Unknown,
        size_bytes: data.len(),
        dimensions: None,
    }
}

/// Validates that the logo meets the hard 32 KiB firmware limit and (unless `force` is true)
/// is a valid JPEG/BMP within 1024x768.
pub fn validate_logo_image(data: &[u8], force: bool) -> Result<ImageInfo, LogoError> {
    if data.is_empty() {
        return Err(LogoError::EmptyLogo);
    }
    if data.len() > MAX_LOGO_SIZE {
        return Err(LogoError::FileTooLarge {
            size: data.len(),
            max: MAX_LOGO_SIZE,
        });
    }

    let info = inspect_image(data);
    if !force {
        if info.format == ImageFormat::Unknown {
            return Err(LogoError::ImageValidation(
                "file is neither a recognized JPEG nor BMP image".to_string(),
            ));
        }
        if let Some((w, h)) = info.dimensions {
            if w == 0 || h == 0 || w > MAX_LOGO_WIDTH || h > MAX_LOGO_HEIGHT {
                return Err(LogoError::ImageValidation(format!(
                    "image dimensions {w}x{h} exceed maximum {MAX_LOGO_WIDTH}x{MAX_LOGO_HEIGHT}"
                )));
            }
        }
    }
    Ok(info)
}

/// Lightweight JPEG SOF marker parser to extract `(width, height)`.
fn parse_jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 1 < data.len() {
        if data[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < data.len() && data[i] == 0xFF {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;

        // Standalone markers without length
        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > data.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([data[i], data[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > data.len() {
            break;
        }
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && seg_len >= 7 {
            let height = u16::from_be_bytes([data[i + 3], data[i + 4]]) as u32;
            let width = u16::from_be_bytes([data[i + 5], data[i + 6]]) as u32;
            return Some((width, height));
        }
        if marker == 0xDA {
            // Start of Scan: image data follows, no more SOF markers
            break;
        }
        i += seg_len;
    }
    None
}

/// Lightweight BMP header parser to extract `(width, height)`.
fn parse_bmp_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 26 || &data[0..2] != b"BM" {
        return None;
    }
    let width = i32::from_le_bytes([data[18], data[19], data[20], data[21]]);
    let height = i32::from_le_bytes([data[22], data[23], data[24], data[25]]);
    if width <= 0 || height == 0 {
        return None;
    }
    Some((width as u32, height.unsigned_abs()))
}
