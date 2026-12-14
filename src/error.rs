use thiserror::Error;

/// Errors returned by the HP Custom Boot Logo protocol and backend.
#[derive(Debug, Error)]
pub enum LogoError {
    #[error("failed to read logo file '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("logo file is empty")]
    EmptyLogo,

    #[error("enterprise logo file too large: {size} bytes (max = {max} bytes)")]
    FileTooLarge { size: usize, max: usize },

    #[error("BIOS administrator password too long: {utf16_units} UTF-16 code units (max = {max})")]
    PasswordTooLong { utf16_units: usize, max: usize },

    #[error("invalid block index {index} (expected 0..{total})")]
    InvalidBlockIndex { index: u16, total: usize },

    #[error("enterprise logo install is already in progress")]
    InstallAlreadyInProgress,

    #[error("WMI method to write custom logo is not supported on this system (return code = 0x{return_code:X})")]
    NotSupported { return_code: u32 },

    #[error("HP BIOS WMI command 0x{command:X} (type 0x{command_type:X}) failed: return code = 0x{return_code:X}")]
    WmiReturnError {
        command: u32,
        command_type: u32,
        return_code: u32,
    },

    #[error("HP BIOS WMI transport error: {0}")]
    Transport(String),

    #[error("unexpected WMI response length: expected {expected} bytes, got {actual} bytes")]
    InvalidResponseLength { expected: usize, actual: usize },

    #[error("image validation failed: {0} (pass --force to ignore image format/dimension checks)")]
    ImageValidation(String),
}
