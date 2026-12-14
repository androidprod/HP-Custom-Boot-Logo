# HP-Custom-Boot-Logo (Rust)

Rust reimplementation of the custom boot logo functionality (`HPBIOSUPDREC.exe -e <image.jpg>`) from [M3C-Owx/HP-Custom-Boot-Logo](https://github.com/M3C-Owx/HP-Custom-Boot-Logo), derived by reverse engineering `HPBIOSUPDREC.exe` (`HPBiosUpdate::CustomLogo` and `HP::Shared::ChpqWmiBiosInterface`).

## Reverse-Engineered Protocol Summary

`HPBIOSUPDREC.exe` flashes and clears HP enterprise custom boot logos via Windows WMI (`\\.\root\wmi`, class `hpqBIntM`, input object `hpqBDataIn`, signature `"SECU"`, ACPI WMI GUID `5FB7F034-2C63-45e9-BE91-3D44E2C707E4`):

| Operation | WMI Method | `Command` | `CommandType` | Input Size | Output Size |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `QueryLogoRom` | `hpqBIOSInt4` | `0x20001` | `0x09` | `0` | `4` (`[logo_present, update_in_progress, _, _]`) |
| `SetUpdateInProgress` | `hpqBIOSInt0` | `0x20001` | `0x0A` | `4` (`[flag, 0, 0, 0]`) | `0` |
| `WriteLogoRom` | `hpqBIOSInt0` | `0x20001` | `0x0B` | `0x104C` (4,172 bytes) | `0` |
| `ClearLogoRom` | `hpqBIOSInt0` | `0x20001` | `0x0C` | `0x44` (68 bytes) | `0` |

### `WriteLogoRom` Payload Layout (`0x104C` bytes, little-endian)

- `0x00..0x02`: `u16` version (`0x0100`)
- `0x02..0x04`: `u16` block index (`0..7`; all 8 x 4 KiB blocks are always written)
- `0x04..0x06`: `u16` total logo file size in bytes (`<= 0x8000` / 32,768 bytes)
- `0x06..0x0A`: `u32` wrapping 32-bit sum of all 1,024 little-endian `u32` words in the 4 KiB chunk
- `0x0A..0x0C`: `u16` BIOS admin password byte length (`utf16_len * 2`, max 64 bytes)
- `0x0C..0x4C`: `[u8; 64]` BIOS admin password in UTF-16LE (zero-padded, scrubbed after use)
- `0x4C..0x104C`: `[u8; 4096]` logo chunk bytes (unused tail and remaining blocks padded with `0xFF`)

### `ClearLogoRom` Payload Layout (`0x44` bytes, little-endian)

- `0x00..0x02`: `u16` version (`0x0100`)
- `0x02..0x04`: `u16` BIOS admin password byte length (`utf16_len * 2`, max 64 bytes)
- `0x04..0x44`: `[u8; 64]` BIOS admin password in UTF-16LE (zero-padded, scrubbed after use)

## Usage

```bash
# Compatible shorthand with HPBIOSUPDREC.exe -e
hp-custom-boot-logo -e logo.jpg

# Explicit subcommands
hp-custom-boot-logo query
hp-custom-boot-logo flash logo.jpg
hp-custom-boot-logo remove
hp-custom-boot-logo dump current-logo.bmp   # Extract active UEFI boot logo (default HP logo or custom logo) via ACPI BGRT

# With BIOS administrator password
hp-custom-boot-logo -p "MyBiosPassword" flash logo.jpg

# Dry-run on any OS (validates image and prints WMI call sequence & checksums)
hp-custom-boot-logo --dry-run -e logo.jpg
```

> **Platform Support**:
> - **Windows**: Uses native Windows WMI (`\\.\root\wmi`, `hpqBIntM`) directly. Run as Administrator.
> - **Linux**: Uses HP BIOS ACPI WMI (`5FB7F034-2C63-45e9-BE91-3D44E2C707E4`) via either:
>   1. **Recommended** — the included `linux-kmod/hp_custom_logo_wmi.ko` helper module (`/dev/hp-custom-logo`), which invokes the kernel's `wmi_evaluate_method()` directly with full support for 4,172-byte `WriteLogoRom` payloads:
>      ```bash
>      make -C linux-kmod
>      sudo insmod linux-kmod/hp_custom_logo_wmi.ko
>      sudo ./target/release/hp-custom-boot-logo -e logo.jpg
>      ```
>   2. **Fallback** — `acpi_call` (`/proc/acpi/call`), auto-discovering the ACPI `WMxx` method from `/sys/bus/wmi/devices/5FB7F034-2C63-45e9-BE91-3D44E2C707E4` (or override with `--acpi-method \_SB_.WMID.WMAA`). Note: stock `acpi_call` has a 4 KiB input limit, which works for `query` and `remove` but requires `hp_custom_logo_wmi.ko` (or a patched `acpi_call` buffer >= 10 KiB) for `flash`.
> - **Any OS**: `--dry-run` validates images and prints the full WMI sequence and block checksums without touching hardware.
