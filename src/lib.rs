pub mod backend;
pub mod bgrt;
pub mod error;
pub mod image_check;
pub mod logo;
pub mod protocol;
pub mod rom_extract;

pub use backend::{open_native_backend, BiosWmiBackend, DryRunBackend, RecordedCall, WmiResponse};
pub use bgrt::{parse_raw_acpi_bgrt_table, read_bgrt_from_sysfs, BgrtInfo, BgrtLogo};
pub use error::LogoError;
pub use image_check::{inspect_image, validate_logo_image, ImageFormat, ImageInfo};
pub use logo::{CustomLogoManager, FlashReport};
pub use protocol::{FlashRomInfo, LogoRomStatus};
pub use rom_extract::{extract_embedded_logos, ExtractedLogo};
