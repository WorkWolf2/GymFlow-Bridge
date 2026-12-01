pub const ER750_EVENT_PACKET_SIZE: usize = 42;

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Er750Event {
    pub data_type: u8,
    pub data_type_name: &'static str,
    pub data_size: u8,
    pub tag_uid: String,
    pub device_name: String,
    pub raw: Vec<u8>,
}

pub fn normalize_tag(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn parse_er750_event(packet: &[u8]) -> Result<Er750Event, String> {
    if packet.len() < ER750_EVENT_PACKET_SIZE {
        return Err(format!(
            "Pacchetto ER750 troppo corto: {} byte, attesi almeno {}",
            packet.len(),
            ER750_EVENT_PACKET_SIZE
        ));
    }

    let data_type = packet[4];
    let data_size = packet[5];

    if data_size > 16 {
        return Err(format!("Data size ER750 non valido: {}", data_size));
    }

    let data_buffer = &packet[6..22];
    let uid_bytes = &data_buffer[..data_size as usize];
    let tag_uid = hex_encode(uid_bytes);

    let device_name_raw = &packet[22..38];
    // Split al primo null byte o prendi tutta la stringa se non c'è null byte
    let null_pos = device_name_raw.iter().position(|&b| b == 0).unwrap_or(device_name_raw.len());
    let device_name = String::from_utf8_lossy(&device_name_raw[..null_pos])
        .trim()
        .to_string();

    let data_type_name = match data_type {
        1 => "MIFARE_UID",
        2 => "DESFIRE_UID",
        3 => "125K_UID",
        4 => "MIFARE_SECTOR",
        5 => "DESFIRE_APP",
        6 => "PIN_CODE",
        7 => "FINGERPRINT",
        8 => "ULTRALIGHT_UID",
        _ => "UNKNOWN_UID",
    };

    Ok(Er750Event {
        data_type,
        data_type_name,
        data_size,
        tag_uid,
        device_name,
        raw: packet[..ER750_EVENT_PACKET_SIZE].to_vec(),
    })
}

pub fn is_rfid_event(data_type: u8) -> bool {
    matches!(data_type, 1 | 2 | 3 | 8 | 9)
}

fn hex_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push_str(&format!("{:02X}", b));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_tag() {
        assert_eq!(normalize_tag("ab:cd:12:34"), "ABCD1234");
        assert_eq!(normalize_tag("  04-A1-B2-C3  "), "04A1B2C3");
    }
}
