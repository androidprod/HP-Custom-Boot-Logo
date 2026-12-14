use std::fs;
use std::path::Path;

use crate::error::LogoError;
use crate::image_check::{inspect_image, ImageInfo};

/// Default Linux sysfs directory exposing the UEFI ACPI BGRT boot logo.
pub const DEFAULT_LINUX_BGRT_DIR: &str = "/sys/firmware/acpi/bgrt";

/// Metadata from the ACPI 5.0+ Boot Graphics Resource Table (BGRT).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgrtInfo {
    pub version: u16,
    pub status: u8,
    pub image_type: u8,
    pub x_offset: u32,
    pub y_offset: u32,
    /// Physical address of the boot logo in memory (populated when parsed from raw ACPI BGRT).
    pub image_address: Option<u64>,
}

/// Active UEFI boot logo (default OEM logo or custom logo) extracted from ACPI BGRT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BgrtLogo {
    pub info: BgrtInfo,
    pub image_bytes: Vec<u8>,
    pub image_info: ImageInfo,
}

/// Reads the current UEFI boot logo (BMP) and metadata from Linux sysfs (`/sys/firmware/acpi/bgrt`).
pub fn read_bgrt_from_sysfs(dir: &Path) -> Result<BgrtLogo, LogoError> {
    let image_path = dir.join("image");
    if !image_path.exists() {
        return Err(LogoError::Transport(format!(
            "ACPI BGRT image '{}' not found. Ensure the system booted in UEFI mode with a \
             graphical boot logo enabled and Linux `CONFIG_ACPI_BGRT` is active.",
            image_path.display()
        )));
    }

    let image_bytes = fs::read(&image_path).map_err(|source| LogoError::Io {
        path: image_path.display().to_string(),
        source,
    })?;
    if image_bytes.is_empty() {
        return Err(LogoError::EmptyLogo);
    }

    let info = BgrtInfo {
        version: read_u64_file(&dir.join("version")).unwrap_or(1) as u16,
        status: read_u64_file(&dir.join("status")).unwrap_or(0) as u8,
        image_type: read_u64_file(&dir.join("type")).unwrap_or(0) as u8,
        x_offset: read_u64_file(&dir.join("xoffset")).unwrap_or(0) as u32,
        y_offset: read_u64_file(&dir.join("yoffset")).unwrap_or(0) as u32,
        image_address: None,
    };

    let image_info = inspect_image(&image_bytes);
    Ok(BgrtLogo {
        info,
        image_bytes,
        image_info,
    })
}

/// Parses a raw 56-byte ACPI 5.0+ BGRT firmware table.
pub fn parse_raw_acpi_bgrt_table(table: &[u8]) -> Result<BgrtInfo, LogoError> {
    if table.len() < 56 {
        return Err(LogoError::InvalidResponseLength {
            expected: 56,
            actual: table.len(),
        });
    }
    if &table[0..4] != b"BGRT" {
        return Err(LogoError::Transport(format!(
            "unexpected ACPI table signature {:?} (expected b\"BGRT\")",
            &table[0..4]
        )));
    }
    let version = u16::from_le_bytes([table[36], table[37]]);
    let status = table[38];
    let image_type = table[39];
    let image_address = u64::from_le_bytes(table[40..48].try_into().unwrap());
    let x_offset = u32::from_le_bytes(table[48..52].try_into().unwrap());
    let y_offset = u32::from_le_bytes(table[52..56].try_into().unwrap());

    Ok(BgrtInfo {
        version,
        status,
        image_type,
        x_offset,
        y_offset,
        image_address: Some(image_address),
    })
}

/// Reads the ACPI BGRT metadata table on Windows via `GetSystemFirmwareTable`.
#[cfg(windows)]
pub fn read_windows_bgrt_info() -> Result<BgrtInfo, LogoError> {
    use windows::Win32::System::SystemInformation::{
        GetSystemFirmwareTable, FIRMWARE_TABLE_PROVIDER,
    };

    // 'ACPI' = 0x41435049, 'TRGB' (little-endian 'BGRT') = 0x54524742
    const ACPI_PROVIDER: FIRMWARE_TABLE_PROVIDER = FIRMWARE_TABLE_PROVIDER(0x4143_5049);
    const BGRT_TABLE_ID: u32 = u32::from_le_bytes(*b"BGRT");

    unsafe {
        let size = GetSystemFirmwareTable(ACPI_PROVIDER, BGRT_TABLE_ID, None);
        if size == 0 {
            return Err(LogoError::Transport(
                "GetSystemFirmwareTable(ACPI, BGRT) returned 0 (no BGRT table present)".into(),
            ));
        }
        let mut buf = vec![0u8; size as usize];
        let written = GetSystemFirmwareTable(ACPI_PROVIDER, BGRT_TABLE_ID, Some(&mut buf));
        if written == 0 {
            return Err(LogoError::Transport(
                "GetSystemFirmwareTable(ACPI, BGRT) failed to read table bytes".into(),
            ));
        }
        parse_raw_acpi_bgrt_table(&buf[..written as usize])
    }
}

fn read_u64_file(path: &Path) -> Option<u64> {
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u64>().ok()
    }
}
