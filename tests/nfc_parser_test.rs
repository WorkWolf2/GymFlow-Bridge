use gymflow_bridge::nfc::door::{build_open_door_command, crc16};
use gymflow_bridge::nfc::parser::{is_rfid_event, normalize_tag, parse_er750_event, ER750_EVENT_PACKET_SIZE};

#[test]
fn test_tag_normalization() {
    assert_eq!(normalize_tag("ab:cd:12:34"), "ABCD1234");
    assert_eq!(normalize_tag("  04-A1-B2-C3-D4-E5  "), "04A1B2C3D4E5");
    assert_eq!(normalize_tag("xyz!@#123"), "123");
}

#[test]
fn test_er750_crc16_and_door_command() {
    // Comando apertura porta ufficiale ER750 per 255s:
    // SOH (01), Addr (00), Cmd (11), Len (02), Data (00 FF), CRC (BC C0)
    let cmd = build_open_door_command(255);
    assert_eq!(cmd, vec![0x01, 0x00, 0x11, 0x02, 0x00, 0xFF, 0xBC, 0xC0]);

    // Test apertura 3 secondi (totale 8 byte: SOH + Addr + Cmd + Len + Data(2) + CRC(2))
    let cmd3 = build_open_door_command(3);
    assert_eq!(cmd3.len(), 8);
    assert_eq!(cmd3[0], 0x01);
    assert_eq!(cmd3[1], 0x00);
    assert_eq!(cmd3[2], 0x11);
    assert_eq!(cmd3[3], 0x02);
    assert_eq!(cmd3[4], 0x00);
    assert_eq!(cmd3[5], 0x03);
    let crc = crc16(&cmd3[..cmd3.len() - 2], 1);
    assert_eq!(cmd3[6], ((crc >> 8) & 0xFF) as u8);
    assert_eq!(cmd3[7], (crc & 0xFF) as u8);
}

#[test]
fn test_parse_er750_event_packet() {
    let mut packet = vec![0u8; ER750_EVENT_PACKET_SIZE];
    // Time bytes [0..4]
    packet[0] = 0x60;
    // Data type: 1 (MIFARE)
    packet[4] = 1;
    // Data size: 4 bytes UID
    packet[5] = 4;
    // UID bytes in data buffer [6..22]
    packet[6] = 0xDE;
    packet[7] = 0xAD;
    packet[8] = 0xBE;
    packet[9] = 0xEF;

    // Device name [22..38]
    let dev_name = b"TORNELLO_1\0";
    packet[22..22 + dev_name.len()].copy_from_slice(dev_name);

    let parsed = parse_er750_event(&packet).expect("Valid event packet");
    assert_eq!(parsed.data_type, 1);
    assert_eq!(parsed.data_type_name, "MIFARE_UID");
    assert_eq!(parsed.tag_uid, "DEADBEEF");
    assert_eq!(parsed.device_name, "TORNELLO_1");
    assert!(is_rfid_event(parsed.data_type));
}
