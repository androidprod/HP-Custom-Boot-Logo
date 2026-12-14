use crate::image_check::{inspect_image, ImageFormat, MAX_LOGO_HEIGHT, MAX_LOGO_WIDTH};
use crate::protocol::MAX_LOGO_SIZE;

/// Minimum image byte size to filter out random false-positive magic bytes in firmware ROMs.
const MIN_IMAGE_BYTES: usize = 256;

/// Maximum embedded image byte size to extract from a firmware ROM.
const MAX_EXTRACT_IMAGE_BYTES: usize = 2 * 1024 * 1024;

/// An image candidate carved from a BIOS / SPI flash ROM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedLogo {
    pub offset: usize,
    pub format: ImageFormat,
    pub dimensions: (u32, u32),
    pub bytes: Vec<u8>,
    /// True if the image fits HP's enterprise custom logo constraints (<= 32 KiB and <= 1024x768).
    pub fits_custom_logo_slot: bool,
}

impl ExtractedLogo {
    pub fn extension(&self) -> &'static str {
        match self.format {
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Bmp => "bmp",
            ImageFormat::Unknown => "bin",
        }
    }
}

/// Scans a raw BIOS ROM buffer for valid embedded JPEG and BMP images.
pub fn extract_embedded_logos(rom: &[u8]) -> Vec<ExtractedLogo> {
    let mut found = Vec::new();
    let mut i = 0;

    while i + 4 < rom.len() {
        // 1. JPEG candidate: FF D8 FF <marker>
        if rom[i] == 0xFF && rom[i + 1] == 0xD8 && rom[i + 2] == 0xFF {
            if let Some((len, dims)) = parse_complete_jpeg(&rom[i..]) {
                let bytes = rom[i..i + len].to_vec();
                let fits = len <= MAX_LOGO_SIZE
                    && dims.0 <= MAX_LOGO_WIDTH
                    && dims.1 <= MAX_LOGO_HEIGHT;
                found.push(ExtractedLogo {
                    offset: i,
                    format: ImageFormat::Jpeg,
                    dimensions: dims,
                    bytes,
                    fits_custom_logo_slot: fits,
                });
                i += len;
                continue;
            }
        }

        // 2. BMP candidate: 'B' 'M' + valid header + valid bfSize
        if rom[i] == b'B' && rom[i + 1] == b'M' {
            if let Some((len, dims)) = parse_complete_bmp(&rom[i..]) {
                let bytes = rom[i..i + len].to_vec();
                let fits = len <= MAX_LOGO_SIZE
                    && dims.0 <= MAX_LOGO_WIDTH
                    && dims.1 <= MAX_LOGO_HEIGHT;
                found.push(ExtractedLogo {
                    offset: i,
                    format: ImageFormat::Bmp,
                    dimensions: dims,
                    bytes,
                    fits_custom_logo_slot: fits,
                });
                i += len;
                continue;
            }
        }

        i += 1;
    }

    found
}

/// Walks JPEG segments from SOI (`FF D8`) through SOS (`FF DA`) to EOI (`FF D9`).
fn parse_complete_jpeg(slice: &[u8]) -> Option<(usize, (u32, u32))> {
    if slice.len() < MIN_IMAGE_BYTES || slice[0] != 0xFF || slice[1] != 0xD8 || slice[2] != 0xFF {
        return None;
    }
    // Third byte after FF D8 FF must be a plausible JPEG marker (APP0..APP15, DQT, DHT, SOF0..2, COM)
    if !matches!(slice[3], 0xC0..=0xC4 | 0xDB | 0xDD | 0xE0..=0xEF | 0xFE) {
        return None;
    }

    let limit = slice.len().min(MAX_EXTRACT_IMAGE_BYTES);
    let mut i = 2;
    let mut saw_sos = false;

    while i + 1 < limit {
        if slice[i] != 0xFF {
            return None;
        }
        while i < limit && slice[i] == 0xFF {
            i += 1;
        }
        if i >= limit {
            return None;
        }
        let marker = slice[i];
        i += 1;

        if marker == 0xD9 {
            return None;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if i + 2 > limit {
            return None;
        }
        let seg_len = u16::from_be_bytes([slice[i], slice[i + 1]]) as usize;
        if seg_len < 2 || i + seg_len > limit {
            return None;
        }
        i += seg_len;
        if marker == 0xDA {
            saw_sos = true;
            break;
        }
    }

    if !saw_sos {
        return None;
    }

    // Scan entropy-coded data until EOI (FF D9), skipping stuffed FF 00 and restart markers FF D0..D7
    while i + 1 < limit {
        if slice[i] == 0xFF {
            let next = slice[i + 1];
            if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                i += 2;
                continue;
            }
            if next == 0xFF {
                i += 1;
                continue;
            }
            if next == 0xD9 {
                let total_len = i + 2;
                if total_len < MIN_IMAGE_BYTES {
                    return None;
                }
                let info = inspect_image(&slice[..total_len]);
                let dims = info.dimensions?;
                if is_sane_dimensions(dims) {
                    return Some((total_len, dims));
                }
                return None;
            }
        }
        i += 1;
    }
    None
}

/// Validates a BMP file header + DIB header and returns `(file_size, (width, height))`.
fn parse_complete_bmp(slice: &[u8]) -> Option<(usize, (u32, u32))> {
    if slice.len() < 54 || &slice[0..2] != b"BM" {
        return None;
    }
    let bf_size = u32::from_le_bytes([slice[2], slice[3], slice[4], slice[5]]) as usize;
    let reserved = u32::from_le_bytes([slice[6], slice[7], slice[8], slice[9]]);
    let bf_off_bits = u32::from_le_bytes([slice[10], slice[11], slice[12], slice[13]]) as usize;
    let dib_size = u32::from_le_bytes([slice[14], slice[15], slice[16], slice[17]]);

    if reserved != 0
        || !(MIN_IMAGE_BYTES..=MAX_EXTRACT_IMAGE_BYTES).contains(&bf_size)
        || bf_size > slice.len()
        || bf_off_bits < 54
        || bf_off_bits >= bf_size
        || !matches!(dib_size, 40 | 52 | 56 | 108 | 124)
    {
        return None;
    }

    let planes = u16::from_le_bytes([slice[26], slice[27]]);
    let bpp = u16::from_le_bytes([slice[28], slice[29]]);
    if planes != 1 || !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }

    let info = inspect_image(&slice[..bf_size]);
    let dims = info.dimensions?;
    if is_sane_dimensions(dims) {
        Some((bf_size, dims))
    } else {
        None
    }
}

fn is_sane_dimensions((w, h): (u32, u32)) -> bool {
    (16..=4096).contains(&w) && (16..=4096).contains(&h)
}
