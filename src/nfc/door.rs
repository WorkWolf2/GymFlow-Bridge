use anyhow::{Context, Result};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

pub fn crc16(data: &[u8], start: usize) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &val in &data[start..] {
        crc ^= val as u16;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc & 0xFFFF
}

pub fn build_gnet_command(address: u8, command_code: u8, parameters: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(7 + parameters.len());
    packet.push(0x01); // SOH
    packet.push(address);
    packet.push(command_code);
    packet.push(parameters.len() as u8);
    packet.extend_from_slice(parameters);

    let checksum = crc16(&packet, 1);
    packet.push(((checksum >> 8) & 0xFF) as u8);
    packet.push((checksum & 0xFF) as u8);

    packet
}

pub fn build_open_door_command(seconds: u8) -> Vec<u8> {
    let parameters = [0x00, seconds];
    build_gnet_command(0x00, 0x11, &parameters)
}

pub async fn open_door(
    host: &str,
    port: u16,
    seconds: u8,
    connect_timeout_ms: u64,
    read_timeout_ms: u64,
) -> Result<()> {
    let packet = build_open_door_command(seconds);
    let target = format!("{}:{}", host, port);

    tracing::info!("[DOOR] Connessione a {} per apertura porta ({}s)...", target, seconds);
    tracing::debug!("[DOOR] TX: {:02X?}", packet);

    let mut stream = timeout(
        Duration::from_millis(connect_timeout_ms),
        TcpStream::connect(&target),
    )
    .await
    .context("Timeout connessione al lettore porta ER750")?
    .context(format!("Impossibile connettersi a {}", target))?;

    stream
        .write_all(&packet)
        .await
        .context("Errore invio pacchetto comando porta")?;

    let mut buf = [0u8; 1024];
    match timeout(
        Duration::from_millis(read_timeout_ms),
        stream.read(&mut buf),
    )
    .await
    {
        Ok(Ok(n)) if n > 0 => {
            tracing::info!("[DOOR] Ricevuta risposta ER750: {:02X?}", &buf[..n]);
        }
        Ok(Ok(_)) => {
            tracing::warn!("[DOOR] ER750 ha chiuso la connessione senza dati di ritorno");
        }
        Ok(Err(e)) => {
            tracing::warn!("[DOOR] Errore lettura risposta porta: {}", e);
        }
        Err(_) => {
            tracing::debug!("[DOOR] Nessuna risposta entro il timeout lettura (normale per alcuni relay)");
        }
    }

    tracing::info!("[DOOR] Porta aperta con successo per {}s", seconds);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_crc16_open_door() {
        // Esempio ufficiale Python: per 255 s: 01 00 11 02 00 FF BC C0
        let cmd = build_open_door_command(255);
        assert_eq!(cmd, vec![0x01, 0x00, 0x11, 0x02, 0x00, 0xFF, 0xBC, 0xC0]);
    }
}
