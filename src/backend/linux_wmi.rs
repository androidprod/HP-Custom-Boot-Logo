#![cfg(target_os = "linux")]

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::backend::{BiosWmiBackend, WmiResponse};
use crate::error::LogoError;
use crate::protocol::{
    decode_bios_return, encode_bios_args, encode_wmi_method_id, HP_WMI_BIOS_GUID,
};

/// Default misc char device exposed by the optional `linux-kmod/hp_custom_logo_wmi.ko` helper.
pub const DEFAULT_DEVICE_PATH: &str = "/dev/hp-custom-logo";

/// Default procfs path exposed by the `acpi_call` kernel module.
pub const DEFAULT_ACPI_CALL_PATH: &str = "/proc/acpi/call";

/// Default Linux sysfs WMI device directory.
pub const SYSFS_WMI_DEVICES_DIR: &str = "/sys/bus/wmi/devices";

/// Selects which Linux kernel transport to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxTransportKind {
    /// Prefer `/dev/hp-custom-logo`, fall back to `/proc/acpi/call`.
    Auto,
    /// Use `/dev/hp-custom-logo` (`hp_custom_logo_wmi` helper kernel module).
    Device,
    /// Use `/proc/acpi/call` (`acpi_call` kernel module).
    AcpiCall,
}

/// Configuration for [`LinuxWmiBackend`].
#[derive(Debug, Clone)]
pub struct LinuxBackendConfig {
    pub transport: LinuxTransportKind,
    pub device_path: PathBuf,
    pub acpi_call_path: PathBuf,
    pub acpi_method: Option<String>,
}

impl Default for LinuxBackendConfig {
    fn default() -> Self {
        Self {
            transport: LinuxTransportKind::Auto,
            device_path: PathBuf::from(DEFAULT_DEVICE_PATH),
            acpi_call_path: PathBuf::from(DEFAULT_ACPI_CALL_PATH),
            acpi_method: None,
        }
    }
}

enum ActiveTransport {
    Device {
        path: PathBuf,
    },
    AcpiCall {
        proc_path: PathBuf,
        acpi_method: String,
    },
}

/// Native Linux backend for HP BIOS WMI (`5FB7F034-2C63-45e9-BE91-3D44E2C707E4`).
///
/// Supports two transports:
/// 1. `/dev/hp-custom-logo` (provided by `linux-kmod/hp_custom_logo_wmi.ko`), which directly
///    invokes the kernel's `wmi_evaluate_method()` with no command-length limit.
/// 2. `/proc/acpi/call` (provided by `acpi-call-dkms`), auto-discovering the ACPI `WMxx`
///    method from `/sys/bus/wmi/devices/5FB7F034-2C63-45e9-BE91-3D44E2C707E4`.
pub struct LinuxWmiBackend {
    active: ActiveTransport,
}

impl LinuxWmiBackend {
    pub fn connect(config: LinuxBackendConfig) -> Result<Self, LogoError> {
        let active = match config.transport {
            LinuxTransportKind::Device => {
                if !config.device_path.exists() {
                    return Err(LogoError::Transport(format!(
                        "Linux WMI helper device '{}' not found. Build and load `linux-kmod/hp_custom_logo_wmi.ko` \
                         (see README.md), or use `--linux-backend acpi-call` / `--dry-run`.",
                        config.device_path.display()
                    )));
                }
                ActiveTransport::Device {
                    path: config.device_path,
                }
            }
            LinuxTransportKind::AcpiCall => {
                let acpi_method = resolve_acpi_method(config.acpi_method.as_deref())?;
                if !config.acpi_call_path.exists() {
                    return Err(LogoError::Transport(format!(
                        "'{}' not found. Load the `acpi_call` kernel module (`sudo modprobe acpi_call`), \
                         or load `linux-kmod/hp_custom_logo_wmi.ko`.",
                        config.acpi_call_path.display()
                    )));
                }
                ActiveTransport::AcpiCall {
                    proc_path: config.acpi_call_path,
                    acpi_method,
                }
            }
            LinuxTransportKind::Auto => {
                if config.device_path.exists() {
                    ActiveTransport::Device {
                        path: config.device_path,
                    }
                } else if config.acpi_call_path.exists() {
                    let acpi_method = resolve_acpi_method(config.acpi_method.as_deref())?;
                    ActiveTransport::AcpiCall {
                        proc_path: config.acpi_call_path,
                        acpi_method,
                    }
                } else {
                    return Err(LogoError::Transport(format!(
                        "no Linux HP BIOS WMI transport available (neither '{}' nor '{}' exists). \
                         Load `linux-kmod/hp_custom_logo_wmi.ko` (recommended for full 4 KiB logo writes) \
                         or `sudo modprobe acpi_call`, or pass `--dry-run`.",
                        config.device_path.display(),
                        config.acpi_call_path.display()
                    )));
                }
            }
        };

        Ok(Self { active })
    }

    pub fn transport_description(&self) -> String {
        match &self.active {
            ActiveTransport::Device { path } => format!("device ({})", path.display()),
            ActiveTransport::AcpiCall {
                proc_path,
                acpi_method,
            } => format!("acpi_call ({} -> {})", proc_path.display(), acpi_method),
        }
    }
}

impl BiosWmiBackend for LinuxWmiBackend {
    fn execute(
        &mut self,
        command: u32,
        command_type: u32,
        in_data: &[u8],
        out_size: usize,
    ) -> Result<WmiResponse, LogoError> {
        let method_id = encode_wmi_method_id(out_size)?;
        let bios_args = encode_bios_args(command, command_type, in_data);

        match &self.active {
            ActiveTransport::Device { path } => {
                execute_via_device(path, method_id, &bios_args, out_size)
            }
            ActiveTransport::AcpiCall {
                proc_path,
                acpi_method,
            } => execute_via_acpi_call(proc_path, acpi_method, method_id, &bios_args, out_size),
        }
    }
}

/// Binary framing for `/dev/hp-custom-logo`:
/// - Write: `[method_id: u32 LE][bios_args_len: u32 LE][bios_args bytes]`
/// - Read:  raw `bios_return` bytes (`[sigpass: u32 LE][return_code: u32 LE][data...]`)
fn execute_via_device(
    device_path: &Path,
    method_id: u32,
    bios_args: &[u8],
    out_size: usize,
) -> Result<WmiResponse, LogoError> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(device_path)
        .map_err(|e| {
            LogoError::Transport(format!(
                "failed to open '{}' (run with sudo/root): {e}",
                device_path.display()
            ))
        })?;

    let mut frame = Vec::with_capacity(8 + bios_args.len());
    frame.extend_from_slice(&method_id.to_le_bytes());
    frame.extend_from_slice(&(bios_args.len() as u32).to_le_bytes());
    frame.extend_from_slice(bios_args);

    file.write_all(&frame).map_err(|e| {
        LogoError::Transport(format!(
            "failed to write WMI request to '{}': {e}",
            device_path.display()
        ))
    })?;

    let mut raw_resp = vec![0u8; 8 + out_size.max(128)];
    let n = file.read(&mut raw_resp).map_err(|e| {
        LogoError::Transport(format!(
            "failed to read WMI response from '{}': {e}",
            device_path.display()
        ))
    })?;
    raw_resp.truncate(n);

    let (return_code, data) = decode_bios_return(&raw_resp, out_size)?;
    Ok(WmiResponse { return_code, data })
}

fn execute_via_acpi_call(
    proc_path: &Path,
    acpi_method: &str,
    method_id: u32,
    bios_args: &[u8],
    out_size: usize,
) -> Result<WmiResponse, LogoError> {
    let cmd = format_acpi_call_command(acpi_method, method_id, bios_args);

    {
        let mut file = OpenOptions::new()
            .write(true)
            .open(proc_path)
            .map_err(|e| {
                LogoError::Transport(format!(
                    "failed to open '{}' for write (run with sudo/root): {e}",
                    proc_path.display()
                ))
            })?;

        if let Err(e) = file.write_all(cmd.as_bytes()) {
            let hint = if cmd.len() > 4096 {
                " (note: WriteLogoRom requires an ~8.4 KiB acpi_call input buffer; stock acpi_call \
                 limits input to 4096 bytes — use `linux-kmod/hp_custom_logo_wmi.ko` instead)"
            } else {
                ""
            };
            return Err(LogoError::Transport(format!(
                "failed to write to '{}': {e}{hint}",
                proc_path.display()
            )));
        }
    }

    let mut response_text = String::new();
    OpenOptions::new()
        .read(true)
        .open(proc_path)
        .and_then(|mut f| f.read_to_string(&mut response_text))
        .map_err(|e| {
            LogoError::Transport(format!(
                "failed to read ACPI call result from '{}': {e}",
                proc_path.display()
            ))
        })?;

    let raw_bytes = parse_acpi_call_output(&response_text)?;
    let (return_code, data) = decode_bios_return(&raw_bytes, out_size)?;
    Ok(WmiResponse { return_code, data })
}

fn resolve_acpi_method(explicit: Option<&str>) -> Result<String, LogoError> {
    if let Some(m) = explicit {
        let trimmed = m.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    discover_hp_wmi_acpi_method_in(Path::new(SYSFS_WMI_DEVICES_DIR))
}

/// Discovers the ACPI method path (e.g. `\_SB_.WMID.WMAA`) for `HPWMI_BIOS_GUID`
/// from Linux sysfs (`/sys/bus/wmi/devices`).
pub fn discover_hp_wmi_acpi_method_in(wmi_devices_dir: &Path) -> Result<String, LogoError> {
    let entries = fs::read_dir(wmi_devices_dir).map_err(|e| {
        LogoError::Transport(format!(
            "cannot read '{}' to discover HP BIOS WMI ACPI method (pass --acpi-method explicitly): {e}",
            wmi_devices_dir.display()
        ))
    })?;

    let target_guid = HP_WMI_BIOS_GUID.to_ascii_uppercase();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy().to_ascii_uppercase();
        if !name_str.starts_with(&target_guid) {
            continue;
        }
        let dev_dir = entry.path();
        let object_id = fs::read_to_string(dev_dir.join("object_id"))
            .map_err(|e| {
                LogoError::Transport(format!(
                    "found HP WMI device '{}' but failed to read object_id: {e}",
                    dev_dir.display()
                ))
            })?
            .trim()
            .to_string();

        // ACPI path may live at `physical_node/path` or parent `../path` (via canonicalized symlink).
        let acpi_path = read_first_existing_trimmed(&[
            dev_dir.join("physical_node/path"),
            dev_dir.join("firmware_node/path"),
            dev_dir
                .canonicalize()
                .ok()
                .and_then(|p| p.parent().map(|pp| pp.join("path")))
                .unwrap_or_else(|| dev_dir.join("../path")),
        ])
        .ok_or_else(|| {
            LogoError::Transport(format!(
                "found HP WMI device '{}' (object_id={object_id}) but could not locate ACPI device path; \
                 pass `--acpi-method \\_SB_.WMID.WM{object_id}` explicitly",
                dev_dir.display()
            ))
        })?;

        return Ok(format!("{acpi_path}.WM{object_id}"));
    }

    Err(LogoError::Transport(format!(
        "HP BIOS WMI GUID {HP_WMI_BIOS_GUID} not found under '{}' (not an HP system or wmi driver not loaded)",
        wmi_devices_dir.display()
    )))
}

fn read_first_existing_trimmed(candidates: &[PathBuf]) -> Option<String> {
    for p in candidates {
        if let Ok(text) = fs::read_to_string(p) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Formats an `acpi_call` command line: `<method> 0x0 0x<method_id> b<hex_bytes>`.
pub fn format_acpi_call_command(acpi_method: &str, method_id: u32, bios_args: &[u8]) -> String {
    let mut out = String::with_capacity(acpi_method.len() + 16 + bios_args.len() * 2);
    out.push_str(acpi_method);
    out.push_str(&format!(" 0x0 0x{method_id:x} b"));
    for b in bios_args {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Parses the string returned by reading `/proc/acpi/call`.
///
/// Expected ACPI buffer format: `{0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, ...}`
/// (with optional trailing NUL bytes or newlines).
pub fn parse_acpi_call_output(output: &str) -> Result<Vec<u8>, LogoError> {
    let trimmed = output.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.is_empty() {
        return Err(LogoError::Transport(
            "empty response from /proc/acpi/call".into(),
        ));
    }
    if trimmed.starts_with("Error:") || trimmed.starts_with("error:") {
        return Err(LogoError::Transport(format!(
            "acpi_call returned {trimmed}"
        )));
    }
    if trimmed == "not called" {
        return Err(LogoError::Transport(
            "acpi_call reports 'not called'".into(),
        ));
    }
    if let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        let mut bytes = Vec::new();
        for token in inner.split(',') {
            let t = token.trim();
            if t.is_empty() {
                continue;
            }
            let hex = t
                .strip_prefix("0x")
                .or_else(|| t.strip_prefix("0X"))
                .unwrap_or(t);
            let b = u8::from_str_radix(hex, 16).map_err(|e| {
                LogoError::Transport(format!(
                    "failed to parse byte '{t}' in acpi_call buffer response: {e}"
                ))
            })?;
            bytes.push(b);
        }
        return Ok(bytes);
    }

    Err(LogoError::Transport(format!(
        "unexpected /proc/acpi/call response format (expected ACPI buffer '{{0x.., ...}}'): {trimmed}"
    )))
}
