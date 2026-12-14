#[cfg(target_os = "linux")]
pub mod linux_wmi;
#[cfg(windows)]
pub mod windows_wmi;

use crate::error::LogoError;
use crate::protocol::CMD_TYPE_QUERY_LOGO_ROM;
#[cfg(not(any(windows, target_os = "linux")))]
use crate::protocol::{HP_WMI_BIOS_GUID, WMI_CLASS, WMI_NAMESPACE};

/// Raw response returned by an HP BIOS WMI `hpqBIOSInt*` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmiResponse {
    pub return_code: u32,
    pub data: Vec<u8>,
}

/// Transport abstraction for HP BIOS WMI (`hpqBIntM` / `hpqBIOSInt{out_size}`).
pub trait BiosWmiBackend {
    fn execute(
        &mut self,
        command: u32,
        command_type: u32,
        in_data: &[u8],
        out_size: usize,
    ) -> Result<WmiResponse, LogoError>;
}

/// A recorded WMI call captured by [`DryRunBackend`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCall {
    pub method_name: String,
    pub command: u32,
    pub command_type: u32,
    pub in_data: Vec<u8>,
    pub out_size: usize,
}

/// Non-destructive backend used for `--dry-run` and unit testing.
#[derive(Debug, Default)]
pub struct DryRunBackend {
    pub calls: Vec<RecordedCall>,
    pub query_response: [u8; 4],
    pub fail_on_command_type: Option<(u32, u32)>,
}

impl DryRunBackend {
    pub fn new() -> Self {
        Self {
            calls: Vec::new(),
            query_response: [0, 0, 0, 0],
            fail_on_command_type: None,
        }
    }
}

impl BiosWmiBackend for DryRunBackend {
    fn execute(
        &mut self,
        command: u32,
        command_type: u32,
        in_data: &[u8],
        out_size: usize,
    ) -> Result<WmiResponse, LogoError> {
        self.calls.push(RecordedCall {
            method_name: format!("hpqBIOSInt{out_size}"),
            command,
            command_type,
            in_data: in_data.to_vec(),
            out_size,
        });

        if let Some((fail_type, code)) = self.fail_on_command_type {
            if fail_type == command_type {
                return Ok(WmiResponse {
                    return_code: code,
                    data: vec![0u8; out_size],
                });
            }
        }

        let data = if command_type == CMD_TYPE_QUERY_LOGO_ROM && out_size == 4 {
            self.query_response.to_vec()
        } else {
            vec![0u8; out_size]
        };

        Ok(WmiResponse {
            return_code: 0,
            data,
        })
    }
}

/// Creates the native Windows WMI backend.
#[cfg(windows)]
pub fn open_native_backend() -> Result<windows_wmi::WindowsWmiBackend, LogoError> {
    windows_wmi::WindowsWmiBackend::connect()
}

/// Creates the native Linux WMI backend with default auto-detection (`/dev/hp-custom-logo` -> `/proc/acpi/call`).
#[cfg(target_os = "linux")]
pub fn open_native_backend() -> Result<linux_wmi::LinuxWmiBackend, LogoError> {
    linux_wmi::LinuxWmiBackend::connect(linux_wmi::LinuxBackendConfig::default())
}

/// Placeholder backend for non-Windows/non-Linux platforms (e.g. macOS).
#[cfg(not(any(windows, target_os = "linux")))]
pub struct UnsupportedPlatformBackend;

#[cfg(not(any(windows, target_os = "linux")))]
impl BiosWmiBackend for UnsupportedPlatformBackend {
    fn execute(
        &mut self,
        _command: u32,
        _command_type: u32,
        _in_data: &[u8],
        _out_size: usize,
    ) -> Result<WmiResponse, LogoError> {
        Err(LogoError::Transport(format!(
            "direct HP BIOS WMI flashing ({WMI_NAMESPACE}\\{WMI_CLASS}, ACPI GUID {HP_WMI_BIOS_GUID}) \
             is supported on Windows and Linux. On this platform, use --dry-run to validate images \
             and inspect WMI packets."
        )))
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn open_native_backend() -> Result<UnsupportedPlatformBackend, LogoError> {
    Ok(UnsupportedPlatformBackend)
}
