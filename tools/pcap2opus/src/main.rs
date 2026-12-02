//! Extracts the WO Mic audio packets from a capture and writes an .opus (Ogg Opus) file.
//!
//! Usage:
//!   tshark -r capture.pcapng -Y udp -T fields -e data.data > packets.txt
//!   pcap2opus packets.txt output.opus
//!
//! Observed format of each UDP datagram (see docs/womic-protocol.md):
//!   [0]      0x04        type
//!   [1]      0x00
//!   [2..4]   u16 BE      length of the rest
//!   [4..6]   u16 BE      sequence
//!   [6..10]  u32 BE      timestamp (ms)
//!   [10]     0x05        unknown
//!   [11..]   Opus packet (TOC 0xF8 = CELT fullband, 20 ms, mono)

use std::collections::BTreeMap;
use std::{env, fs};

const SAMPLES_PER_PACKET: u64 = 960; // 20 ms at 48 kHz

fn ogg_crc(data: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
        }
    }
    crc
}

fn ogg_page(packet: &[u8], granule: u64, serial: u32, seq: u32, flags: u8) -> Vec<u8> {
    let mut lacing = vec![255u8; packet.len() / 255];
    lacing.push((packet.len() % 255) as u8);

    let mut page = Vec::with_capacity(27 + lacing.len() + packet.len());
    page.extend_from_slice(b"OggS");
    page.push(0); // version
    page.push(flags);
    page.extend_from_slice(&granule.to_le_bytes());
    page.extend_from_slice(&serial.to_le_bytes());
    page.extend_from_slice(&seq.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes()); // CRC, filled in below
    page.push(lacing.len() as u8);
    page.extend_from_slice(&lacing);
    page.extend_from_slice(packet);

    let crc = ogg_crc(&page);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    page
}

fn hex_to_bytes(s: &str) -> Option<Vec<u8>> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: pcap2opus <packets.txt> <output.opus>");
        std::process::exit(2);
    }

    let text = fs::read_to_string(&args[1]).expect("could not read the input");
    let mut packets: BTreeMap<u16, Vec<u8>> = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(raw) = hex_to_bytes(line) else { continue };
        if raw.len() < 12 || raw[0] != 0x04 {
            continue;
        }
        let seq = u16::from_be_bytes([raw[4], raw[5]]);
        packets.insert(seq, raw[11..].to_vec());
    }
    if packets.is_empty() {
        eprintln!("no audio packets found");
        std::process::exit(1);
    }

    let serial = 0x574F_4D49;
    let mut head = b"OpusHead".to_vec();
    head.push(1); // version
    head.push(1); // channels
    head.extend_from_slice(&312u16.to_le_bytes()); // pre-skip
    head.extend_from_slice(&48_000u32.to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes()); // gain
    head.push(0); // mapping family

    let vendor = b"pcap2opus";
    let mut tags = b"OpusTags".to_vec();
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());

    let mut out = ogg_page(&head, 0, serial, 0, 0x02);
    out.extend(ogg_page(&tags, 0, serial, 1, 0));

    let total = packets.len();
    let mut granule = 0u64;
    for (i, payload) in packets.values().enumerate() {
        granule += SAMPLES_PER_PACKET;
        let flags = if i == total - 1 { 0x04 } else { 0 };
        out.extend(ogg_page(payload, granule, serial, i as u32 + 2, flags));
    }
    fs::write(&args[2], out).expect("could not write the output");

    let first = packets.keys().next().unwrap();
    let last = packets.keys().last().unwrap();
    let mut tocs: Vec<u8> = packets.values().map(|p| p[0]).collect();
    tocs.sort_unstable();
    tocs.dedup();
    println!(
        "{total} packets, seq {first}..{last}, TOCs={tocs:02x?}, duration={:.2}s -> {}",
        granule as f64 / 48_000.0,
        args[2]
    );
}
