//! `radioindex text`: a station's name and its songs' artist and title, rewritten in the game's own text tables.
//!
//!   radioindex text <data.rpf> <schedule.json> <station> --name <name> --artist <artist> --title <title> [--all-languages]
//!   radioindex text-restore <data.rpf>
//!
//! The text tables in `data.rpf` are zlib pages that inflate to plain data (as GTA-VI-RadioSimulator reads them):
//! NUL-terminated strings, a per-string table of their offsets, and a hash map from a label's joaat hash to a string
//! index (16-byte entries behind 16 control bytes). A song's artist is label `<id>a`, its title `<id>s`.
//!
//! Nothing is moved: the archive's own index is encrypted and is not touched, so every page must keep its exact
//! compressed length, and every string its offset.
//! - Songs: all the station's `<id>a` labels are pointed at one string, its `<id>s` labels at another, and those two
//!   are rewritten in place (the station's longest artist and title, so the new text fits); its other song strings,
//!   now used by nothing, are zeroed.
//! - Name: a string kept twice in the same table (two labels, the same text, at least as long as the new name) is
//!   kept once, both labels pointing at the first copy; the second copy is free, holds the new name, and the
//!   station's name labels point at it. No text of the game changes but the station's.
//!
//! A page is compressed again with libdeflate (level 12 gives back Rockstar's own pages byte for byte), and empty
//! deflate blocks fill it to its old length exactly. Every page is inflated again and compared before it is written.
//! The original pages are kept in `<data.rpf>.radio-text.bak` (written once, before the first change), and
//! `text-restore` puts them back.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

const TAG_MAP: u32 = 0x101;
const TAG_STR: u32 = 0x10;
/// The per-string table: 16 bytes a string; its second word holds the string's offset in its block of strings (bits
/// 20 and up) and the block (bits 0-19, 4 for the first block in the order of their descriptors).
const TAG_OFFSETS: u32 = 0xa847_8889;
const PTR_BASE: u64 = 0x5000_0000;
const BACKUP_MAGIC: &[u8; 8] = b"RTXTBAK1";

fn joaat(s: &str) -> u32 {
    let mut h: u32 = 0;
    for c in s.chars() {
        let c = c as u32;
        if c > 0xFF {
            continue;
        }
        h = h.wrapping_add(c);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

fn u32at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}

/// A text table page: its map entries (label hash → entry offset), its strings (offset, length), and which entries
/// point at each string.
struct Table {
    entries: HashMap<u32, usize>,
    strings: Vec<(usize, usize)>,
    users: HashMap<u32, Vec<usize>>,
    /// Where the per-string table is, when it is in these pages.
    offsets: Option<usize>,
}

impl Table {
    /// `d` may be a page and the page after it (`first` bytes are the first page, whose descriptors are read).
    fn read(d: &[u8], first: usize) -> Option<Table> {
        let n = d.len();
        let mut map = None;
        let mut regions = Vec::new();
        let mut offsets = None;
        let mut pos = first.saturating_sub(65536) & !7;
        while pos + 16 <= first {
            let (tag, size) = (u32at(d, pos), u32at(d, pos + 4) as usize);
            let ptr = u64::from_le_bytes(d[pos + 8..pos + 16].try_into().unwrap());
            if (tag == TAG_MAP || tag == TAG_STR || tag == TAG_OFFSETS) && size > 0 && ptr >= PTR_BASE && ptr < PTR_BASE + n as u64 {
                let start = (ptr - PTR_BASE) as usize;
                if start + size <= n {
                    match tag {
                        TAG_MAP => {
                            map.get_or_insert((start, size));
                        }
                        TAG_STR => regions.push((start, size)),
                        _ => {
                            offsets.get_or_insert((start, size));
                        }
                    }
                }
            }
            pos += 8;
        }
        let (mstart, msize) = map?;
        let mut entries = HashMap::new();
        let mut g = mstart;
        while g + 272 <= mstart + msize {
            for i in 0..16 {
                let c = d[g + i];
                if c == 0x80 {
                    continue;
                }
                let e = g + 16 + i * 16;
                let key = u32at(d, e);
                if (key & 0x7F) as u8 == c && d[e + 8] == 1 {
                    entries.insert(key, e);
                }
            }
            g += 272;
        }
        // The strings, numbered as the game numbers them: by the per-string table when it is in these pages (big
        // tables keep their strings in several blocks, with gaps), else in the order they follow each other.
        let by_record = offsets.and_then(|(start, size): (usize, usize)| {
            if size % 16 != 0 {
                return None;
            }
            (0..size / 16)
                .map(|i| {
                    let w = u64::from_le_bytes(d[start + 16 * i + 8..start + 16 * i + 16].try_into().unwrap());
                    let block = ((w & 0xF_FFFF) as usize).checked_sub(4)?;
                    let &(bs, bz) = regions.get(block)?;
                    let off = (w >> 20) as usize;
                    if off >= bz {
                        return None;
                    }
                    let len = d[bs + off..bs + bz].iter().position(|&c| c == 0)?;
                    Some((bs + off, len))
                })
                .collect::<Option<Vec<_>>>()
        });
        let offsets = if by_record.is_some() { offsets.map(|(start, _)| start) } else { None };
        let strings = by_record.unwrap_or_else(|| {
            let mut strings = Vec::new();
            for &(start, size) in &regions {
                let mut a = start;
                for i in start..start + size {
                    if d[i] == 0 {
                        strings.push((a, i - a));
                        a = i + 1;
                    }
                }
            }
            strings
        });
        // Two numbers on the same bytes: rewriting one would change the other; such a table is left alone.
        let mut seen: Vec<usize> = strings.iter().map(|&(a, _)| a).collect();
        seen.sort_unstable();
        if seen.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
        let mut users: HashMap<u32, Vec<usize>> = HashMap::new();
        for &e in entries.values() {
            users.entry(u32at(d, e + 11)).or_default().push(e);
        }
        Some(Table { entries, strings, users, offsets })
    }

    fn index(&self, d: &[u8], key: u32) -> Option<u32> {
        self.entries.get(&key).map(|&e| u32at(d, e + 11))
    }

    /// Empty for an index past the page's strings (a table whose strings are in another page).
    fn text<'a>(&self, d: &'a [u8], i: u32) -> &'a [u8] {
        self.strings.get(i as usize).map_or(&[][..], |&(a, l)| &d[a..a + l])
    }
}

fn point(d: &mut [u8], entry: usize, index: u32) {
    d[entry + 11..entry + 15].copy_from_slice(&index.to_le_bytes());
}

/// Writes `text` over the string at `at` (`len` bytes), zero-filled; kept in the font tag the old text had.
fn put(d: &mut [u8], at: usize, len: usize, text: &str) -> Result<(), String> {
    let old = d[at..at + len].to_vec();
    let mut b = text.as_bytes().to_vec();
    if old.starts_with(b"~fo|") {
        if let Some(end) = old[4..].iter().position(|&c| c == b'~') {
            let mut w = old[..4 + end + 1].to_vec();
            w.extend(&b);
            w.extend(b"~fo~");
            b = w;
        }
    }
    if b.len() > len {
        return Err(format!("\"{text}\" needs {} bytes, its place has {len}", b.len()));
    }
    d[at..at + len].fill(0);
    d[at..at + b.len()].copy_from_slice(&b);
    Ok(())
}

/// Empty, non-final deflate blocks that take exactly `gap` bytes and end byte-aligned: groups of `f` empty fixed
/// blocks (10 bits each) closed by an empty stored block (3 bits, padding, LEN 0, NLEN 0xFFFF).
fn fill(gap: usize) -> Option<Vec<u8>> {
    const GROUPS: [(usize, usize); 8] = [(14, 7), (12, 6), (11, 5), (10, 4), (9, 3), (7, 2), (6, 1), (5, 0)];
    fn plan(gap: usize, out: &mut Vec<usize>) -> bool {
        if gap == 0 {
            return true;
        }
        for &(bytes, f) in &GROUPS {
            if bytes <= gap {
                out.push(f);
                if plan(gap - bytes, out) {
                    return true;
                }
                out.pop();
            }
        }
        false
    }
    let mut groups = Vec::new();
    if !plan(gap, &mut groups) {
        return None;
    }
    let mut bits: Vec<u8> = Vec::new();
    for f in groups {
        for _ in 0..f {
            bits.extend([0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
        bits.extend([0, 0, 0]);
        while bits.len() % 8 != 0 {
            bits.push(0);
        }
        bits.extend([0u8; 16]);
        bits.extend([1u8; 16]);
    }
    let out: Vec<u8> = bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (k, &b)| a | (b << k))).collect();
    (out.len() == gap).then_some(out)
}

fn adler32(d: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for chunk in d.chunks(5552) {
        for &x in chunk {
            a += x as u32;
            b += a;
        }
        a %= 65521;
        b %= 65521;
    }
    (b << 16) | a
}

fn inflate(z: &[u8], cap: usize) -> Option<(Vec<u8>, usize)> {
    let mut d = flate2::Decompress::new(true);
    let mut out = Vec::with_capacity(cap);
    match d.decompress_vec(z, &mut out, flate2::FlushDecompress::Finish) {
        Ok(flate2::Status::StreamEnd) => Some((out, d.total_in() as usize)),
        _ => None,
    }
}

/// `raw` as a zlib stream of exactly `size` bytes, checked by inflating it again.
fn compress_to(raw: &[u8], size: usize) -> Option<Vec<u8>> {
    for level in [12, 11, 10, 9] {
        let mut c = libdeflater::Compressor::new(libdeflater::CompressionLvl::new(level).ok()?);
        let mut body = vec![0u8; c.deflate_compress_bound(raw.len())];
        let n = c.deflate_compress(raw, &mut body).ok()?;
        body.truncate(n);
        let Some(gap) = size.checked_sub(2 + 4 + n) else { continue };
        let Some(pad) = fill(gap) else { continue };
        let mut z = vec![0x78, 0xDA];
        z.extend(pad);
        z.extend(body);
        z.extend(adler32(raw).to_be_bytes());
        if z.len() == size && inflate(&z, raw.len() + 1).is_some_and(|(back, used)| back == raw && used == size) {
            return Some(z);
        }
    }
    None
}

/// A text table: one zlib page, or two when its strings are in the next one. `parts`: each page's place and
/// compressed size in the archive, and its inflated length; `raw`: the pages inflated, one after the other.
struct Page {
    parts: Vec<(usize, usize, usize)>,
    raw: Vec<u8>,
}

impl Page {
    fn first(&self) -> usize {
        self.parts[0].2
    }
    fn at(&self) -> usize {
        self.parts[0].0
    }
}

#[derive(PartialEq)]
enum Want {
    No,
    Page,
    WithNext,
}

/// Whether a table page's strings are in the page after it.
fn strings_after(raw: &[u8]) -> bool {
    let n = raw.len();
    let mut pos = n.saturating_sub(65536) & !7;
    while pos + 16 <= n {
        let ptr = u64::from_le_bytes(raw[pos + 8..pos + 16].try_into().unwrap());
        if u32at(raw, pos) == TAG_STR && ptr >= PTR_BASE + n as u64 && ptr < PTR_BASE + 2 * n as u64 {
            return true;
        }
        pos += 8;
    }
    false
}

/// Every zlib page of the archive that `want` wants (by its inflated bytes), with the page after it if asked.
fn pages(data: &[u8], want: impl Fn(&[u8]) -> Want) -> Vec<Page> {
    let mut out: Vec<Page> = Vec::new();
    let mut take_next = false;
    let mut i = 0;
    let n = data.len();
    while i + 1 < n {
        let Some(k) = data[i..n - 1].iter().position(|&b| b == 0x78) else { break };
        i += k;
        let b = data[i + 1];
        if matches!(b, 0x01 | 0x5E | 0x9C | 0xDA) {
            let end = (i + (8 << 20)).min(n);
            if let Some((raw, used)) = inflate(&data[i..end], 8 << 20) {
                if raw.len() >= 0x100 {
                    if take_next {
                        let p = out.last_mut().unwrap();
                        p.parts.push((i, used, raw.len()));
                        p.raw.extend(&raw);
                        take_next = false;
                    } else {
                        match want(&raw) {
                            Want::No => {}
                            w => {
                                take_next = w == Want::WithNext;
                                out.push(Page { parts: vec![(i, used, raw.len())], raw });
                            }
                        }
                    }
                    i += used;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The station's songs (artist, title) and its display name, from GTA-VI-RadioSimulator's `--export` file.
fn station_songs(schedule: &str, station: &str) -> Result<(String, Vec<(String, String)>), String> {
    let text = std::fs::read_to_string(schedule).map_err(|e| format!("{schedule}: {e}"))?;
    let doc: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let stations = doc["stations"].as_object().ok_or("no \"stations\" in the schedule")?;
    let (name, st) = stations
        .iter()
        .find(|(name, s)| name.eq_ignore_ascii_case(station) || s["label"].as_str() == Some(station))
        .ok_or_else(|| format!("no station {station} in {schedule}"))?;
    let songs = st["songs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            let f = |k: &str| s[k].as_str().unwrap_or("").trim().to_owned();
            (f("artist"), f("title"))
        })
        .collect();
    Ok((name.clone(), songs))
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn backup_path(rpf: &str) -> String {
    format!("{rpf}.radio-text.bak")
}

fn read_backup(path: &str) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let b = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if b.get(..8) != Some(BACKUP_MAGIC) {
        return Err(format!("{path}: not a backup of this tool"));
    }
    let mut out = Vec::new();
    let mut p = 8;
    while p + 16 <= b.len() {
        let at = u64::from_le_bytes(b[p..p + 8].try_into().unwrap());
        let len = u64::from_le_bytes(b[p + 8..p + 16].try_into().unwrap()) as usize;
        p += 16;
        let Some(bytes) = b.get(p..p + len) else { return Err(format!("{path}: truncated")) };
        out.push((at, bytes.to_vec()));
        p += len;
    }
    Ok(out)
}

pub fn restore(rpf: &str) -> Result<(), String> {
    let path = backup_path(rpf);
    let pages = read_backup(&path)?;
    let mut f = std::fs::OpenOptions::new().write(true).open(rpf).map_err(|e| format!("{rpf}: {e} (is the game running?)"))?;
    for (at, bytes) in &pages {
        f.seek(SeekFrom::Start(*at)).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
    }
    drop(f);
    std::fs::remove_file(&path).map_err(|e| format!("{path}: {e}"))?;
    println!("{rpf}: {} pages put back as they were", pages.len());
    Ok(())
}

pub fn patch(args: &[String]) -> Result<(), String> {
    let usage = "usage: radioindex text <data.rpf> <schedule.json> <station> --name N --artist A --title T [--all-languages]";
    let [rpf, schedule, station, ..] = args else { return Err(usage.into()) };
    let (Some(new_name), Some(artist), Some(title)) = (arg(args, "--name"), arg(args, "--artist"), arg(args, "--title"))
    else {
        return Err(usage.into());
    };
    let all_languages = args.iter().any(|a| a == "--all-languages");
    let (display, songs) = station_songs(schedule, station)?;
    let old_name = display.as_bytes().to_vec();

    let mut data = std::fs::read(rpf).map_err(|e| format!("{rpf}: {e}"))?;
    // Already changed once: start again from the originals.
    let bak = backup_path(rpf);
    let saved = if std::path::Path::new(&bak).exists() { read_backup(&bak)? } else { Vec::new() };
    for (at, bytes) in &saved {
        data[*at as usize..*at as usize + bytes.len()].copy_from_slice(bytes);
    }

    // Song labels <n>a / <n>s.
    let mut labels: HashMap<u32, (u32, bool)> = HashMap::new();
    for n in 0..100_000u32 {
        labels.insert(joaat(&format!("{n}a")), (n, true));
        labels.insert(joaat(&format!("{n}s")), (n, false));
    }
    let mut named = old_name.clone();
    named.insert(0, 0);
    named.push(0);
    let language_ok = |raw: &[u8]| {
        all_languages
            || contains(raw, b"\0Settings\0")
            || (contains(raw, b"\0Opciones\0") && contains(raw, "Estaci\u{f3}n".as_bytes()))
    };
    eprintln!("reading the text tables of {rpf}...");
    let found = pages(&data, |raw| {
        if contains(raw, &named) {
            return if language_ok(raw) { Want::Page } else { Want::No };
        }
        // A song table: its map holds many song labels.
        if !Table::read(raw, raw.len()).is_some_and(|t| t.entries.keys().filter(|k| labels.contains_key(k)).count() >= 200) {
            return Want::No;
        }
        if strings_after(raw) { Want::WithNext } else { Want::Page }
    });

    if std::env::var_os("RADIOINDEX_DEBUG").is_some() {
        for p in &found {
            let t = Table::read(&p.raw, p.first());
            eprintln!("page {:#x} parts {:?} entries {:?} strings {:?}", p.at(), p.parts, t.as_ref().map(|t| t.entries.len()), t.as_ref().map(|t| t.strings.len()));
        }
    }
    // The station's track IDs, from a song table without font tags.
    let mut ids: Vec<u32> = Vec::new();
    for p in &found {
        let Some(t) = Table::read(&p.raw, p.first()) else { continue };
        if t.strings.is_empty() {
            continue;
        }
        let mut by_id: HashMap<u32, (String, String)> = HashMap::new();
        for (&k, _) in &t.entries {
            if let Some(&(n, is_artist)) = labels.get(&k) {
                let s = String::from_utf8_lossy(t.text(&p.raw, t.index(&p.raw, k).unwrap())).trim().to_owned();
                let e = by_id.entry(n).or_default();
                if is_artist { e.0 = s } else { e.1 = s }
            }
        }
        if by_id.values().any(|(a, s)| a.starts_with("~fo|") || s.starts_with("~fo|")) || by_id.len() < 200 {
            continue;
        }
        ids = by_id.iter().filter(|(_, pair)| songs.contains(pair)).map(|(&n, _)| n).collect();
        ids.sort_unstable();
        if !ids.is_empty() {
            break;
        }
    }
    if ids.is_empty() {
        return Err(format!("none of {display}'s songs were found in the text tables"));
    }
    println!("{display}: {} of its {} songs found in the text tables", ids.len(), songs.len());
    let akeys: Vec<u32> = ids.iter().map(|n| joaat(&format!("{n}a"))).collect();
    let skeys: Vec<u32> = ids.iter().map(|n| joaat(&format!("{n}s"))).collect();

    let mut done: Vec<(usize, Vec<u8>, Vec<u8>)> = Vec::new(); // (at, original, new)
    let mut kept = 0;
    for p in &found {
        let mut d = p.raw.clone();
        let Some(t) = Table::read(&d, p.first()) else { continue };
        let mut what = Vec::new();
        // Songs.
        if akeys.iter().chain(&skeys).all(|&k| t.index(&d, k).is_some_and(|i| (i as usize) < t.strings.len())) {
            let a: Vec<u32> = akeys.iter().map(|&k| t.index(&d, k).unwrap()).collect();
            let s: Vec<u32> = skeys.iter().map(|&k| t.index(&d, k).unwrap()).collect();
            let longest = |v: &[u32]| *v.iter().max_by_key(|&&i| (t.strings[i as usize].1, std::cmp::Reverse(i))).unwrap();
            let (ai, ti) = (longest(&a), longest(&s));
            // A string the new text fits in is rewritten where it is; the keys of a shorter one are pointed at the
            // longest, and the shorter one, used by nothing then, is zeroed with its record. (Few map changes: the
            // map's page compresses again into its old length more easily.)
            let orig = d.clone();
            let width = |i: u32, text: &str| {
                let old = t.text(&orig, i);
                let tag = if old.starts_with(b"~fo|") { old[4..].iter().position(|&c| c == b'~').map_or(0, |e| e + 5 + 4) } else { 0 };
                text.len() + tag <= old.len()
            };
            let mut orphans = Vec::new();
            for (keys, idx, to, text) in [(&akeys, &a, ai, &artist), (&skeys, &s, ti, &title)] {
                for (&k, &i) in keys.iter().zip(idx.iter()) {
                    if i != to && !width(i, text) {
                        point(&mut d, t.entries[&k], to);
                        orphans.push(i);
                    }
                }
            }
            orphans.sort_unstable();
            orphans.dedup();
            let ours = |e: &usize| {
                let key = u32at(&p.raw, *e);
                akeys.contains(&key) || skeys.contains(&key)
            };
            for &i in &orphans {
                // Only when nothing else used it.
                if t.users.get(&i).is_none_or(|u| u.iter().all(ours)) && !a.iter().chain(&s).any(|&j| j == i && (i == ai || i == ti)) {
                    let still = akeys.iter().chain(&skeys).any(|&k| u32at(&d, t.entries[&k] + 11) == i);
                    if !still {
                        let (at, l) = t.strings[i as usize];
                        d[at..at + l].fill(0);
                        if let Some(o) = t.offsets {
                            d[o + 16 * i as usize + 8..o + 16 * i as usize + 16].fill(0);
                        }
                    }
                }
            }
            let mut written: Vec<u32> = Vec::new();
            for (keys, text) in [(&akeys, &artist), (&skeys, &title)] {
                for &k in keys.iter() {
                    let i = u32at(&d, t.entries[&k] + 11);
                    if !written.contains(&i) {
                        let (at, l) = t.strings[i as usize];
                        put(&mut d, at, l, text)?;
                        written.push(i);
                    }
                }
            }
            what.push("songs");
        }
        // Name.
        let names: Vec<u32> =
            (0..t.strings.len() as u32).filter(|&i| t.text(&d, i) == old_name.as_slice()).collect();
        if !names.is_empty() && p.parts.len() == 1 && contains(&p.raw, &named) {
            let size = p.parts[0].1;
            let need = new_name.len();
            let mut first: HashMap<&[u8], u32> = HashMap::new();
            let mut pairs = Vec::new();
            for i in 0..t.strings.len() as u32 {
                let l = t.strings[i as usize].1;
                if l < need || names.contains(&i) || !t.users.contains_key(&i) {
                    continue;
                }
                let txt = t.text(&p.raw, i);
                match first.get(txt) {
                    Some(&keep) => pairs.push((l, keep, i)),
                    None => {
                        first.insert(txt, i);
                    }
                }
            }
            pairs.sort_unstable();
            let mut fitted = None;
            'search: for &(_, keep, free) in pairs.iter().take(60) {
                for zero_old in [false, true] {
                    for filler in [0u8, 0x20] {
                        let mut e = d.clone();
                        for &u in &t.users[&free] {
                            point(&mut e, u, keep);
                        }
                        let (fa, fl) = t.strings[free as usize];
                        e[fa..fa + fl].fill(filler);
                        e[fa..fa + need].copy_from_slice(new_name.as_bytes());
                        if need < fl {
                            e[fa + need] = 0;
                        }
                        for &ix in &names {
                            for &u in t.users.get(&ix).into_iter().flatten() {
                                point(&mut e, u, free);
                            }
                            if zero_old {
                                let (na, nl) = t.strings[ix as usize];
                                e[na..na + nl].fill(0);
                            }
                        }
                        if let Some(z) = compress_to(&e, size) {
                            fitted = Some((e, z));
                            break 'search;
                        }
                    }
                }
            }
            match fitted {
                Some((_, z)) => {
                    let at = p.at();
                    done.push((at, data[at..at + size].to_vec(), z));
                    println!("page at {at:#x}: {}the name", if what.is_empty() { "" } else { "songs and " });
                    continue;
                }
                None => {
                    kept += 1;
                    println!("page at {:#x}: the name does not fit back in this table; it keeps \"{display}\"", p.at());
                }
            }
        }
        if what.is_empty() {
            continue;
        }
        // Each page of the table that changed, compressed again on its own.
        let mut from = 0;
        let mut fits = Vec::new();
        for &(at, size, len) in &p.parts {
            let (old, new) = (&p.raw[from..from + len], &d[from..from + len]);
            from += len;
            if old == new {
                continue;
            }
            match compress_to(new, size) {
                Some(z) => fits.push((at, data[at..at + size].to_vec(), z)),
                None => {
                    fits.clear();
                    println!("page at {at:#x}: does not fit back; this table is left as it was");
                    break;
                }
            }
        }
        if !fits.is_empty() {
            println!("table at {:#x} ({} page{}): {}", p.at(), fits.len(), if fits.len() > 1 { "s" } else { "" }, what.join(", "));
            done.extend(fits);
        }
    }
    if done.is_empty() {
        return Err("nothing could be changed".into());
    }

    // The originals first, then the pages.
    if saved.is_empty() {
        let mut b = BACKUP_MAGIC.to_vec();
        for (at, orig, _) in &done {
            b.extend((*at as u64).to_le_bytes());
            b.extend((orig.len() as u64).to_le_bytes());
            b.extend(orig);
        }
        std::fs::write(&bak, b).map_err(|e| format!("{bak}: {e}"))?;
    } else {
        let have: Vec<u64> = saved.iter().map(|(a, _)| *a).collect();
        if done.iter().any(|(at, _, _)| !have.contains(&(*at as u64))) {
            return Err(format!("{bak} does not hold every page to change: run text-restore first"));
        }
    }
    let mut f = std::fs::OpenOptions::new().write(true).open(rpf).map_err(|e| format!("{rpf}: {e} (is the game running?)"))?;
    for (at, _, z) in &done {
        f.seek(SeekFrom::Start(*at as u64)).map_err(|e| e.to_string())?;
        f.write_all(z).map_err(|e| e.to_string())?;
    }
    f.flush().map_err(|e| e.to_string())?;
    drop(f);
    // Read back.
    let mut f = File::open(rpf).map_err(|e| e.to_string())?;
    for (at, _, z) in &done {
        let mut back = vec![0u8; z.len()];
        f.seek(SeekFrom::Start(*at as u64)).map_err(|e| e.to_string())?;
        f.read_exact(&mut back).map_err(|e| e.to_string())?;
        if &back != z {
            return Err(format!("page at {at:#x} did not read back as written"));
        }
    }
    println!(
        "{rpf}: {} pages changed{}; originals in {bak} (radioindex text-restore puts them back)",
        done.len(),
        if kept > 0 { format!(", {kept} kept the old name") } else { String::new() }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joaat_matches() {
        // The English station name's label (seen in the game's own table).
        assert_eq!(joaat("radio_vice_city_fm"), 0xf7aa_5da0);
        assert_eq!(joaat(""), 0);
    }

    #[test]
    fn fill_makes_valid_empty_blocks() {
        let raw = b"hello hello hello".repeat(50);
        for gap in [0usize, 5, 6, 7, 9, 10, 11, 12, 13, 14, 19, 37, 101] {
            let pad = fill(gap).unwrap();
            assert_eq!(pad.len(), gap);
            let mut c = libdeflater::Compressor::new(libdeflater::CompressionLvl::new(12).unwrap());
            let mut body = vec![0u8; c.deflate_compress_bound(raw.len())];
            let n = c.deflate_compress(&raw, &mut body).unwrap();
            let mut z = vec![0x78, 0xDA];
            z.extend(&pad);
            z.extend(&body[..n]);
            z.extend(adler32(&raw).to_be_bytes());
            assert_eq!(inflate(&z, 4096).unwrap(), (raw.clone(), z.len()), "gap {gap}");
        }
        for gap in [1usize, 2, 3, 4, 8] {
            assert!(fill(gap).is_none());
        }
    }
}
