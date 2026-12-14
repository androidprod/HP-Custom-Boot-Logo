use hp_custom_boot_logo::protocol::{
    compute_chunk_checksum, split_logo_into_blocks, ClearLogoPacket, WriteLogoPacket, BLOCK_SIZE,
    CLEAR_PACKET_SIZE, CMD_CUSTOM_LOGO, CMD_TYPE_CLEAR_LOGO_ROM, CMD_TYPE_QUERY_LOGO_ROM,
    CMD_TYPE_SET_UPDATE_IN_PROGRESS, CMD_TYPE_WRITE_LOGO_ROM, ERASED_BYTE, MAX_LOGO_SIZE,
    PACKET_VERSION, RETURN_CODE_NOT_SUPPORTED, TOTAL_BLOCKS, WRITE_PACKET_SIZE,
};
use hp_custom_boot_logo::{
    validate_logo_image, CustomLogoManager, DryRunBackend, ImageFormat, LogoError,
};

#[test]
fn erased_block_checksum_matches_32bit_wrapping_sum() {
    let block = [ERASED_BYTE; BLOCK_SIZE];
    // 1024 * 0xFFFF_FFFFu32 (wrapping) == 0u32.wrapping_sub(1024) == 0xFFFF_FC00
    assert_eq!(compute_chunk_checksum(&block), 0xFFFF_FC00);
}

#[test]
fn write_packet_layout_matches_hpbiosupdrec() {
    let mut chunk = [0u8; BLOCK_SIZE];
    chunk[0..4].copy_from_slice(&0x1122_3344u32.to_le_bytes());
    chunk[4..8].copy_from_slice(&0x0102_0304u32.to_le_bytes());

    let pkt = WriteLogoPacket::build(3, 15_890, "Admin123", &chunk).unwrap();
    let bytes = pkt.as_bytes();
    assert_eq!(bytes.len(), WRITE_PACKET_SIZE);

    // 0x00..0x02: version = 0x0100
    assert_eq!(u16::from_le_bytes([bytes[0], bytes[1]]), PACKET_VERSION);
    // 0x02..0x04: block_index = 3
    assert_eq!(u16::from_le_bytes([bytes[2], bytes[3]]), 3);
    // 0x04..0x06: total_logo_size = 15890
    assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 15_890);
    // 0x06..0x0A: checksum = 0x11223344 + 0x01020304
    let expected_csum = 0x1122_3344u32.wrapping_add(0x0102_0304);
    assert_eq!(
        u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]),
        expected_csum
    );
    // 0x0A..0x0C: password byte len = 8 chars * 2 = 16
    assert_eq!(u16::from_le_bytes([bytes[10], bytes[11]]), 16);
    // 0x0C..0x1C: "Admin123" in UTF-16LE
    let expected_pwd: Vec<u8> = "Admin123"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    assert_eq!(&bytes[0x0C..0x1C], expected_pwd.as_slice());
    assert!(bytes[0x1C..0x4C].iter().all(|&b| b == 0));
    // 0x4C..0x104C: chunk data
    assert_eq!(&bytes[0x4C..WRITE_PACKET_SIZE], &chunk[..]);
}

#[test]
fn clear_packet_layout_matches_hpbiosupdrec() {
    let pkt = ClearLogoPacket::build("Pass").unwrap();
    let bytes = pkt.as_bytes();
    assert_eq!(bytes.len(), CLEAR_PACKET_SIZE);
    assert_eq!(u16::from_le_bytes([bytes[0], bytes[1]]), PACKET_VERSION);
    assert_eq!(u16::from_le_bytes([bytes[2], bytes[3]]), 8);
    assert_eq!(&bytes[4..12], b"P\0a\0s\0s\0");
    assert!(bytes[12..68].iter().all(|&b| b == 0));
}

#[test]
fn flash_logo_writes_all_8_blocks_with_ff_padding_and_toggles_in_progress() {
    let logo = vec![0x42u8; 5_000]; // 1 full block + 904 bytes in block 1 + 6 erased blocks
    let mut mgr = CustomLogoManager::new(DryRunBackend::new());
    let report = mgr.flash_logo(&logo, "").unwrap();

    assert_eq!(report.logo_size, 5_000);
    assert_eq!(report.blocks_written, TOTAL_BLOCKS);
    assert_eq!(report.block_checksums.len(), TOTAL_BLOCKS);

    let calls = &mgr.backend().calls;
    // 1 Query + 1 SetInProgress(true) + 8 Write + 1 SetInProgress(false) = 11 calls
    assert_eq!(calls.len(), 11);

    assert_eq!(calls[0].method_name, "hpqBIOSInt4");
    assert_eq!(calls[0].command, CMD_CUSTOM_LOGO);
    assert_eq!(calls[0].command_type, CMD_TYPE_QUERY_LOGO_ROM);
    assert!(calls[0].in_data.is_empty());

    assert_eq!(calls[1].method_name, "hpqBIOSInt0");
    assert_eq!(calls[1].command_type, CMD_TYPE_SET_UPDATE_IN_PROGRESS);
    assert_eq!(calls[1].in_data, vec![1, 0, 0, 0]);

    for idx in 0..TOTAL_BLOCKS {
        let c = &calls[2 + idx];
        assert_eq!(c.method_name, "hpqBIOSInt0");
        assert_eq!(c.command, CMD_CUSTOM_LOGO);
        assert_eq!(c.command_type, CMD_TYPE_WRITE_LOGO_ROM);
        assert_eq!(c.in_data.len(), WRITE_PACKET_SIZE);
        assert_eq!(u16::from_le_bytes([c.in_data[2], c.in_data[3]]), idx as u16);
        assert_eq!(u16::from_le_bytes([c.in_data[4], c.in_data[5]]), 5_000);
    }

    // Block 1 has 904 bytes of 0x42 followed by 0xFF padding
    let block1_data = &calls[3].in_data[0x4C..];
    assert!(block1_data[..904].iter().all(|&b| b == 0x42));
    assert!(block1_data[904..].iter().all(|&b| b == ERASED_BYTE));

    // Block 7 is completely 0xFF
    let block7_data = &calls[9].in_data[0x4C..];
    assert!(block7_data.iter().all(|&b| b == ERASED_BYTE));

    assert_eq!(calls[10].command_type, CMD_TYPE_SET_UPDATE_IN_PROGRESS);
    assert_eq!(calls[10].in_data, vec![0, 0, 0, 0]);
}

#[test]
fn flash_logo_aborts_if_already_in_progress() {
    let mut backend = DryRunBackend::new();
    backend.query_response = [1, 1, 0, 0];
    let mut mgr = CustomLogoManager::new(backend);

    let err = mgr.flash_logo(&[0xFF; 16], "").unwrap_err();
    assert!(matches!(err, LogoError::InstallAlreadyInProgress));
    assert_eq!(mgr.backend().calls.len(), 1);
}

#[test]
fn flash_logo_clears_update_in_progress_even_when_write_fails() {
    let mut backend = DryRunBackend::new();
    backend.fail_on_command_type = Some((CMD_TYPE_WRITE_LOGO_ROM, 0x05));
    let mut mgr = CustomLogoManager::new(backend);

    let err = mgr.flash_logo(&[0x11; 32], "").unwrap_err();
    assert!(matches!(
        err,
        LogoError::WmiReturnError {
            command_type: CMD_TYPE_WRITE_LOGO_ROM,
            return_code: 0x05,
            ..
        }
    ));

    let calls = &mgr.backend().calls;
    // Query + SetInProgress(true) + 1 failed Write + SetInProgress(false)
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[3].command_type, CMD_TYPE_SET_UPDATE_IN_PROGRESS);
    assert_eq!(calls[3].in_data, vec![0, 0, 0, 0]);
}

#[test]
fn query_maps_return_code_4_to_not_supported() {
    let mut backend = DryRunBackend::new();
    backend.fail_on_command_type = Some((CMD_TYPE_QUERY_LOGO_ROM, RETURN_CODE_NOT_SUPPORTED));
    let mut mgr = CustomLogoManager::new(backend);

    let err = mgr.query_status().unwrap_err();
    assert!(matches!(err, LogoError::NotSupported { return_code: 4 }));
}

#[test]
fn remove_logo_sends_clear_command() {
    let mut mgr = CustomLogoManager::new(DryRunBackend::new());
    mgr.remove_logo("secret").unwrap();

    let calls = &mgr.backend().calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method_name, "hpqBIOSInt0");
    assert_eq!(calls[0].command, CMD_CUSTOM_LOGO);
    assert_eq!(calls[0].command_type, CMD_TYPE_CLEAR_LOGO_ROM);
    assert_eq!(calls[0].in_data.len(), CLEAR_PACKET_SIZE);
}

#[test]
fn rejects_oversized_logo_and_password() {
    let oversized = vec![0u8; MAX_LOGO_SIZE + 1];
    assert!(matches!(
        split_logo_into_blocks(&oversized),
        Err(LogoError::FileTooLarge { .. })
    ));

    let long_pwd = "a".repeat(33);
    assert!(matches!(
        ClearLogoPacket::build(&long_pwd),
        Err(LogoError::PasswordTooLong { .. })
    ));
}

#[test]
fn image_validation_parses_jpeg_and_bmp_dimensions() {
    // Minimal JPEG with SOF0 marker: width=1024, height=768
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
    jpeg.extend_from_slice(&768u16.to_be_bytes());
    jpeg.extend_from_slice(&1024u16.to_be_bytes());
    jpeg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);

    let info = validate_logo_image(&jpeg, false).unwrap();
    assert_eq!(info.format, ImageFormat::Jpeg);
    assert_eq!(info.dimensions, Some((1024, 768)));

    // Oversized JPEG (1920x1080) fails without --force, succeeds with --force
    let mut big_jpeg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
    big_jpeg.extend_from_slice(&1080u16.to_be_bytes());
    big_jpeg.extend_from_slice(&1920u16.to_be_bytes());
    big_jpeg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xD9]);

    assert!(matches!(
        validate_logo_image(&big_jpeg, false),
        Err(LogoError::ImageValidation(_))
    ));
    assert!(validate_logo_image(&big_jpeg, true).is_ok());

    // Minimal BMP header: 640x480
    let mut bmp = vec![0u8; 54];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[18..22].copy_from_slice(&640i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&480i32.to_le_bytes());
    let bmp_info = validate_logo_image(&bmp, false).unwrap();
    assert_eq!(bmp_info.format, ImageFormat::Bmp);
    assert_eq!(bmp_info.dimensions, Some((640, 480)));
}

#[test]
fn linux_wmi_wire_encoding_and_decoding_matches_hp_wmi() {
    use hp_custom_boot_logo::protocol::{
        decode_bios_return, encode_bios_args, encode_wmi_method_id, WMI_SIGNATURE,
    };

    assert_eq!(encode_wmi_method_id(0).unwrap(), 1);
    assert_eq!(encode_wmi_method_id(4).unwrap(), 2);
    assert_eq!(encode_wmi_method_id(128).unwrap(), 3);
    assert_eq!(encode_wmi_method_id(1024).unwrap(), 4);
    assert_eq!(encode_wmi_method_id(4096).unwrap(), 5);
    assert!(encode_wmi_method_id(4097).is_err());

    let args = encode_bios_args(CMD_CUSTOM_LOGO, CMD_TYPE_SET_UPDATE_IN_PROGRESS, &[1, 0, 0, 0]);
    assert_eq!(args.len(), 20);
    assert_eq!(&args[0..4], &WMI_SIGNATURE);
    assert_eq!(u32::from_le_bytes(args[4..8].try_into().unwrap()), CMD_CUSTOM_LOGO);
    assert_eq!(
        u32::from_le_bytes(args[8..12].try_into().unwrap()),
        CMD_TYPE_SET_UPDATE_IN_PROGRESS
    );
    assert_eq!(u32::from_le_bytes(args[12..16].try_into().unwrap()), 4);
    assert_eq!(&args[16..20], &[1, 0, 0, 0]);

    let raw_ret = [0u8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0];
    let (rc, data) = decode_bios_return(&raw_ret, 4).unwrap();
    assert_eq!(rc, 0);
    assert_eq!(data, vec![1, 0, 0, 0]);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_acpi_call_formatting_parsing_and_sysfs_discovery() {
    use hp_custom_boot_logo::backend::linux_wmi::{
        discover_hp_wmi_acpi_method_in, format_acpi_call_command, parse_acpi_call_output,
    };

    let cmd = format_acpi_call_command(r"\_SB_.WMID.WMAA", 2, &[0x53, 0x45, 0x43, 0x55]);
    assert_eq!(cmd, r"\_SB_.WMID.WMAA 0x0 0x2 b53454355");

    let parsed = parse_acpi_call_output("{0x00, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00}\0\n")
        .unwrap();
    assert_eq!(parsed, vec![0, 0, 0, 0, 4, 0, 0, 0]);
    assert!(parse_acpi_call_output("Error: AE_NOT_FOUND\0").is_err());

    // Mock sysfs directory for HPWMI_BIOS_GUID
    let tmp = std::env::temp_dir().join(format!(
        "hp-logo-sysfs-test-{}",
        std::process::id()
    ));
    let dev = tmp.join("5FB7F034-2C63-45e9-BE91-3D44E2C707E4");
    let phys = dev.join("physical_node");
    std::fs::create_dir_all(&phys).unwrap();
    std::fs::write(dev.join("object_id"), "AA\n").unwrap();
    std::fs::write(phys.join("path"), "\\_SB_.WMID\n").unwrap();

    let method = discover_hp_wmi_acpi_method_in(&tmp).unwrap();
    assert_eq!(method, r"\_SB_.WMID.WMAA");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn bgrt_sysfs_and_raw_acpi_table_parsing() {
    use hp_custom_boot_logo::{parse_raw_acpi_bgrt_table, read_bgrt_from_sysfs};

    // 1. Raw 56-byte ACPI BGRT table
    let mut table = [0u8; 56];
    table[0..4].copy_from_slice(b"BGRT");
    table[36..38].copy_from_slice(&1u16.to_le_bytes()); // version
    table[38] = 1; // status = valid
    table[39] = 0; // image_type = BMP
    table[40..48].copy_from_slice(&0x0000_0000_7A12_3000u64.to_le_bytes());
    table[48..52].copy_from_slice(&760u32.to_le_bytes()); // x_offset
    table[52..56].copy_from_slice(&340u32.to_le_bytes()); // y_offset

    let info = parse_raw_acpi_bgrt_table(&table).unwrap();
    assert_eq!(info.version, 1);
    assert_eq!(info.status, 1);
    assert_eq!(info.image_type, 0);
    assert_eq!(info.image_address, Some(0x7A12_3000));
    assert_eq!(info.x_offset, 760);
    assert_eq!(info.y_offset, 340);

    // 2. Mock Linux /sys/firmware/acpi/bgrt directory
    let tmp = std::env::temp_dir().join(format!("hp-logo-bgrt-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let mut bmp = vec![0u8; 54];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[18..22].copy_from_slice(&400i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&300i32.to_le_bytes());
    std::fs::write(tmp.join("image"), &bmp).unwrap();
    std::fs::write(tmp.join("version"), "1\n").unwrap();
    std::fs::write(tmp.join("status"), "1\n").unwrap();
    std::fs::write(tmp.join("type"), "0\n").unwrap();
    std::fs::write(tmp.join("xoffset"), "760\n").unwrap();
    std::fs::write(tmp.join("yoffset"), "340\n").unwrap();

    let logo = read_bgrt_from_sysfs(&tmp).unwrap();
    assert_eq!(logo.image_info.format, ImageFormat::Bmp);
    assert_eq!(logo.image_info.dimensions, Some((400, 300)));
    assert_eq!(logo.info.x_offset, 760);
    assert_eq!(logo.info.y_offset, 340);
    assert_eq!(logo.image_bytes, bmp);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn wmi_flash_rom_packets_and_embedded_logo_carving() {
    use hp_custom_boot_logo::extract_embedded_logos;
    use hp_custom_boot_logo::protocol::{
        FlashRomInfo, QueryFlashRomPacket, ReadFlashRomPacket, QUERY_FLASH_ROM_PACKET_SIZE,
        READ_FLASH_ROM_PACKET_SIZE,
    };

    let q = QueryFlashRomPacket::build("Admin").unwrap();
    assert_eq!(q.as_bytes().len(), QUERY_FLASH_ROM_PACKET_SIZE);
    assert_eq!(u16::from_le_bytes([q.as_bytes()[0], q.as_bytes()[1]]), 10);

    let r = ReadFlashRomPacket::build(0x0001, 4096, 0x2000, "Admin").unwrap();
    assert_eq!(r.as_bytes().len(), READ_FLASH_ROM_PACKET_SIZE);
    assert_eq!(u16::from_le_bytes([r.as_bytes()[0], r.as_bytes()[1]]), 0x0001);
    assert_eq!(u32::from_le_bytes(r.as_bytes()[2..6].try_into().unwrap()), 4096);
    assert_eq!(u32::from_le_bytes(r.as_bytes()[6..10].try_into().unwrap()), 0x2000);
    assert_eq!(u16::from_le_bytes([r.as_bytes()[10], r.as_bytes()[11]]), 10);

    let info_bytes = [0x00, 0x00, 0x80, 0x00, 0x00, 0x10, 0x00, 0x00, 0x02, 0x00];
    let info = FlashRomInfo::from_bytes(&info_bytes).unwrap();
    assert_eq!(info.rom_size, 0x0080_0000);
    assert_eq!(info.chunk_size, 4096);
    assert_eq!(info.rom_handle, 2);

    // Build a synthetic ROM containing noise + a valid JPEG + a valid BMP
    let mut rom = vec![0xFFu8; 512];
    let jpeg_offset = rom.len();
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
    jpeg.extend_from_slice(&768u16.to_be_bytes());
    jpeg.extend_from_slice(&1024u16.to_be_bytes());
    jpeg.extend_from_slice(&[0x03, 0x01, 0x11, 0x00, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
    jpeg.extend_from_slice(&vec![0x55u8; 300]);
    jpeg.extend_from_slice(&[0xFF, 0xD9]);
    rom.extend_from_slice(&jpeg);

    rom.extend_from_slice(&[0x00u8; 128]);
    let bmp_offset = rom.len();
    let mut bmp = vec![0u8; 512];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&512u32.to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&320i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&240i32.to_le_bytes());
    bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
    bmp[28..30].copy_from_slice(&24u16.to_le_bytes());
    rom.extend_from_slice(&bmp);

    let extracted = extract_embedded_logos(&rom);
    assert_eq!(extracted.len(), 2);
    assert_eq!(extracted[0].offset, jpeg_offset);
    assert_eq!(extracted[0].format, ImageFormat::Jpeg);
    assert_eq!(extracted[0].dimensions, (1024, 768));
    assert!(extracted[0].fits_custom_logo_slot);

    assert_eq!(extracted[1].offset, bmp_offset);
    assert_eq!(extracted[1].format, ImageFormat::Bmp);
    assert_eq!(extracted[1].dimensions, (320, 240));
    assert!(extracted[1].fits_custom_logo_slot);
}
