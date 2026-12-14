use crate::backend::BiosWmiBackend;
use crate::error::LogoError;
use crate::protocol::{
    build_set_update_in_progress_payload, split_logo_into_blocks, ClearLogoPacket, FlashRomInfo,
    LogoRomStatus, QueryFlashRomPacket, ReadFlashRomPacket, WriteLogoPacket, CMD_CUSTOM_LOGO,
    CMD_TYPE_CLEAR_LOGO_ROM, CMD_TYPE_QUERY_FLASH_ROM, CMD_TYPE_QUERY_LOGO_ROM,
    CMD_TYPE_READ_FLASH_ROM, CMD_TYPE_SET_UPDATE_IN_PROGRESS, CMD_TYPE_WRITE_LOGO_ROM,
    QUERY_FLASH_ROM_OUT_SIZE, RETURN_CODE_NOT_SUPPORTED, RETURN_CODE_SUCCESS, TOTAL_BLOCKS,
};

/// Summary of a completed logo flash operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashReport {
    pub logo_size: usize,
    pub blocks_written: usize,
    pub block_checksums: Vec<u32>,
}

/// High-level manager implementing `HPBiosUpdate::CustomLogo` from `HPBIOSUPDREC.exe`.
pub struct CustomLogoManager<B: BiosWmiBackend> {
    backend: B,
}

impl<B: BiosWmiBackend> CustomLogoManager<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn into_backend(self) -> B {
        self.backend
    }

    /// Mirrors `HPBiosUpdate::CustomLogo::QueryLogoRom` (`0x00442cc0`).
    pub fn query_status(&mut self) -> Result<LogoRomStatus, LogoError> {
        let resp = self
            .backend
            .execute(CMD_CUSTOM_LOGO, CMD_TYPE_QUERY_LOGO_ROM, &[], 4)?;

        if resp.return_code == RETURN_CODE_NOT_SUPPORTED {
            return Err(LogoError::NotSupported {
                return_code: resp.return_code,
            });
        }
        if resp.return_code != RETURN_CODE_SUCCESS {
            return Err(LogoError::WmiReturnError {
                command: CMD_CUSTOM_LOGO,
                command_type: CMD_TYPE_QUERY_LOGO_ROM,
                return_code: resp.return_code,
            });
        }

        LogoRomStatus::from_bytes(&resp.data)
    }

    /// Mirrors `HPBiosUpdate::CustomLogo::SetUpdateInProgress` (`0x00442ea0`).
    pub fn set_update_in_progress(&mut self, in_progress: bool) -> Result<(), LogoError> {
        let payload = build_set_update_in_progress_payload(in_progress);
        let resp = self.backend.execute(
            CMD_CUSTOM_LOGO,
            CMD_TYPE_SET_UPDATE_IN_PROGRESS,
            &payload,
            0,
        )?;
        if resp.return_code != RETURN_CODE_SUCCESS {
            return Err(LogoError::WmiReturnError {
                command: CMD_CUSTOM_LOGO,
                command_type: CMD_TYPE_SET_UPDATE_IN_PROGRESS,
                return_code: resp.return_code,
            });
        }
        Ok(())
    }

    /// Mirrors `HPBiosUpdate::CustomLogo::FlashLogoRom` (`0x004424c0`).
    ///
    /// Sequence:
    /// 1. `QueryLogoRom` — verifies feature support and that no install is already in progress.
    /// 2. Splits logo bytes into 8 x 4 KiB blocks (`0xFF`-padded).
    /// 3. `SetUpdateInProgress(true)`.
    /// 4. `WriteLogoRom` for blocks `0..8`.
    /// 5. `SetUpdateInProgress(false)` (always attempted even if a block write fails).
    pub fn flash_logo(
        &mut self,
        logo_bytes: &[u8],
        password: &str,
    ) -> Result<FlashReport, LogoError> {
        let status = self.query_status()?;
        if status.update_in_progress {
            return Err(LogoError::InstallAlreadyInProgress);
        }

        let blocks = split_logo_into_blocks(logo_bytes)?;
        let total_size = logo_bytes.len() as u16;

        self.set_update_in_progress(true)?;

        let mut checksums = Vec::with_capacity(TOTAL_BLOCKS);
        let mut write_err: Option<LogoError> = None;

        for (idx, block) in blocks.iter().enumerate() {
            match WriteLogoPacket::build(idx as u16, total_size, password, block) {
                Ok(packet) => {
                    checksums.push(packet.checksum());
                    match self.backend.execute(
                        CMD_CUSTOM_LOGO,
                        CMD_TYPE_WRITE_LOGO_ROM,
                        packet.as_bytes(),
                        0,
                    ) {
                        Ok(resp) if resp.return_code == RETURN_CODE_SUCCESS => {}
                        Ok(resp) => {
                            write_err = Some(LogoError::WmiReturnError {
                                command: CMD_CUSTOM_LOGO,
                                command_type: CMD_TYPE_WRITE_LOGO_ROM,
                                return_code: resp.return_code,
                            });
                            break;
                        }
                        Err(err) => {
                            write_err = Some(err);
                            break;
                        }
                    }
                }
                Err(err) => {
                    write_err = Some(err);
                    break;
                }
            }
        }

        // Always clear Update-In-Progress flag, matching HPBIOSUPDREC.exe (0x442828).
        let clear_res = self.set_update_in_progress(false);

        if let Some(err) = write_err {
            return Err(err);
        }
        clear_res?;

        Ok(FlashReport {
            logo_size: logo_bytes.len(),
            blocks_written: blocks.len(),
            block_checksums: checksums,
        })
    }

    /// Mirrors `HPBiosUpdate::CustomLogo::RemoveLogoRom` / `ClearLogoRom` (`0x00442940`, `0x004431a0`).
    pub fn remove_logo(&mut self, password: &str) -> Result<(), LogoError> {
        let packet = ClearLogoPacket::build(password)?;
        let resp = self.backend.execute(
            CMD_CUSTOM_LOGO,
            CMD_TYPE_CLEAR_LOGO_ROM,
            packet.as_bytes(),
            0,
        )?;
        if resp.return_code != RETURN_CODE_SUCCESS {
            return Err(LogoError::WmiReturnError {
                command: CMD_CUSTOM_LOGO,
                command_type: CMD_TYPE_CLEAR_LOGO_ROM,
                return_code: resp.return_code,
            });
        }
        Ok(())
    }

    /// Mirrors `HPBiosUpdate::WmiFlash::QueryFlashROM` (`0x00427d00`).
    pub fn query_flash_rom(&mut self, password: &str) -> Result<FlashRomInfo, LogoError> {
        let packet = QueryFlashRomPacket::build(password)?;
        let resp = self.backend.execute(
            CMD_CUSTOM_LOGO,
            CMD_TYPE_QUERY_FLASH_ROM,
            packet.as_bytes(),
            QUERY_FLASH_ROM_OUT_SIZE,
        )?;
        if resp.return_code == RETURN_CODE_NOT_SUPPORTED {
            return Err(LogoError::NotSupported {
                return_code: resp.return_code,
            });
        }
        if resp.return_code != RETURN_CODE_SUCCESS {
            return Err(LogoError::WmiReturnError {
                command: CMD_CUSTOM_LOGO,
                command_type: CMD_TYPE_QUERY_FLASH_ROM,
                return_code: resp.return_code,
            });
        }
        FlashRomInfo::from_bytes(&resp.data)
    }

    /// Mirrors `HPBiosUpdate::WmiFlash::ReadFlashRom` (`0x00427f20`), reading the BIOS flash ROM
    /// in chunks reported by `QueryFlashROM`.
    pub fn read_flash_rom(&mut self, password: &str) -> Result<(FlashRomInfo, Vec<u8>), LogoError> {
        let info = self.query_flash_rom(password)?;
        if info.rom_size == 0 || info.chunk_size == 0 {
            return Err(LogoError::Transport(format!(
                "QueryFlashROM returned invalid geometry: rom_size={}, chunk_size={}",
                info.rom_size, info.chunk_size
            )));
        }
        let mut rom = Vec::with_capacity(info.rom_size as usize);
        let mut offset = 0u32;
        while offset < info.rom_size {
            let packet =
                ReadFlashRomPacket::build(info.rom_handle, info.chunk_size, offset, password)?;
            let resp = self.backend.execute(
                CMD_CUSTOM_LOGO,
                CMD_TYPE_READ_FLASH_ROM,
                packet.as_bytes(),
                info.chunk_size as usize,
            )?;
            if resp.return_code != RETURN_CODE_SUCCESS {
                return Err(LogoError::WmiReturnError {
                    command: CMD_CUSTOM_LOGO,
                    command_type: CMD_TYPE_READ_FLASH_ROM,
                    return_code: resp.return_code,
                });
            }
            let remaining = (info.rom_size - offset) as usize;
            let take = resp.data.len().min(remaining);
            rom.extend_from_slice(&resp.data[..take]);
            offset = offset.saturating_add(info.chunk_size);
        }
        Ok((info, rom))
    }
}
