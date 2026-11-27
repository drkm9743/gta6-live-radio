//! radioindex: hashes every Opus packet of one radio station in your own
//! `audio.rpf`, for VIcious' live radio (`VICTORY_LIVE_RADIO_INDEX`).
//!
//!   radioindex --list
//!   radioindex <audio.rpf> <station id> <out file>
//!   radioindex find <audio.rpf> <hex bytes>        (which AWC holds these bytes)
//!   radioindex add <audio.rpf> <index file> <awc offset>[,<awc offset>...]
//!
//! Station ids and clip offsets come from SixFM's `app_stations.json`.

use radio_core::awc::{self, Awc};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;

const MIN_PACKET: usize = 24; // same as the layer's live_radio::MIN_PACKET

fn fnv64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn stations_json() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let candidates = [
        PathBuf::from(r"E:\SixFM\src-tauri\data\app_stations.json"),
        exe.parent().map(|p| p.join("app_stations.json")).unwrap_or_default(),
    ];
    candidates.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("app_stations.json"))
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("find") if args.len() == 3 => return find(&args[1], &args[2]),
        Some("add") if args.len() == 4 => return add(&args[1], &args[2], &args[3]),
        _ => {}
    }
    let json_path = std::env::var("RADIOINDEX_STATIONS").map(PathBuf::from).unwrap_or_else(|_| stations_json());
    let text = std::fs::read_to_string(&json_path).map_err(|e| format!("{}: {e}", json_path.display()))?;
    let doc: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let stations = doc["stations"].as_object().ok_or("no \"stations\" in the json")?;

    if args.first().map(String::as_str) == Some("--list") || args.len() != 3 {
        println!("stations ({}):", json_path.display());
        for (id, s) in stations {
            let clips: usize = s["pools"].as_object().map_or(0, |p| p.values().filter_map(|v| v.as_array()).map(Vec::len).sum());
            println!("  {id:30} {:28} clips={clips}", s["display_name"].as_str().unwrap_or(""));
        }
        if args.len() != 3 {
            println!("\nusage: radioindex <audio.rpf> <station id> <out file>");
            println!("       radioindex find <audio.rpf> <hex bytes>          which AWC holds these bytes");
            println!("       radioindex add <audio.rpf> <index> <awc offset>[,...]  add whole AWC banks to an index");
        }
        return Ok(());
    }
    let (rpf, id, out) = (&args[0], &args[1], &args[2]);
    let station = stations.get(id).ok_or_else(|| format!("no station {id} (see --list)"))?;
    let mut offsets: Vec<u64> = station["pools"]
        .as_object()
        .ok_or("station has no pools")?
        .values()
        .filter_map(|v| v.as_array())
        .flatten()
        .filter_map(|c| c["awc_offset"].as_u64())
        .collect();
    offsets.sort_unstable();
    offsets.dedup();

    let mut f = File::open(rpf).map_err(|e| format!("{rpf}: {e}"))?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let mut counts: HashMap<u64, u32> = HashMap::new();
    let (mut ok, mut failed, mut packets) = (0usize, 0usize, 0u64);
    for (i, &off) in offsets.iter().enumerate() {
        let result = (|| -> Result<u64, String> {
            let a = Awc::parse(&mut f, off, size).map_err(|e| e.to_string())?;
            let (_, data) = a.music_stream_min(0).ok_or("no 0x55 data chunk")?;
            let (hdr, _, _) = awc::detect_packet_offset(&mut f, &a, &data).map_err(|e| e.to_string())?;
            let mut n = 0u64;
            for p in awc::stream_packets(&mut f, &a, &data, hdr) {
                let p = p.map_err(|e| e.to_string())?;
                if p.len() >= MIN_PACKET {
                    *counts.entry(fnv64(&p)).or_insert(0) += 1;
                }
                n += 1;
            }
            Ok(n)
        })();
        match result {
            Ok(n) => {
                ok += 1;
                packets += n;
            }
            Err(e) => {
                failed += 1;
                eprintln!("clip at {off:#x}: {e}");
            }
        }
        if (i + 1) % 20 == 0 || i + 1 == offsets.len() {
            eprintln!("{}/{} clips, {packets} packets", i + 1, offsets.len());
        }
    }
    if ok == 0 {
        return Err("no clip could be read: is this the same audio.rpf build as SixFM's offsets?".into());
    }
    // Packets repeated 3+ times are silence-like and would match other sounds too.
    let mut hashes: Vec<u64> = counts.into_iter().filter(|&(_, c)| c < 3).map(|(h, _)| h).collect();
    hashes.sort_unstable();
    let mut w = std::io::BufWriter::new(File::create(out).map_err(|e| format!("{out}: {e}"))?);
    w.write_all(b"VRIX").and_then(|_| w.write_all(&1u32.to_le_bytes()))
        .and_then(|_| w.write_all(&(hashes.len() as u64).to_le_bytes()))
        .map_err(|e| e.to_string())?;
    for h in &hashes {
        w.write_all(&h.to_le_bytes()).map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())?;
    println!("{id}: {ok} clips read, {failed} failed, {packets} packets, {} hashes -> {out}", hashes.len());
    Ok(())
}

/// Every packet of every Opus data chunk of the AWC at `off`.
fn awc_packets(f: &mut File, off: u64, size: u64) -> Result<Vec<Vec<u8>>, String> {
    let a = Awc::parse(f, off, size).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let chunks: Vec<_> = a.streams.iter().flat_map(|s| s.chunks.iter().copied()).filter(|c| c.type_ == 0x55).collect();
    for data in chunks {
        let Ok((hdr, _, _)) = awc::detect_packet_offset(f, &a, &data) else { continue };
        for p in awc::stream_packets(f, &a, &data, hdr) {
            out.push(p.map_err(|e| e.to_string())?);
        }
    }
    Ok(out)
}

fn find(rpf: &str, hex: &str) -> Result<(), String> {
    use std::io::{Read, Seek, SeekFrom};
    let needle: Vec<u8> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("bad hex: {e}"))?;
    if needle.len() < 8 {
        return Err("give at least 8 bytes".into());
    }
    let mut f = File::open(rpf).map_err(|e| format!("{rpf}: {e}"))?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    const BUF: usize = 64 << 20;
    let mut buf = vec![0u8; BUF + needle.len()];
    let mut pos: u64 = 0;
    let mut hits = Vec::new();
    while pos < size {
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let want = ((size - pos) as usize).min(buf.len());
        f.read_exact(&mut buf[..want]).map_err(|e| e.to_string())?;
        let hay = &buf[..want];
        let mut i = 0;
        while let Some(k) = hay[i..].windows(needle.len()).position(|w| w == needle.as_slice()) {
            hits.push(pos + (i + k) as u64);
            i += k + 1;
        }
        pos += BUF as u64;
        eprint!("\r{:.1}/{:.1} GB, {} found   ", pos.min(size) as f64 / 1e9, size as f64 / 1e9, hits.len());
    }
    eprintln!();
    for &hit in hits.iter().take(20) {
        // The AWC holding it: the nearest ADAT header before it that parses and spans it.
        let mut back = hit.saturating_sub(256 << 20);
        back -= back % 16;
        f.seek(SeekFrom::Start(back)).map_err(|e| e.to_string())?;
        let mut region = vec![0u8; (hit - back) as usize + 4];
        f.read_exact(&mut region).map_err(|e| e.to_string())?;
        let mut found = None;
        let mut j = region.len().saturating_sub(4);
        while j > 0 {
            j -= 1;
            if &region[j..j + 4] == b"ADAT" {
                let base = back + j as u64;
                if let Ok(a) = Awc::parse(&mut f, base, size) {
                    if a.end_offset() > hit {
                        found = Some((base, a.end_offset() - base, a.streams.len()));
                        break;
                    }
                }
            }
        }
        match found {
            Some((base, len, streams)) => println!("bytes at {hit:#x}: AWC at {base} ({base:#x}), {len} bytes, {streams} streams"),
            None => println!("bytes at {hit:#x}: no AWC header found before it"),
        }
    }
    if hits.is_empty() {
        println!("not found");
    }
    Ok(())
}

fn add(rpf: &str, index: &str, offsets: &str) -> Result<(), String> {
    let bytes = std::fs::read(index).map_err(|e| format!("{index}: {e}"))?;
    if bytes.len() < 16 || &bytes[0..4] != b"VRIX" {
        return Err(format!("{index}: not a radioindex file"));
    }
    let mut hashes: Vec<u64> = bytes[16..].chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
    let mut f = File::open(rpf).map_err(|e| format!("{rpf}: {e}"))?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    let mut counts: HashMap<u64, u32> = HashMap::new();
    for off in offsets.split(',').filter(|s| !s.trim().is_empty()) {
        let t = off.trim();
        let off = if let Some(h) = t.strip_prefix("0x") { u64::from_str_radix(h, 16) } else { t.parse() }.map_err(|e| format!("{t}: {e}"))?;
        let packets = awc_packets(&mut f, off, size)?;
        println!("AWC at {off:#x}: {} packets", packets.len());
        for p in packets.iter().filter(|p| p.len() >= MIN_PACKET) {
            *counts.entry(fnv64(p)).or_insert(0) += 1;
        }
    }
    let before = hashes.len();
    hashes.extend(counts.into_iter().filter(|&(_, c)| c < 3).map(|(h, _)| h));
    hashes.sort_unstable();
    hashes.dedup();
    let mut w = std::io::BufWriter::new(File::create(index).map_err(|e| e.to_string())?);
    w.write_all(b"VRIX").and_then(|_| w.write_all(&1u32.to_le_bytes()))
        .and_then(|_| w.write_all(&(hashes.len() as u64).to_le_bytes()))
        .map_err(|e| e.to_string())?;
    for h in &hashes {
        w.write_all(&h.to_le_bytes()).map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())?;
    println!("{index}: {before} -> {} hashes", hashes.len());
    Ok(())
}
