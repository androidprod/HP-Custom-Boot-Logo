use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

#[cfg(target_os = "linux")]
use hp_custom_boot_logo::backend::linux_wmi::{
    LinuxBackendConfig, LinuxTransportKind, LinuxWmiBackend, DEFAULT_ACPI_CALL_PATH,
    DEFAULT_DEVICE_PATH,
};
use hp_custom_boot_logo::bgrt::DEFAULT_LINUX_BGRT_DIR;
#[cfg(not(target_os = "linux"))]
use hp_custom_boot_logo::open_native_backend;
#[cfg(not(windows))]
use hp_custom_boot_logo::read_bgrt_from_sysfs;
use hp_custom_boot_logo::{
    extract_embedded_logos, validate_logo_image, BiosWmiBackend, CustomLogoManager, DryRunBackend,
    ExtractedLogo, LogoError,
};

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, ValueEnum)]
enum LinuxBackendArg {
    Auto,
    Device,
    AcpiCall,
}

#[cfg(target_os = "linux")]
impl From<LinuxBackendArg> for LinuxTransportKind {
    fn from(arg: LinuxBackendArg) -> Self {
        match arg {
            LinuxBackendArg::Auto => LinuxTransportKind::Auto,
            LinuxBackendArg::Device => LinuxTransportKind::Device,
            LinuxBackendArg::AcpiCall => LinuxTransportKind::AcpiCall,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum DumpSource {
    /// Try ACPI BGRT first, then fall back to HP BIOS WMI ReadFlashRom (or --rom-file if given)
    Auto,
    /// Extract active boot logo from ACPI BGRT (/sys/firmware/acpi/bgrt/image on Linux)
    Bgrt,
    /// Read BIOS flash ROM via HP WMI ReadFlashRom (0x20001 / 0x03..0x04) and carve JPEG/BMP logos
    Wmi,
    /// Carve embedded JPEG/BMP logos from a local BIOS ROM / SPI dump file (--rom-file)
    Rom,
}

/// Rust reimplementation of HPBIOSUPDREC.exe (-e) HP Custom Boot Logo utility.
///
/// Communicates with HP BIOS via WMI (`\\.\root\wmi` `hpqBIntM` on Windows,
/// or `/dev/hp-custom-logo` / `/proc/acpi/call` on Linux, command `0x20001`).
#[derive(Debug, Parser)]
#[command(name = "hp-custom-boot-logo", version, about)]
struct Cli {
    /// Simulate WMI calls without touching the BIOS (works on all platforms)
    #[arg(long, global = true)]
    dry_run: bool,

    /// BIOS administrator password (if set in BIOS, max 32 UTF-16 characters)
    #[arg(short = 'p', long, global = true, default_value = "")]
    password: String,

    /// Compatible shorthand with `HPBIOSUPDREC.exe -e <image.jpg>` (omit subcommand)
    #[arg(short = 'e', value_name = "IMAGE")]
    enterprise_logo: Option<PathBuf>,

    /// Skip JPEG/BMP format and 1024x768 dimension validation (32 KiB limit still applies)
    #[arg(long, global = true)]
    force: bool,

    /// [Linux] Select kernel WMI transport: auto, device (/dev/hp-custom-logo), or acpi-call (/proc/acpi/call)
    #[cfg(target_os = "linux")]
    #[arg(long, global = true, value_enum, default_value_t = LinuxBackendArg::Auto)]
    linux_backend: LinuxBackendArg,

    /// [Linux] Override helper device path (default: /dev/hp-custom-logo)
    #[cfg(target_os = "linux")]
    #[arg(long, global = true, default_value = DEFAULT_DEVICE_PATH)]
    device_path: PathBuf,

    /// [Linux] Override acpi_call procfs path (default: /proc/acpi/call)
    #[cfg(target_os = "linux")]
    #[arg(long, global = true, default_value = DEFAULT_ACPI_CALL_PATH)]
    acpi_call_path: PathBuf,

    /// [Linux] Explicit ACPI WMI method path for acpi_call (e.g. `\_SB_.WMID.WMAA`; auto-discovered from sysfs if omitted)
    #[cfg(target_os = "linux")]
    #[arg(long, global = true)]
    acpi_method: Option<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Query current custom boot logo status from HP BIOS
    Query,
    /// Flash a custom boot logo image (<= 32 KiB, max 1024x768 JPEG/BMP)
    Flash {
        /// Path to the logo image file
        image: PathBuf,
    },
    /// Remove/clear the installed enterprise custom boot logo
    Remove,
    /// Extract boot logo image(s) from ACPI BGRT, HP BIOS WMI ReadFlashRom, or a local BIOS ROM file
    Dump {
        /// Output file path (or prefix when multiple logos are carved from a ROM)
        #[arg(default_value = "boot-logo.bmp")]
        output: PathBuf,

        /// Source to extract from: auto, bgrt, wmi, or rom
        #[arg(long, value_enum, default_value_t = DumpSource::Auto)]
        source: DumpSource,

        /// Local BIOS ROM / SPI flash dump file to scan (implies --source rom if source is auto)
        #[arg(long)]
        rom_file: Option<PathBuf>,

        /// Also save the raw BIOS ROM read via WMI to this file
        #[arg(long)]
        save_rom: Option<PathBuf>,

        /// Only display metadata and discovered logo info without writing files
        #[arg(long)]
        info_only: bool,

        /// Override Linux ACPI BGRT sysfs directory (default: /sys/firmware/acpi/bgrt)
        #[arg(long, default_value = DEFAULT_LINUX_BGRT_DIR)]
        bgrt_dir: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Err(err) = run(cli) {
        eprintln!("Error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run(mut cli: Cli) -> Result<(), LogoError> {
    let action = match (cli.command.take(), cli.enterprise_logo.take()) {
        (Some(cmd), _) => cmd,
        (None, Some(path)) => Commands::Flash { image: path },
        (None, None) => {
            return Err(LogoError::Transport(
                "specify a subcommand (query, flash <image>, remove, dump [output]) or `-e <image>` (try --help)"
                    .into(),
            ));
        }
    };

    if let Commands::Dump {
        output,
        source,
        rom_file,
        save_rom,
        info_only,
        bgrt_dir,
    } = action
    {
        return run_dump(
            &cli,
            &output,
            source,
            rom_file.as_deref(),
            save_rom.as_deref(),
            info_only,
            &bgrt_dir,
        );
    }

    if cli.dry_run {
        let mut mgr = CustomLogoManager::new(DryRunBackend::new());
        execute_action(&mut mgr, action, &cli.password, cli.force, true)?;
        println!(
            "[dry-run] Recorded {} WMI call(s):",
            mgr.backend().calls.len()
        );
        for (i, call) in mgr.backend().calls.iter().enumerate() {
            println!(
                "  #{:02} method={} cmd=0x{:X} type=0x{:02X} in={}B out={}B",
                i + 1,
                call.method_name,
                call.command,
                call.command_type,
                call.in_data.len(),
                call.out_size
            );
        }
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let cfg = LinuxBackendConfig {
            transport: cli.linux_backend.into(),
            device_path: cli.device_path,
            acpi_call_path: cli.acpi_call_path,
            acpi_method: cli.acpi_method,
        };
        let backend = LinuxWmiBackend::connect(cfg)?;
        println!("Using Linux backend: {}", backend.transport_description());
        let mut mgr = CustomLogoManager::new(backend);
        execute_action(&mut mgr, action, &cli.password, cli.force, false)
    }

    #[cfg(not(target_os = "linux"))]
    {
        let backend = open_native_backend()?;
        let mut mgr = CustomLogoManager::new(backend);
        execute_action(&mut mgr, action, &cli.password, cli.force, false)
    }
}

fn execute_action<B: BiosWmiBackend>(
    mgr: &mut CustomLogoManager<B>,
    action: Commands,
    password: &str,
    force: bool,
    dry_run: bool,
) -> Result<(), LogoError> {
    match action {
        Commands::Query => {
            let status = mgr.query_status()?;
            println!(
                "Logo ROM status: logo_present={}, update_in_progress={}, raw={:02X?}",
                status.logo_present, status.update_in_progress, status.raw
            );
            Ok(())
        }
        Commands::Flash { image } => {
            let bytes = fs::read(&image).map_err(|source| LogoError::Io {
                path: image.display().to_string(),
                source,
            })?;
            let info = validate_logo_image(&bytes, force)?;
            println!(
                "Validated logo '{}': format={:?}, size={} bytes (0x{:X}), dimensions={:?}",
                image.display(),
                info.format,
                info.size_bytes,
                info.size_bytes,
                info.dimensions
            );

            let report = mgr.flash_logo(&bytes, password)?;
            println!(
                "{}Successfully installed enterprise logo ({} bytes across {} blocks).",
                if dry_run { "[dry-run] " } else { "" },
                report.logo_size,
                report.blocks_written
            );
            for (idx, csum) in report.block_checksums.iter().enumerate() {
                println!("  block[{idx}]: checksum=0x{csum:08X}");
            }
            Ok(())
        }
        Commands::Remove => {
            mgr.remove_logo(password)?;
            println!(
                "{}Successfully removed enterprise logo flash.",
                if dry_run { "[dry-run] " } else { "" }
            );
            Ok(())
        }
        Commands::Dump { .. } => unreachable!("handled before WMI backend initialization"),
    }
}

fn run_dump(
    cli: &Cli,
    output: &Path,
    source: DumpSource,
    rom_file: Option<&Path>,
    save_rom: Option<&Path>,
    info_only: bool,
    bgrt_dir: &Path,
) -> Result<(), LogoError> {
    let effective_source = match (source, rom_file) {
        (DumpSource::Auto, Some(_)) => DumpSource::Rom,
        (s, _) => s,
    };

    match effective_source {
        DumpSource::Rom => {
            let path = rom_file.ok_or_else(|| {
                LogoError::Transport("--rom-file <bios.bin> is required when using --source rom".into())
            })?;
            let rom = fs::read(path).map_err(|source| LogoError::Io {
                path: path.display().to_string(),
                source,
            })?;
            println!(
                "Scanning BIOS ROM '{}' ({} bytes) for embedded JPEG/BMP logos...",
                path.display(),
                rom.len()
            );
            let logos = extract_embedded_logos(&rom);
            save_carved_logos(&logos, output, info_only)
        }
        DumpSource::Bgrt => dump_from_bgrt(output, info_only, bgrt_dir),
        DumpSource::Wmi => dump_from_wmi(cli, output, save_rom, info_only),
        DumpSource::Auto => {
            match dump_from_bgrt(output, info_only, bgrt_dir) {
                Ok(()) => Ok(()),
                Err(bgrt_err) => {
                    eprintln!("BGRT unavailable ({bgrt_err}); trying HP BIOS WMI ReadFlashRom...");
                    match dump_from_wmi(cli, output, save_rom, info_only) {
                        Ok(()) => Ok(()),
                        Err(wmi_err) => Err(LogoError::Transport(format!(
                            "could not extract logo automatically:\n  1. ACPI BGRT: {bgrt_err}\n  2. HP WMI ReadFlashRom: {wmi_err}\n\
                             Tip: If you have an HP BIOS .bin file (or SPI flash dump via `flashrom`), run:\n  \
                             hp-custom-boot-logo dump --rom-file <bios.bin> {out}",
                            out = output.display()
                        ))),
                    }
                }
            }
        }
    }
}

fn dump_from_bgrt(output: &Path, info_only: bool, bgrt_dir: &Path) -> Result<(), LogoError> {
    #[cfg(windows)]
    {
        let _ = (output, info_only, bgrt_dir);
        let info = hp_custom_boot_logo::bgrt::read_windows_bgrt_info()?;
        println!(
            "ACPI BGRT metadata: version={}, status={}, image_type={}, offset=({}, {}), phys_addr=0x{:016X}",
            info.version,
            info.status,
            info.image_type,
            info.x_offset,
            info.y_offset,
            info.image_address.unwrap_or(0)
        );
        Err(LogoError::Transport(
            "Windows restricts userspace reads of the physical BGRT bitmap address".into(),
        ))
    }

    #[cfg(not(windows))]
    {
        let logo = read_bgrt_from_sysfs(bgrt_dir)?;
        println!(
            "ACPI BGRT logo: format={:?}, size={} bytes, dimensions={:?}, version={}, status={}, type={}, offset=({}, {})",
            logo.image_info.format,
            logo.image_info.size_bytes,
            logo.image_info.dimensions,
            logo.info.version,
            logo.info.status,
            logo.info.image_type,
            logo.info.x_offset,
            logo.info.y_offset
        );
        if !info_only {
            fs::write(output, &logo.image_bytes).map_err(|source| LogoError::Io {
                path: output.display().to_string(),
                source,
            })?;
            println!(
                "Saved active boot logo ({} bytes) to '{}'.",
                logo.image_bytes.len(),
                output.display()
            );
        }
        Ok(())
    }
}

fn dump_from_wmi(
    cli: &Cli,
    output: &Path,
    save_rom: Option<&Path>,
    info_only: bool,
) -> Result<(), LogoError> {
    #[cfg(target_os = "linux")]
    let (info, rom) = {
        let cfg = LinuxBackendConfig {
            transport: cli.linux_backend.into(),
            device_path: cli.device_path.clone(),
            acpi_call_path: cli.acpi_call_path.clone(),
            acpi_method: cli.acpi_method.clone(),
        };
        let backend = LinuxWmiBackend::connect(cfg)?;
        println!("Using Linux backend: {}", backend.transport_description());
        let mut mgr = CustomLogoManager::new(backend);
        mgr.read_flash_rom(&cli.password)?
    };

    #[cfg(not(target_os = "linux"))]
    let (info, rom) = {
        let backend = open_native_backend()?;
        let mut mgr = CustomLogoManager::new(backend);
        mgr.read_flash_rom(&cli.password)?
    };

    println!(
        "WMI ReadFlashRom succeeded: rom_size={} bytes (0x{:X}), chunk_size={} bytes, handle=0x{:04X}",
        info.rom_size, info.rom_size, info.chunk_size, info.rom_handle
    );

    if let Some(rom_out) = save_rom {
        fs::write(rom_out, &rom).map_err(|source| LogoError::Io {
            path: rom_out.display().to_string(),
            source,
        })?;
        println!("Saved raw BIOS ROM ({} bytes) to '{}'.", rom.len(), rom_out.display());
    }

    let logos = extract_embedded_logos(&rom);
    save_carved_logos(&logos, output, info_only)
}

fn save_carved_logos(
    logos: &[ExtractedLogo],
    output: &Path,
    info_only: bool,
) -> Result<(), LogoError> {
    if logos.is_empty() {
        return Err(LogoError::Transport(
            "no uncompressed JPEG or BMP logos found in ROM (the default OEM logo may be stored \
             inside a compressed UEFI Firmware Volume section; try UEFITool on the saved ROM)"
                .into(),
        ));
    }

    println!("Found {} embedded logo image(s):", logos.len());
    for (idx, logo) in logos.iter().enumerate() {
        let out_path = if logos.len() == 1 {
            output.to_path_buf()
        } else {
            let stem = output
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("boot-logo");
            let parent = output.parent().unwrap_or_else(|| Path::new(""));
            parent.join(format!("{stem}_{:02}.{}", idx + 1, logo.extension()))
        };

        println!(
            "  #{:02} offset=0x{:08X} format={:?} size={}B dims={}x{} custom_slot_fit={}",
            idx + 1,
            logo.offset,
            logo.format,
            logo.bytes.len(),
            logo.dimensions.0,
            logo.dimensions.1,
            logo.fits_custom_logo_slot
        );

        if !info_only {
            fs::write(&out_path, &logo.bytes).map_err(|source| LogoError::Io {
                path: out_path.display().to_string(),
                source,
            })?;
            println!("      -> saved to '{}'", out_path.display());
        }
    }
    Ok(())
}
