//! Formato dos pacotes do WO Mic. Especificacao em `docs/protocolo-womic.md`.

/// Pacote de audio recebido por UDP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioPacket<'a> {
    pub seq: u16,
    pub timestamp_ms: u32,
    /// Pacote Opus (TOC 0xF8: CELT fullband, 20 ms, mono).
    pub opus: &'a [u8],
}

const AUDIO_TYPE: u8 = 0x04;
const AUDIO_HEADER_LEN: usize = 11;

/// Interpreta um datagrama UDP de audio. Retorna `None` se nao tiver o formato esperado.
pub fn parse_audio(datagram: &[u8]) -> Option<AudioPacket<'_>> {
    if datagram.len() <= AUDIO_HEADER_LEN || datagram[0] != AUDIO_TYPE {
        return None;
    }
    let declared = u16::from_be_bytes([datagram[2], datagram[3]]) as usize;
    if declared != datagram.len() - 4 {
        return None;
    }
    Some(AudioPacket {
        seq: u16::from_be_bytes([datagram[4], datagram[5]]),
        timestamp_ms: u32::from_be_bytes([datagram[6], datagram[7], datagram[8], datagram[9]]),
        opus: &datagram[AUDIO_HEADER_LEN..],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_captured_packet_header() {
        // Primeiros bytes do pacote seq 1 da captura womic_wifi_01, com payload encurtado.
        let mut d = vec![0x04, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x01, 0xa2, 0x05, 0xf8, 0x67, 0x86];
        let len = (d.len() - 4) as u16;
        d[2..4].copy_from_slice(&len.to_be_bytes());
        let p = parse_audio(&d).unwrap();
        assert_eq!(p.seq, 1);
        assert_eq!(p.timestamp_ms, 0x1a2);
        assert_eq!(p.opus, &[0xf8, 0x67, 0x86]);
    }

    #[test]
    fn rejects_wrong_type_and_length() {
        assert!(parse_audio(&[0x05; 20]).is_none());
        let mut d = vec![0x04, 0x00, 0x00, 0xff, 0, 0, 0, 0, 0, 0, 0x05, 0xf8];
        assert!(parse_audio(&d).is_none());
        d[3] = (d.len() - 4) as u8;
        assert!(parse_audio(&d).is_some());
    }
}
