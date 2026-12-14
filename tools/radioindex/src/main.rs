//! radioindex: hashes every Opus packet of one radio station in your own
//! `audio.rpf`, for the live radio (`VICTORY_LIVE_RADIO_INDEX`, bandaid's `LARP_LIVE_RADIO_INDEX`).
//!
//!   radioindex --list
//!   radioindex <audio.rpf> <station id> <out file>
//!   radioindex find <audio.rpf> <hex bytes>        (which AWC holds these bytes)
//!   radioindex add <audio.rpf> <index file> <awc offset>[,<awc offset>...]
//!   radioindex mute <audio.rpf> <index file> <schedule.json> <station name>   (silence the station's DJ lines)
//!   radioindex text <data.rpf> <schedule.json> <station name> --name N --artist A --title T   (see text.rs)
//!   radioindex text-restore <data.rpf>
//!
//! Station ids and clip offsets come from SixFM's `app_stations.json`: the one `RADIOINDEX_STATIONS` names, else
//! the one beside this program, else in the current folder.

mod text;

use radio_core::awc::{self, Awc};
use std::collections::{HashMap, HashSet};
use std::fs::File;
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
        Some("mute") if args.len() == 5 => return mute(&args[1], &args[2], &args[3], &args[4]),
        Some("text") => return text::patch(&args[1..]),
        Some("text-restore") if args.len() == 2 => return text::restore(&args[1]),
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
            println!("       radioindex mute <audio.rpf> <index> <schedule.json> <station>  silence the station's DJ lines");
            println!("       radioindex text <data.rpf> <schedule.json> <station> --name N --artist A --title T");
            println!("       radioindex text-restore <data.rpf>");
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

    // The clips other stations play too (adverts): hashed apart, as the layer takes them for this station's only
    // when it has just been heard.
    let mut others: HashSet<u64> = stations
        .iter()
        .filter(|(other, _)| *other != id)
        .filter_map(|(_, s)| s["pools"].as_object())
        .flat_map(|p| p.values())
        .filter_map(|v| v.as_array())
        .flatten()
        .filter_map(|c| c["awc_offset"].as_u64())
        .collect();
    // The advert categories: the station's pools of spoken clips that other stations play too. The game draws its
    // adverts from more than the station's list shows, so every station's clips of those categories are hashed (as
    // shared: the station's only right after it).
    let ad_categories: Vec<&String> = station["pools"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, v)| {
            v.as_array().is_some_and(|clips| {
                clips.iter().any(|c| {
                    c["role"].as_str() != Some("music") && c["awc_offset"].as_u64().is_some_and(|o| others.contains(&o))
                })
            })
        })
        .map(|(k, _)| k)
        .collect();
    let ads: HashSet<u64> = stations
        .values()
        .filter_map(|s| s["pools"].as_object())
        .flat_map(|p| p.iter().filter(|(k, _)| ad_categories.contains(k)).map(|(_, v)| v))
        .filter_map(|v| v.as_array())
        .flatten()
        .filter_map(|c| c["awc_offset"].as_u64())
        .collect();
    let added = ads.iter().filter(|o| !offsets.contains(o)).count();
    offsets.extend(ads.iter().copied());
    others.extend(ads.iter().copied());
    offsets.sort_unstable();
    offsets.dedup();
    if added > 0 {
        eprintln!("advert categories {ad_categories:?}: {added} adverts of other stations hashed too");
    }

    let mut f = File::open(rpf).map_err(|e| format!("{rpf}: {e}"))?;
    let size = f.metadata().map_err(|e| e.to_string())?.len();
    // Per hash: how many packets have it, and whether a shared clip does.
    let mut counts: HashMap<u64, (u32, bool)> = HashMap::new();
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
                    let e = counts.entry(fnv64(&p)).or_default();
                    e.0 += 1;
                    e.1 |= others.contains(&off);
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
    let kept = counts.into_iter().filter(|&(_, (c, _))| c < 3);
    let (shared, own): (Vec<_>, Vec<_>) = kept.partition(|&(_, (_, shared))| shared);
    let hashes = |v: Vec<(u64, (u32, bool))>| v.into_iter().map(|(h, _)| h).collect::<Vec<u64>>();
    let (own, shared) = (hashes(own), hashes(shared));
    println!(
        "{id}: {ok} clips read, {failed} failed, {packets} packets, {} hashes of its own and {} of clips other stations play too",
        own.len(),
        shared.len()
    );
    save(out, own, shared)
}

/// An index file: `VRIX`, version 2, how many hashes are the station's own and how many shared, the hashes.
fn save(path: &str, own: Vec<u64>, shared: Vec<u64>) -> Result<(), String> {
    save3(path, own, shared, Vec::new())
}

/// Version 3 when there are packets to silence: the counts of own, shared and silenced hashes, then the hashes.
fn save3(path: &str, mut own: Vec<u64>, mut shared: Vec<u64>, mut mute: Vec<u64>) -> Result<(), String> {
    for v in [&mut own, &mut shared, &mut mute] {
        v.sort_unstable();
        v.dedup();
    }
    let (mut out, counts) = if mute.is_empty() {
        (b"VRIX\x02\0\0\0".to_vec(), vec![own.len() as u64, shared.len() as u64])
    } else {
        (b"VRIX\x03\0\0\0".to_vec(), vec![own.len() as u64, shared.len() as u64, mute.len() as u64])
    };
    for n in counts.iter().chain(&own).chain(&shared).chain(&mute) {
        out.extend(n.to_le_bytes());
    }
    std::fs::write(path, out).map_err(|e| format!("{path}: {e}"))
}

/// An index file's hashes: the station's own, the shared and those to silence (version 1 has no shared, versions 1
/// and 2 none to silence).
fn load3(path: &str) -> Result<(Vec<u64>, Vec<u64>, Vec<u64>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let head = match bytes.get(..8) {
        Some(b"VRIX\x01\0\0\0") => 1,
        Some(b"VRIX\x02\0\0\0") => 2,
        Some(b"VRIX\x03\0\0\0") => 3,
        _ => return Err(format!("{path}: not a radioindex file")),
    };
    let words: Vec<u64> = bytes[8..].chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
    if words.len() < head {
        return Err(format!("{path}: truncated"));
    }
    let counts: Vec<usize> = words[..head].iter().map(|&n| n as usize).collect();
    if words.len() != head + counts.iter().sum::<usize>() {
        return Err(format!("{path}: truncated"));
    }
    let mut at = head;
    let mut part = |n: usize| {
        let v = words[at..at + n].to_vec();
        at += n;
        v
    };
    let own = part(counts[0]);
    let shared = part(counts.get(1).copied().unwrap_or(0));
    let mute = part(counts.get(2).copied().unwrap_or(0));
    Ok((own, shared, mute))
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
    let (mut hashes, shared, mute) = load3(index)?;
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
    println!("{index}: {before} -> {} hashes of its own", hashes.len());
    save3(index, hashes, shared, mute)
}

/// An AWC bank's streams, read the way GTA-VI-RadioSimulator reads them (`AwcHeader.Parse`): the stream-info table
/// is found by the invariant that it ends exactly at the data offset. Per stream: its ID and its 0x55 data chunk
/// (size, offset from the bank).
fn bank_streams(f: &mut File, base: u64) -> Result<Vec<(u32, Option<(u32, u32)>)>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut head = vec![0u8; 0x10];
    f.seek(SeekFrom::Start(base)).map_err(|e| e.to_string())?;
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    if &head[..4] != b"ADAT" {
        return Err(format!("no AWC bank at {base:#x}"));
    }
    let u32at = |d: &[u8], o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
    let (flags, cnt, doff) = (u32at(&head, 4), u32at(&head, 8), u32at(&head, 12) as usize);
    let n = (cnt & 0x0FFF_FFFF) as usize;
    if n == 0 || doff > 64 << 20 {
        return Err(format!("bad AWC header at {base:#x}"));
    }
    let mut d = vec![0u8; doff];
    f.seek(SeekFrom::Start(base)).map_err(|e| e.to_string())?;
    f.read_exact(&mut d).map_err(|e| e.to_string())?;
    let pre = if flags & 0x40_0000 != 0 { 4 } else { 0 }
        + if flags & 0x1_0000 != 0 { 2 * n } else { 0 }
        + if flags & 0x20_0000 != 0 { 4 + 4 * n } else { 0 };
    let mut cands = vec![0x10 + pre];
    cands.extend((0x10..(0x10 + 0x40 + 10 * n).min(doff)).step_by(2));
    for o in cands {
        if o + 4 * n > doff {
            continue;
        }
        let tags: u64 = (0..n).map(|i| (u32at(&d, o + 4 * i) >> 29) as u64).sum();
        if (o + 4 * n) as u64 + 8 * tags != doff as u64 {
            continue;
        }
        let mut p = o + 4 * n;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let inf = u32at(&d, o + 4 * i);
            let mut data = None;
            for _ in 0..(inf >> 29) {
                let q = u64::from_le_bytes(d[p..p + 8].try_into().unwrap());
                p += 8;
                if (q >> 56) as u8 == 0x55 && data.is_none() {
                    data = Some((((q >> 28) & 0x0FFF_FFFF) as u32, (q & 0x0FFF_FFFF) as u32));
                }
            }
            out.push((inf & 0x1FFF_FFFF, data));
        }
        return Ok(out);
    }
    Err(format!("AWC at {base:#x}: stream table not found"))
}

/// The Opus packets of one stream that is not streamed: 0x800 blocks of `[u16 length][packet]` until a zero length.
fn single_packets(f: &mut File, base: u64, size: u32, off: u32) -> Result<Vec<Vec<u8>>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut d = vec![0u8; size as usize];
    f.seek(SeekFrom::Start(base + off as u64)).map_err(|e| e.to_string())?;
    f.read_exact(&mut d).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for blk in d.chunks(0x800) {
        let mut o = 0;
        while o + 2 <= blk.len() {
            let len = u16::from_le_bytes([blk[o], blk[o + 1]]) as usize;
            if len == 0 || o + 2 + len > blk.len() {
                break;
            }
            out.push(blk[o + 2..o + 2 + len].to_vec());
            o += 2 + len;
        }
    }
    Ok(out)
}

/// The DJ lines of `station` in GTA-VI-RadioSimulator's `--export` file: every take of its general lines and of its
/// songs' intros and outros, as (bank offset, stream ID).
fn dj_lines(schedule: &str, station: &str) -> Result<Vec<(u64, u32)>, String> {
    let text = std::fs::read_to_string(schedule).map_err(|e| format!("{schedule}: {e}"))?;
    let doc: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let stations = doc["stations"].as_object().ok_or("no \"stations\" in the schedule")?;
    let st = stations
        .iter()
        .find(|(name, s)| name.eq_ignore_ascii_case(station) || s["label"].as_str() == Some(station))
        .map(|(_, s)| s)
        .ok_or_else(|| format!("no station {station} in {schedule}"))?;
    let mut refs: Vec<&str> = Vec::new();
    if let Some(lines) = st["dj"]["lines"].as_object() {
        refs.extend(lines.values().filter_map(|v| v.as_array()).flatten().filter_map(|r| r.as_str()));
    }
    for song in st["songs"].as_array().into_iter().flatten() {
        for k in ["intros", "outros"] {
            refs.extend(song[k].as_array().into_iter().flatten().filter_map(|r| r.as_str()));
        }
    }
    let mut out: Vec<(u64, u32)> = refs
        .iter()
        .filter_map(|r| {
            let (b, i) = r.split_once(':')?;
            Some((u64::from_str_radix(b, 16).ok()?, u32::from_str_radix(i, 16).ok()?))
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

fn mute(rpf: &str, index: &str, schedule: &str, station: &str) -> Result<(), String> {
    let (own, shared, mut muted) = load3(index)?;
    let lines = dj_lines(schedule, station)?;
    if lines.is_empty() {
        return Err(format!("{station} has no DJ lines in {schedule}"));
    }
    let mut f = File::open(rpf).map_err(|e| format!("{rpf}: {e}"))?;
    let (mut ok, mut missing, mut packets) = (0usize, 0usize, 0usize);
    let mut counts: HashMap<u64, u32> = HashMap::new();
    let mut banks: HashMap<u64, Vec<(u32, Option<(u32, u32)>)>> = HashMap::new();
    for &(bank, id) in &lines {
        if !banks.contains_key(&bank) {
            banks.insert(bank, bank_streams(&mut f, bank)?);
        }
        let Some(&(_, Some((size, off)))) = banks[&bank].iter().find(|(sid, _)| *sid == id & 0x1FFF_FFFF) else {
            missing += 1;
            eprintln!("line {bank:X}:{id:08X}: not in its bank");
            continue;
        };
        let p = single_packets(&mut f, bank, size, off)?;
        packets += p.len();
        for p in p.iter().filter(|p| p.len() >= MIN_PACKET) {
            *counts.entry(fnv64(p)).or_insert(0) += 1;
        }
        ok += 1;
    }
    if ok == 0 {
        return Err("no DJ line could be read".into());
    }
    // Never silence the station's own sound.
    let station_hashes: HashSet<u64> = own.iter().chain(&shared).copied().collect();
    let before = muted.len();
    muted.extend(counts.into_iter().filter(|&(h, c)| c < 3 && !station_hashes.contains(&h)).map(|(h, _)| h));
    muted.sort_unstable();
    muted.dedup();
    println!(
        "{station}: {ok} DJ lines read ({missing} not found), {packets} packets; {index}: {before} -> {} hashes to silence",
        muted.len()
    );
    save3(index, own, shared, muted)
}
