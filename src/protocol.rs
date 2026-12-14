use std::ptr;

use crate::error::LogoError;

/// Windows WMI namespace used by `HPBIOSUPDREC.exe` (`ChpqWmiBiosInterface`).
pub const WMI_NAMESPACE: &str = r"\\.\root\wmi";

/// WMI class name for HP BIOS interface methods.
pub const WMI_CLASS: &str = "hpqBIntM";

/// WMI input data object class name.
pub const WMI_INPUT_CLASS: &str = "hpqBDataIn";

/// 4-byte signature in `hpqBDataIn.Sign` (`0x55434553` little-endian = `"SECU"`).
pub const WMI_SIGNATURE: [u8; 4] = *b"SECU";

/// ACPI WMI GUID for HP BIOS WMI interface (`hpqBIntM`).
pub const HP_WMI_BIOS_GUID: &str = "5FB7F034-2C63-45e9-BE91-3D44E2C707E4";

/// HP BIOS WMI Command ID for Enterprise Custom Logo operations (`0x00020001`).
pub const CMD_CUSTOM_LOGO: u32 = 0x0002_0001;

/// `HPBiosUpdate::WmiFlash::QueryFlashROM` — input `0x42` bytes, output `0x80` bytes (`hpqBIOSInt128`).
pub const CMD_TYPE_QUERY_FLASH_ROM: u32 = 0x03;

/// `HPBiosUpdate::WmiFlash::ReadFlashRom` — input `0x4C` bytes, output `chunk_size` bytes.
pub const CMD_TYPE_READ_FLASH_ROM: u32 = 0x04;

/// `HPBiosUpdate::CustomLogo::QueryLogoRom` — input 0 bytes, output 4 bytes (`hpqBIOSInt4`).
pub const CMD_TYPE_QUERY_LOGO_ROM: u32 = 0x09;

/// `HPBiosUpdate::CustomLogo::SetUpdateInProgress` — input 4 bytes, output 0 bytes (`hpqBIOSInt0`).
pub const CMD_TYPE_SET_UPDATE_IN_PROGRESS: u32 = 0x0A;

/// `HPBiosUpdate::CustomLogo::WriteLogoRom` — input `0x104C` bytes, output 0 bytes (`hpqBIOSInt0`).
pub const CMD_TYPE_WRITE_LOGO_ROM: u32 = 0x0B;

/// `HPBiosUpdate::CustomLogo::ClearLogoRom` — input `0x44` bytes, output 0 bytes (`hpqBIOSInt0`).
pub const CMD_TYPE_CLEAR_LOGO_ROM: u32 = 0x0C;

/// Protocol header version (`0x0100` little-endian).
pub const PACKET_VERSION: u16 = 0x0100;

/// Maximum logo file size accepted by `FlashLogoRom` (`0x8000` = 32,768 bytes).
pub const MAX_LOGO_SIZE: usize = 32_768;

/// Chunk size per `WriteLogoRom` call (`0x1000` = 4,096 bytes).
pub const BLOCK_SIZE: usize = 4_096;

/// Number of 4 KiB blocks always written by `FlashLogoRom` (`8 * 4096 = 32,768`).
pub const TOTAL_BLOCKS: usize = MAX_LOGO_SIZE / BLOCK_SIZE;

/// Maximum BIOS administrator password length in UTF-16 code units (`0x20` = 32).
pub const MAX_PASSWORD_UTF16_UNITS: usize = 32;

/// Fixed password field byte length (`0x40` = 64 bytes).
pub const PASSWORD_FIELD_BYTES: usize = MAX_PASSWORD_UTF16_UNITS * 2;

/// Total payload size for `WriteLogoRom` (`0x104C` = 4,172 bytes).
pub const WRITE_PACKET_SIZE: usize = 0x104C;

/// Total payload size for `ClearLogoRom` (`0x44` = 68 bytes).
pub const CLEAR_PACKET_SIZE: usize = 0x44;

/// Total payload size for `QueryFlashROM` (`0x42` = 66 bytes).
pub const QUERY_FLASH_ROM_PACKET_SIZE: usize = 0x42;

/// Output size for `QueryFlashROM` (`0x80` = 128 bytes).
pub const QUERY_FLASH_ROM_OUT_SIZE: usize = 0x80;

/// Total payload size for `ReadFlashRom` (`0x4C` = 76 bytes).
pub const READ_FLASH_ROM_PACKET_SIZE: usize = 0x4C;

/// SPI flash erased padding byte used by `FlashLogoRom` for partial and trailing blocks.
pub const ERASED_BYTE: u8 = 0xFF;

/// WMI `rwReturnCode` indicating success.
pub const RETURN_CODE_SUCCESS: u32 = 0;

/// WMI `rwReturnCode` indicating the custom logo WMI method is not supported on this system.
pub const RETURN_CODE_NOT_SUPPORTED: u32 = 4;

/// Status returned by `QueryLogoRom` (`command = 0x20001`, `command_type = 0x09`, `out_size = 4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogoRomStatus {
    /// Byte 0 of the 4-byte response != 0 (logo present / feature status).
    pub logo_present: bool,
    /// Byte 1 of the 4-byte response != 0 (update currently in progress).
    pub update_in_progress: bool,
    /// Raw 4-byte response payload.
    pub raw: [u8; 4],
}

impl LogoRomStatus {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LogoError> {
        if bytes.len() < 4 {
            return Err(LogoError::InvalidResponseLength {
                expected: 4,
                actual: bytes.len(),
            });
        }
        let raw = [bytes[0], bytes[1], bytes[2], bytes[3]];
        Ok(Self {
            logo_present: raw[0] != 0,
            update_in_progress: raw[1] != 0,
            raw,
        })
    }
}

/// Computes the exact 32-bit wrapping word sum of a 4,096-byte logo block,
/// matching `HPBIOSUPDREC.exe` function `0x00443330`.
pub fn compute_chunk_checksum(chunk: &[u8; BLOCK_SIZE]) -> u32 {
    let mut sum: u32 = 0;
    for word in chunk.chunks_exact(4) {
        let v = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        sum = sum.wrapping_add(v);
    }
    sum
}

/// Encodes a BIOS administrator password into UTF-16LE bytes (zero-padded to 64 bytes),
/// returning `(byte_length, buffer)`.
pub fn encode_password(password: &str) -> Result<(u16, [u8; PASSWORD_FIELD_BYTES]), LogoError> {
    let units: Vec<u16> = password.encode_utf16().collect();
    if units.len() > MAX_PASSWORD_UTF16_UNITS {
        return Err(LogoError::PasswordTooLong {
            utf16_units: units.len(),
            max: MAX_PASSWORD_UTF16_UNITS,
        });
    }
    let mut buf = [0u8; PASSWORD_FIELD_BYTES];
    for (i, unit) in units.iter().enumerate() {
        let le = unit.to_le_bytes();
        buf[i * 2] = le[0];
        buf[i * 2 + 1] = le[1];
    }
    let byte_len = (units.len() * 2) as u16;
    Ok((byte_len, buf))
}

/// Builds the 4-byte payload for `SetUpdateInProgress` (`command_type = 0x0A`).
pub fn build_set_update_in_progress_payload(in_progress: bool) -> [u8; 4] {
    [u8::from(in_progress), 0, 0, 0]
}

/// Serialized `0x104C`-byte payload for `WriteLogoRom` (`command_type = 0x0B`).
///
/// Layout (all integers little-endian):
/// - `0x00..0x02`: `version` (`u16` = `0x0100`)
/// - `0x02..0x04`: `block_index` (`u16` = `0..7`)
/// - `0x04..0x06`: `total_logo_size` (`u16` <= `0x8000`)
/// - `0x06..0x0A`: `checksum` (`u32`, wrapping sum of 1024 `u32` LE words in `chunk`)
/// - `0x0A..0x0C`: `password_byte_len` (`u16` = UTF-16LE byte count, max 64)
/// - `0x0C..0x4C`: `password_utf16le` (`[u8; 64]`, zero-padded)
/// - `0x4C..0x104C`: `chunk_data` (`[u8; 4096]`, unused tail padded with `0xFF`)
pub struct WriteLogoPacket {
    buf: Box<[u8; WRITE_PACKET_SIZE]>,
    checksum: u32,
}

impl WriteLogoPacket {
    pub fn build(
        block_index: u16,
        total_logo_size: u16,
        password: &str,
        chunk: &[u8; BLOCK_SIZE],
    ) -> Result<Self, LogoError> {
        if usize::from(block_index) >= TOTAL_BLOCKS {
            return Err(LogoError::InvalidBlockIndex {
                index: block_index,
                total: TOTAL_BLOCKS,
            });
        }
        let (pwd_bytes_len, mut pwd_buf) = encode_password(password)?;
        let checksum = compute_chunk_checksum(chunk);

        let mut buf = Box::new([0u8; WRITE_PACKET_SIZE]);
        buf[0x00..0x02].copy_from_slice(&PACKET_VERSION.to_le_bytes());
        buf[0x02..0x04].copy_from_slice(&block_index.to_le_bytes());
        buf[0x04..0x06].copy_from_slice(&total_logo_size.to_le_bytes());
        buf[0x06..0x0A].copy_from_slice(&checksum.to_le_bytes());
        buf[0x0A..0x0C].copy_from_slice(&pwd_bytes_len.to_le_bytes());
        buf[0x0C..0x4C].copy_from_slice(&pwd_buf);
        buf[0x4C..WRITE_PACKET_SIZE].copy_from_slice(chunk);

        zero_bytes(&mut pwd_buf);

        Ok(Self { buf, checksum })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..]
    }

    pub fn checksum(&self) -> u32 {
        self.checksum
    }
}

impl Drop for WriteLogoPacket {
    fn drop(&mut self) {
        // Mirror HPBIOSUPDREC.exe (0x44315f): scrub the 64-byte password region before deallocation.
        zero_bytes(&mut self.buf[0x0C..0x4C]);
    }
}

/// Serialized `0x44`-byte payload for `ClearLogoRom` (`command_type = 0x0C`).
///
/// Layout (all integers little-endian):
/// - `0x00..0x02`: `version` (`u16` = `0x0100`)
/// - `0x02..0x04`: `password_byte_len` (`u16` = UTF-16LE byte count, max 64)
/// - `0x04..0x44`: `password_utf16le` (`[u8; 64]`, zero-padded)
pub struct ClearLogoPacket {
    buf: [u8; CLEAR_PACKET_SIZE],
}

impl ClearLogoPacket {
    pub fn build(password: &str) -> Result<Self, LogoError> {
        let (pwd_bytes_len, mut pwd_buf) = encode_password(password)?;
        let mut buf = [0u8; CLEAR_PACKET_SIZE];
        buf[0x00..0x02].copy_from_slice(&PACKET_VERSION.to_le_bytes());
        buf[0x02..0x04].copy_from_slice(&pwd_bytes_len.to_le_bytes());
        buf[0x04..0x44].copy_from_slice(&pwd_buf);
        zero_bytes(&mut pwd_buf);
        Ok(Self { buf })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..]
    }
}

impl Drop for ClearLogoPacket {
    fn drop(&mut self) {
        // Mirror HPBIOSUPDREC.exe (0x4432f8): scrub the 64-byte password region.
        zero_bytes(&mut self.buf[0x04..0x44]);
    }
}

/// Geometry returned by `HPBiosUpdate::WmiFlash::QueryFlashROM` (`0x00427d00`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashRomInfo {
    pub rom_size: u32,
    pub chunk_size: u32,
    pub rom_handle: u16,
}

impl FlashRomInfo {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LogoError> {
        if bytes.len() < 10 {
            return Err(LogoError::InvalidResponseLength {
                expected: 10,
                actual: bytes.len(),
            });
        }
        let rom_size = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let chunk_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let rom_handle = u16::from_le_bytes([bytes[8], bytes[9]]);
        Ok(Self {
            rom_size,
            chunk_size,
            rom_handle,
        })
    }
}

/// Serialized `0x42`-byte payload for `QueryFlashROM` (`command_type = 0x03`).
///
/// Layout (`0x00427d55`):
/// - `0x00..0x02`: `password_byte_len` (`u16` LE)
/// - `0x02..0x42`: `password_utf16le` (`[u8; 64]`, zero-padded)
pub struct QueryFlashRomPacket {
    buf: [u8; QUERY_FLASH_ROM_PACKET_SIZE],
}

impl QueryFlashRomPacket {
    pub fn build(password: &str) -> Result<Self, LogoError> {
        let (pwd_bytes_len, mut pwd_buf) = encode_password(password)?;
        let mut buf = [0u8; QUERY_FLASH_ROM_PACKET_SIZE];
        buf[0x00..0x02].copy_from_slice(&pwd_bytes_len.to_le_bytes());
        buf[0x02..0x42].copy_from_slice(&pwd_buf);
        zero_bytes(&mut pwd_buf);
        Ok(Self { buf })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..]
    }
}

impl Drop for QueryFlashRomPacket {
    fn drop(&mut self) {
        zero_bytes(&mut self.buf[0x02..0x42]);
    }
}

/// Serialized `0x4C`-byte payload for `ReadFlashRom` (`command_type = 0x04`).
///
/// Layout (`0x00427f6a`):
/// - `0x00..0x02`: `rom_handle` (`u16` LE, from `QueryFlashROM`)
/// - `0x02..0x06`: `chunk_size` (`u32` LE, from `QueryFlashROM`)
/// - `0x06..0x0A`: `offset` (`u32` LE)
/// - `0x0A..0x0C`: `password_byte_len` (`u16` LE)
/// - `0x0C..0x4C`: `password_utf16le` (`[u8; 64]`, zero-padded)
pub struct ReadFlashRomPacket {
    buf: [u8; READ_FLASH_ROM_PACKET_SIZE],
}

impl ReadFlashRomPacket {
    pub fn build(
        rom_handle: u16,
        chunk_size: u32,
        offset: u32,
        password: &str,
    ) -> Result<Self, LogoError> {
        let (pwd_bytes_len, mut pwd_buf) = encode_password(password)?;
        let mut buf = [0u8; READ_FLASH_ROM_PACKET_SIZE];
        buf[0x00..0x02].copy_from_slice(&rom_handle.to_le_bytes());
        buf[0x02..0x06].copy_from_slice(&chunk_size.to_le_bytes());
        buf[0x06..0x0A].copy_from_slice(&offset.to_le_bytes());
        buf[0x0A..0x0C].copy_from_slice(&pwd_bytes_len.to_le_bytes());
        buf[0x0C..0x4C].copy_from_slice(&pwd_buf);
        zero_bytes(&mut pwd_buf);
        Ok(Self { buf })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..]
    }
}

impl Drop for ReadFlashRomPacket {
    fn drop(&mut self) {
        zero_bytes(&mut self.buf[0x0C..0x4C]);
    }
}

/// Splits raw logo bytes into exactly 8 blocks of 4,096 bytes each,
/// padding the final partial block and all remaining blocks with `0xFF`.
pub fn split_logo_into_blocks(logo_bytes: &[u8]) -> Result<Vec<[u8; BLOCK_SIZE]>, LogoError> {
    if logo_bytes.is_empty() {
        return Err(LogoError::EmptyLogo);
    }
    if logo_bytes.len() > MAX_LOGO_SIZE {
        return Err(LogoError::FileTooLarge {
            size: logo_bytes.len(),
            max: MAX_LOGO_SIZE,
        });
    }

    let mut blocks = Vec::with_capacity(TOTAL_BLOCKS);
    for block_idx in 0..TOTAL_BLOCKS {
        let mut block = [ERASED_BYTE; BLOCK_SIZE];
        let start = block_idx * BLOCK_SIZE;
        if start < logo_bytes.len() {
            let end = (start + BLOCK_SIZE).min(logo_bytes.len());
            block[..end - start].copy_from_slice(&logo_bytes[start..end]);
        }
        blocks.push(block);
    }
    Ok(blocks)
}

/// Volatile zeroization helper so the compiler does not optimize away password scrubbing.
fn zero_bytes(slice: &mut [u8]) {
    for b in slice.iter_mut() {
        // SAFETY: `b` is a valid, aligned, writable reference to a `u8`.
        unsafe {
            ptr::write_volatile(b, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Maps expected output size to HP BIOS ACPI WMI `method_id` (`encode_outsize_for_pvsz` in Linux `hp-wmi.c`).
///
/// - `0` -> `1` (`hpqBIOSInt0`)
/// - `1..=4` -> `2` (`hpqBIOSInt4`)
/// - `5..=128` -> `3` (`hpqBIOSInt128`)
/// - `129..=1024` -> `4` (`hpqBIOSInt1024`)
/// - `1025..=4096` -> `5` (`hpqBIOSInt4096`)
pub fn encode_wmi_method_id(out_size: usize) -> Result<u32, LogoError> {
    match out_size {
        0 => Ok(1),
        1..=4 => Ok(2),
        5..=128 => Ok(3),
        129..=1024 => Ok(4),
        1025..=4096 => Ok(5),
        _ => Err(LogoError::Transport(format!(
            "unsupported HP BIOS WMI output size: {out_size} bytes (max 4096)"
        ))),
    }
}

/// Encodes `struct bios_args` for HP BIOS ACPI WMI (`5FB7F034-2C63-45e9-BE91-3D44E2C707E4`).
///
/// Layout (little-endian):
/// - `0x00..0x04`: signature `"SECU"` (`0x55434553`)
/// - `0x04..0x08`: `command` (`u32`)
/// - `0x08..0x0C`: `command_type` (`u32`)
/// - `0x0C..0x10`: `in_data.len()` (`u32`)
/// - `0x10..`: `in_data`
pub fn encode_bios_args(command: u32, command_type: u32, in_data: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(16 + in_data.len());
    buf.extend_from_slice(&WMI_SIGNATURE);
    buf.extend_from_slice(&command.to_le_bytes());
    buf.extend_from_slice(&command_type.to_le_bytes());
    buf.extend_from_slice(&(in_data.len() as u32).to_le_bytes());
    buf.extend_from_slice(in_data);
    buf
}

/// Decodes `struct bios_return` returned by HP BIOS ACPI WMI.
///
/// Layout (little-endian):
/// - `0x00..0x04`: `sigpass` (`u32`)
/// - `0x04..0x08`: `return_code` (`u32`)
/// - `0x08..0x08 + out_size`: response payload bytes
pub fn decode_bios_return(raw: &[u8], out_size: usize) -> Result<(u32, Vec<u8>), LogoError> {
    if raw.len() < 8 {
        return Err(LogoError::InvalidResponseLength {
            expected: 8 + out_size,
            actual: raw.len(),
        });
    }
    let return_code = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
    if out_size == 0 {
        return Ok((return_code, Vec::new()));
    }
    if raw.len() < 8 + out_size {
        return Err(LogoError::InvalidResponseLength {
            expected: 8 + out_size,
            actual: raw.len(),
        });
    }
    Ok((return_code, raw[8..8 + out_size].to_vec()))
}
