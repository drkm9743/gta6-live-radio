//! VODKA: live radio (`LARP_LIVE_RADIO_INDEX` and `LARP_LIVE_RADIO_URL`; off unless both are set): an internet
//! stream plays in place of one of the title's radio stations.
//!
//! The title's Opus packets go through our audio decoder ([`super::apu`]). Every packet of the chosen station is
//! known ahead: `tools/radioindex` reads the station's clips out of the user's own files and writes the FNV-1a
//! hash of each of their packets. A decoder stream whose packets keep matching is the station playing; its decoded
//! samples are replaced, frame for frame, by what `ffmpeg` reads from the URL. The title still mixes it as its
//! radio: its volume, the sound inside a car, the pause when the station is changed or the car is left.
//!
//! Other switches: `LARP_LIVE_RADIO_FFMPEG` (default `ffmpeg` on the path), `LARP_LIVE_RADIO_GAIN` (default 1.0),
//! `LARP_LIVE_RADIO_BUFFER_MS` (default 6000: kept ahead for the title's read-ahead; older sound is dropped, so the
//! stream stays live), `LARP_LIVE_RADIO_LEAD_MS` (default 2000, at most half the buffer: how far behind what has been
//! read the station plays, so that the game's bursts of decoding and the stream's bursts of arriving do not run it dry;
//! after running dry it waits for that much again, with fades instead of clicks), `LARP_LIVE_RADIO_TRACE=1` (says what
//! else plays beside the station).
//!
//! An index of version 3 also lists packets to silence: the station's DJ lines (`radioindex mute`), which the title
//! plays as sounds of their own over the station. A stream that plays one, while the station has just been heard, is
//! silenced until it plays something else.
//!
//! From drkm9743's gta6-live-radio 1.0 (GPL-3.0-or-later). What differs here: the index is read off the title's
//! threads; every decoder stream that plays the station has a place of its own in the sound (two at once, as in a
//! crossfade, took turns at it); clips other stations play too (the adverts) are the station's only straight after
//! sound of its own, so another station's adverts stay its own; whole stereo frames alone are kept (a read of the pipe that ended between left
//! and right could swap them); a stream that does not open is asked for less and less often.

use std::collections::VecDeque;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

/// Packets shorter than this are not indexed (silence and near silence repeat everywhere); `radioindex` skips
/// the same ones.
const MIN_PACKET: usize = 24;
/// Matching packets in a row before a stream counts as the station.
const ENTER: u8 = 4;
/// Longer packets in a row that do not match before it stops counting.
const LEAVE: u8 = 24;
/// A clip several stations play is the station's when the station was last heard at most this long before (ms).
const SHARED_AFTER: u64 = 5_000;
const RATE: usize = 48_000;
/// Frames a stream fades in or out over (2.5 ms).
const FADE: usize = 120;

/// FNV-1a, 64-bit. `radioindex` hashes with the same function.
fn fnv64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Per decoder stream: whether it is the station.
#[derive(Default, Clone, Copy)]
pub(crate) struct StreamLive {
    hits: u8,
    misses: u8,
    on: bool,
    /// The next frame of the sound this stream plays, once it has played one.
    at: Option<u64>,
    /// Waiting for the stream to be `Live::lead` ahead of `at` again (at the start, or after it ran dry): silence.
    waiting: bool,
    /// For `LARP_LIVE_RADIO_TRACE=1`.
    was_on: bool,
    packets: u32,
    matched: u32,
    head: [u8; 24],
    head_len: u8,
    since_ms: u64,
    /// Plays one of the lines to silence (`Index::mute`), and how many longer packets since did not match.
    muting: bool,
    mute_misses: u8,
}

/// The sound read and not yet dropped, as stereo frames counted from the start.
#[derive(Default)]
struct Sound {
    frames: VecDeque<[f32; 2]>,
    /// The number of the first of `frames`.
    base: u64,
    /// The furthest frame any stream has played to: where a stream that starts joins in.
    played: u64,
}

impl Sound {
    /// Adds what was read; the oldest over `cap` are dropped.
    fn push(&mut self, bytes: &[u8], cap: usize) {
        self.frames.extend(bytes.as_chunks::<8>().0.iter().map(|b| {
            let sample = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
            [sample(0), sample(4)]
        }));
        let over = self.frames.len().saturating_sub(cap);
        self.frames.drain(..over);
        self.base += over as u64;
    }

    /// Fills `pcm` (`channels` interleaved) from a stream's place on and moves the place. The game decodes in bursts
    /// (more so at a low frame rate) and the stream arrives in bursts too, so a stream plays `lead` frames behind
    /// what has been read: one that starts, or that ran dry, stays silent (`waiting`) until that much is read ahead
    /// of it, and fades in; one about to run dry fades out. The frames that were silent.
    fn play(&mut self, at: &mut Option<u64>, waiting: &mut bool, pcm: &mut [f32], channels: usize, gain: f32, lead: u64) -> usize {
        let end = self.base + self.frames.len() as u64;
        let ch = channels.max(1);
        let n = pcm.len() / ch;
        let mut place = match *at {
            Some(p) => p,
            None if lead == 0 => self.played,
            None => {
                // Joins the others where they are if they play within `lead` of the end; else `lead` behind it, and
                // waits if that much is not read yet (the stream has just opened).
                let target = end.saturating_sub(lead);
                let joined = self.played != 0 && self.played >= target;
                let p = if joined { self.played } else { target }.clamp(self.base, end);
                *waiting = !joined && end - p < lead;
                p
            }
        }
        .clamp(self.base, end);
        let mut fade_in = false;
        if *waiting && end - place >= lead {
            (*waiting, fade_in) = (false, true);
        }
        let ahead = if *waiting { 0 } else { (end - place) as usize };
        if !*waiting && ahead < n {
            *waiting = true;
        }
        let playing = ahead.min(n);
        for (i, frame) in pcm.chunks_exact_mut(ch).enumerate() {
            let [l, r] = if i < playing {
                let f = self.frames[(place - self.base) as usize];
                place += 1;
                // Fades over 2.5 ms: in after waiting, out before running dry.
                let ramp = if fade_in { (i as f32 / FADE as f32).min(1.0) } else { 1.0 }
                    * if playing < n { ((playing - 1 - i) as f32 / FADE as f32).min(1.0) } else { 1.0 };
                [f[0] * ramp, f[1] * ramp]
            } else {
                [0.0; 2]
            };
            match frame {
                [m] => *m = (l + r) * 0.5 * gain,
                [a, b, ..] => (*a, *b) = (l * gain, r * gain),
                [] => {}
            }
        }
        *at = Some(place);
        self.played = self.played.max(place);
        n - playing
    }
}

/// The hashes of a station's packets, sorted: those of its own clips, those of clips other stations play too, and
/// those to silence (its DJ lines).
#[derive(Debug, Default, PartialEq)]
struct Index {
    own: Vec<u64>,
    shared: Vec<u64>,
    mute: Vec<u64>,
}

struct Live {
    index: Index,
    url: String,
    ffmpeg: String,
    gain: f32,
    /// The most frames kept.
    cap: usize,
    /// How far behind what has been read a stream plays, in frames (`LARP_LIVE_RADIO_LEAD_MS`).
    lead: u64,
    trace: bool,
    sound: Mutex<Sound>,
    /// When a stream last played the station (ms on `clock_ms`, 0: never).
    heard: AtomicU64,
    started: Once,
}

static PACKETS: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static FILLED: AtomicU64 = AtomicU64::new(0);
static STARVED: AtomicU64 = AtomicU64::new(0);

static LIVE: OnceLock<Option<Live>> = OnceLock::new();

/// The live radio, when it is set and its index has been read.
fn live() -> Option<&'static Live> {
    LIVE.get()?.as_ref()
}

fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The hashes of a `radioindex` file: `VRIX`, its version, how many are the station's own (version 2: how many are
/// shared too), and the hashes in that order. Version 1 (gta6-live-radio's own) has no shared ones.
fn index_in(bytes: &[u8]) -> Result<Index, String> {
    let long = match bytes.get(..8) {
        Some(b"VRIX\x01\0\0\0") => 1,
        Some(b"VRIX\x02\0\0\0") => 2,
        Some(b"VRIX\x03\0\0\0") => 3,
        _ => return Err("not a radioindex file".into()),
    };
    let (words, rest) = bytes[8..].as_chunks::<8>();
    let words: Vec<u64> = words.iter().map(|c| u64::from_le_bytes(*c)).collect();
    let Some((counts, hashes)) = words.split_at_checked(long) else { return Err("truncated".into()) };
    if !rest.is_empty() || counts.iter().fold(0u64, |a, &n| a.saturating_add(n)) != hashes.len() as u64 {
        return Err(format!("truncated ({counts:?} hashes declared, {} there)", hashes.len()));
    }
    let sorted = |h: &[u64]| {
        let mut h = h.to_vec();
        h.sort_unstable();
        h.dedup();
        h
    };
    let (own, rest) = hashes.split_at(counts[0] as usize);
    let (shared, mute) = rest.split_at(counts.get(1).map_or(rest.len(), |&n| n as usize));
    Ok(Index { own: sorted(own), shared: sorted(shared), mute: sorted(mute) })
}

/// `url` for the log, without what may be private in it (a name and password, a query).
fn shown(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or("");
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_owned() };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    format!("{scheme}://{}{path}", host.rsplit('@').next().unwrap_or(""))
}

/// Reads the settings and the index, once, on a thread of its own (an index is some 10 MB): called when the title
/// connects to the decoder. Nothing is started when the live radio is not set.
pub(crate) fn prepare() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let set = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let (Some(index), Some(url)) = (set("LARP_LIVE_RADIO_INDEX"), set("LARP_LIVE_RADIO_URL")) else { return };
        let spawned = std::thread::Builder::new().name("larp-radio-index".into()).spawn(move || {
            let read = std::fs::read(&index).map_err(|e| e.to_string()).and_then(|b| index_in(&b));
            let index = match read {
                Ok(i) => i,
                Err(e) => {
                    tracing::warn!("live radio: off, its index did not load: {index}: {e}");
                    return;
                }
            };
            let gain = set("LARP_LIVE_RADIO_GAIN").and_then(|v| v.parse::<f32>().ok()).filter(|g| g.is_finite());
            let ms = set("LARP_LIVE_RADIO_BUFFER_MS").and_then(|v| v.parse::<usize>().ok()).unwrap_or(6000);
            let lead = set("LARP_LIVE_RADIO_LEAD_MS").and_then(|v| v.parse::<usize>().ok()).unwrap_or(2000);
            let live = Live::new(
                index,
                url,
                set("LARP_LIVE_RADIO_FFMPEG").unwrap_or_else(|| "ffmpeg".into()),
                gain.unwrap_or(1.0).clamp(0.0, 4.0),
                ms.clamp(200, 20_000),
                lead.clamp(0, 10_000),
                larp_core::switch::on("LARP_LIVE_RADIO_TRACE"),
            );
            tracing::info!(
                hashes = live.index.own.len(),
                muted = live.index.mute.len(),
                shared = live.index.shared.len(),
                url = shown(&live.url),
                gain = live.gain,
                "live radio: on (LARP_LIVE_RADIO_*); the indexed station plays the stream"
            );
            let _ = LIVE.set(Some(live));
        });
        if let Err(e) = spawned {
            tracing::warn!("live radio: off, no thread to read its index: {e}");
        }
    });
}

/// A stream was activated, reset or deactivated: it may be any sound now.
pub(crate) fn reset(state: &mut StreamLive, stream: usize) {
    if let Some(live) = live().filter(|l| l.trace && !state.was_on && state.packets >= 25) {
        let now = clock_ms();
        let at = live.heard.load(Relaxed);
        if at != 0 && now.saturating_sub(at) < 15_000 {
            let head: String = state.head[..state.head_len as usize].iter().map(|b| format!("{b:02x}")).collect();
            tracing::info!(
                stream,
                packets = state.packets,
                matched = state.matched,
                seconds = now.saturating_sub(state.since_ms) as f64 / 1000.0,
                head,
                "live radio: another sound played beside the station"
            );
        }
    }
    *state = StreamLive::default();
}

/// Called with every packet the title has decoded and its samples (`channels` interleaved): replaces the samples
/// when the stream is the station.
pub(crate) fn after_decode(state: &mut StreamLive, stream: usize, packet: &[u8], pcm: &mut [f32], channels: usize) {
    if let Some(live) = live() {
        live.packet(state, stream, packet, pcm, channels);
    }
}

impl Live {
    fn new(index: Index, url: String, ffmpeg: String, gain: f32, ms: usize, lead_ms: usize, trace: bool) -> Live {
        Live {
            index,
            url,
            ffmpeg,
            gain,
            cap: RATE * ms / 1000,
            // At most half of what is kept, so that a stream that waited has its lead before older sound is dropped.
            lead: (RATE * lead_ms.min(ms / 2) / 1000) as u64,
            trace,
            sound: Mutex::new(Sound::default()),
            heard: AtomicU64::new(0),
            started: Once::new(),
        }
    }

    fn packet(&'static self, state: &mut StreamLive, stream: usize, packet: &[u8], pcm: &mut [f32], channels: usize) {
        self.look(state, stream, packet);
        if state.muting && !state.on {
            pcm.fill(0.0);
        }
        if state.on {
            self.started.call_once(|| self.start());
            let silent = self.lock().play(&mut state.at, &mut state.waiting, pcm, channels, self.gain, self.lead) as u64;
            STARVED.fetch_add(silent, Relaxed);
            FILLED.fetch_add((pcm.len() / channels.max(1)) as u64 - silent, Relaxed);
        }
        if PACKETS.fetch_add(1, Relaxed) % 50_000 == 49_999 {
            tracing::info!(
                packets = PACKETS.load(Relaxed),
                matched = HITS.load(Relaxed),
                frames_from_stream = FILLED.load(Relaxed),
                frames_starved = STARVED.load(Relaxed),
                "live radio: packets decoded so far"
            );
        }
    }

    /// Whether the stream is the station, with the packet it plays now.
    fn look(&self, state: &mut StreamLive, stream: usize, packet: &[u8]) {
        if self.trace {
            if state.packets == 0 {
                state.since_ms = clock_ms();
            }
            if state.head_len == 0 && packet.len() >= MIN_PACKET {
                state.head.copy_from_slice(&packet[..MIN_PACKET]);
                state.head_len = MIN_PACKET as u8;
            }
        }
        state.packets = state.packets.saturating_add(1);
        if packet.len() >= MIN_PACKET {
            let hash = fnv64(packet);
            if !self.index.mute.is_empty() {
                let heard = self.heard.load(Relaxed);
                let near = heard != 0 && clock_ms().saturating_sub(heard) <= SHARED_AFTER;
                if self.index.mute.binary_search(&hash).is_ok() {
                    if near && !state.muting {
                        state.muting = true;
                        if self.trace {
                            tracing::info!(stream, "live radio: a DJ line of the station plays on this stream; silenced");
                        }
                    }
                    state.mute_misses = 0;
                } else if state.muting {
                    state.mute_misses = state.mute_misses.saturating_add(1);
                    if state.mute_misses >= LEAVE {
                        state.muting = false;
                    }
                }
            }
            // (A shared clip that plays on as the station stays the station's, however long it is.)
            let shared = || {
                let heard = self.heard.load(Relaxed);
                let ours = state.on || (heard != 0 && clock_ms().saturating_sub(heard) <= SHARED_AFTER);
                ours && self.index.shared.binary_search(&hash).is_ok()
            };
            if self.index.own.binary_search(&hash).is_ok() || shared() {
                HITS.fetch_add(1, Relaxed);
                state.matched = state.matched.saturating_add(1);
                state.hits = state.hits.saturating_add(1);
                state.misses = 0;
            } else {
                state.misses = state.misses.saturating_add(1);
                state.hits = 0;
            }
        }
        if !state.on && state.hits >= ENTER {
            (state.on, state.was_on) = (true, true);
            tracing::info!(stream, "live radio: the station plays on this stream; the live stream takes its place");
        } else if state.on && state.misses >= LEAVE {
            (state.on, state.at) = (false, None);
            tracing::info!(stream, "live radio: this stream no longer plays the station");
        }
        if state.on {
            self.heard.store(clock_ms().max(1), Relaxed);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Sound> {
        self.sound.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start(&'static self) {
        let spawned = std::thread::Builder::new().name("larp-live-radio".into()).spawn(move || {
            let mut wait = 3;
            loop {
                wait = if self.read() { 3 } else { (wait * 2).min(60) };
                tracing::warn!("live radio: the stream ended or did not open; opened again in {wait} s");
                std::thread::sleep(Duration::from_secs(wait));
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("live radio: no reader thread: {e}");
        }
    }

    /// Reads the stream through ffmpeg until it ends or fails; whether any sound came.
    fn read(&self) -> bool {
        let mut command = Command::new(&self.ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        // (Options of ffmpeg's http reader alone: it refuses them for anything else.)
        if self.url.starts_with("http://") || self.url.starts_with("https://") {
            command.args(["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_delay_max", "5"]);
        }
        command
            .args(["-i", &self.url, "-vn", "-f", "f32le", "-ac", "2", "-ar", "48000", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            // Above the game's own threads: a CPU-bound game must not starve the stream.
            const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
            command.creation_flags(CREATE_NO_WINDOW | ABOVE_NORMAL_PRIORITY_CLASS);
        }
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(ffmpeg = self.ffmpeg, "live radio: ffmpeg did not start: {e}");
                return false;
            }
        };
        tracing::info!(url = shown(&self.url), "live radio: stream opened");
        let mut came = false;
        if let Some(mut out) = child.stdout.take() {
            let mut buf = vec![0u8; 16 * 1024];
            // Bytes at the start of `buf` of a frame not read whole yet.
            let mut kept = 0;
            while let Ok(n @ 1..) = out.read(&mut buf[kept..]) {
                came = true;
                let have = kept + n;
                let whole = have & !7;
                self.lock().push(&buf[..whole], self.cap);
                buf.copy_within(whole..have, 0);
                kept = have - whole;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        came
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A packet of the station (`seed` under 100), of a clip others play too (under 200), of its DJ's lines (300 to
    /// 399) or of another sound.
    fn packet(seed: u32) -> Vec<u8> {
        (0..64u32).map(|i| (seed.wrapping_mul(2_654_435_761).wrapping_add(i * 97) >> 7) as u8).collect()
    }

    fn station() -> &'static Live {
        let hashes = |seeds: std::ops::Range<u32>| {
            let mut h: Vec<u64> = seeds.map(|i| fnv64(&packet(i))).collect();
            h.sort_unstable();
            h
        };
        let index = Index { own: hashes(0..100), shared: hashes(100..200), mute: hashes(300..400) };
        let live = Box::leak(Box::new(Live::new(index, String::new(), String::new(), 1.0, 1000, 0, false)));
        // (No ffmpeg in a test.)
        live.started.call_once(|| {});
        live
    }

    fn frames(from: u32, count: u32) -> Vec<u8> {
        (from..from + count).flat_map(|i| [i as f32, -(i as f32)]).flat_map(f32::to_le_bytes).collect()
    }

    #[test]
    fn fnv_matches_reference() {
        assert_eq!(fnv64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn index_reads_and_refuses() {
        let mut file = b"VRIX\x01\0\0\0\x02\0\0\0\0\0\0\0".to_vec();
        file.extend(9u64.to_le_bytes());
        file.extend(3u64.to_le_bytes());
        assert_eq!(index_in(&file), Ok(Index { own: vec![3, 9], shared: vec![], mute: vec![] }));
        let mut two = b"VRIX\x02\0\0\0\x02\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0".to_vec();
        for h in [9u64, 3, 5] {
            two.extend(h.to_le_bytes());
        }
        assert_eq!(index_in(&two), Ok(Index { own: vec![3, 9], shared: vec![5], mute: vec![] }));
        assert!(index_in(&two[..two.len() - 8]).is_err());
        assert!(index_in(&file[..31]).is_err());
        assert!(index_in(b"VRIX").is_err());
        assert!(index_in(&[0; 32]).is_err());
    }

    #[test]
    fn the_log_shows_no_secret() {
        assert_eq!(shown("https://me:pw@host:8000/radio.mp3?token=1"), "https://host:8000/radio.mp3");
        assert_eq!(shown("https://host"), "https://host");
    }

    #[test]
    fn off_changes_nothing() {
        let mut s = StreamLive::default();
        let mut pcm = [1.0f32; 4];
        after_decode(&mut s, 0, &packet(0), &mut pcm, 2);
        assert_eq!(pcm, [1.0; 4]);
    }

    #[test]
    fn the_station_is_replaced_and_nothing_else() {
        let live = station();
        live.lock().push(&frames(1, 1000), live.cap);
        let mut s = StreamLive::default();
        let play = |s: &mut StreamLive, seed: u32| {
            let mut pcm = [9.0f32; 4];
            live.packet(s, 0, &packet(seed), &mut pcm, 2);
            pcm
        };
        // Another sound, and the station's first packets: the title's own samples.
        for seed in (1000..1050).chain(0..3) {
            assert_eq!(play(&mut s, seed), [9.0; 4]);
        }
        // From the fourth on, the stream, in order.
        assert_eq!(play(&mut s, 3), [1.0, -1.0, 2.0, -2.0]);
        assert_eq!(play(&mut s, 4), [3.0, -3.0, 4.0, -4.0]);
        // A few that do not match are still the station; a run of them is not.
        for seed in 2000..2023 {
            assert_ne!(play(&mut s, seed), [9.0; 4]);
        }
        assert_eq!(play(&mut s, 2023), [9.0; 4]);
        // A slot given to another sound starts over.
        for seed in 10..14 {
            play(&mut s, seed);
        }
        assert!(s.on);
        reset(&mut s, 0);
        assert_eq!(play(&mut s, 14), [9.0; 4]);
    }

    #[test]
    fn a_shared_clip_is_the_stations_only_after_it() {
        let live = station();
        live.lock().push(&frames(1, 1000), live.cap);
        let play = |s: &mut StreamLive, seed: u32| {
            let mut pcm = [9.0f32; 4];
            live.packet(s, 0, &packet(seed), &mut pcm, 2);
            pcm != [9.0; 4]
        };
        // Another station's adverts, with the station not heard.
        let mut s = StreamLive::default();
        assert!((100..150).all(|seed| !play(&mut s, seed)));
        // The station, then its adverts on another stream.
        let mut own = StreamLive::default();
        assert!((0..10).map(|seed| play(&mut own, seed)).last().unwrap());
        let mut advert = StreamLive::default();
        assert!((100..110).map(|seed| play(&mut advert, seed)).last().unwrap());
        // Heard too long ago: another station's again.
        live.heard.store(1, Relaxed);
        std::thread::sleep(Duration::from_millis(SHARED_AFTER + 200));
        let mut later = StreamLive::default();
        assert!((110..150).all(|seed| !play(&mut later, seed)));
        // One already playing as the station plays on.
        assert!(play(&mut advert, 111));
    }

    #[test]
    fn index_reads_lines_to_silence() {
        let mut three = b"VRIX\x03\0\0\0".to_vec();
        for n in [1u64, 1, 2, 9, 5, 7, 4] {
            three.extend(n.to_le_bytes());
        }
        assert_eq!(index_in(&three), Ok(Index { own: vec![9], shared: vec![5], mute: vec![4, 7] }));
        three.truncate(three.len() - 8);
        assert!(index_in(&three).is_err());
    }

    #[test]
    fn the_djs_lines_are_silenced_while_the_station_is_heard() {
        let live = station();
        live.lock().push(&frames(1, 1000), live.cap);
        let play = |s: &mut StreamLive, seed: u32| {
            let mut pcm = [9.0f32; 4];
            live.packet(s, 0, &packet(seed), &mut pcm, 2);
            pcm
        };
        // The station not heard: its DJ's lines play (another station could have them).
        live.heard.store(0, Relaxed);
        let mut early = StreamLive::default();
        assert!((300..310).all(|seed| play(&mut early, seed) == [9.0; 4]));
        // The station heard: a line on another stream is silent, from its first packet.
        let mut radio = StreamLive::default();
        (0..10).for_each(|seed| {
            play(&mut radio, seed);
        });
        let mut line = StreamLive::default();
        assert_eq!(play(&mut line, 310), [0.0; 4]);
        // Short gaps in the line stay silent; a run of other sound is heard again.
        for seed in 2000..2023 {
            assert_eq!(play(&mut line, seed), [0.0; 4]);
        }
        assert_eq!(play(&mut line, 2023), [9.0; 4]);
        // The station itself is not silenced by it.
        assert_ne!(play(&mut radio, 10), [0.0; 4]);
    }

    #[test]
    fn two_streams_play_the_same_sound() {
        let mut sound = Sound::default();
        sound.push(&frames(0, 100), 100);
        let (mut a, mut b) = (None, None);
        let (mut wa, mut wb) = (false, false);
        let mut pcm = [0.0f32; 20];
        assert_eq!(sound.play(&mut a, &mut wa, &mut pcm, 2, 1.0, 0), 0);
        // One that starts joins where the other is; then each has its own place.
        sound.play(&mut b, &mut wb, &mut pcm, 2, 1.0, 0);
        assert_eq!(pcm[0], 10.0);
        sound.play(&mut a, &mut wa, &mut pcm, 2, 1.0, 0);
        assert_eq!(pcm[0], 10.0);
    }

    #[test]
    fn old_sound_is_dropped_and_its_end_is_silence() {
        let mut sound = Sound::default();
        sound.push(&frames(0, 150), 100);
        let mut at = Some(7);
        let mut waiting = false;
        let mut mono = [9.0f32; 101];
        assert_eq!(sound.play(&mut at, &mut waiting, &mut mono, 1, 2.0, 0), 1);
        assert_eq!((mono[0], mono[100], at, waiting), (0.0, 0.0, Some(150), true));
        let mut stereo = [9.0f32; 2];
        (at, waiting) = (None, false);
        sound.push(&frames(150, 1), 100);
        sound.play(&mut at, &mut waiting, &mut stereo, 2, 2.0, 0);
        assert_eq!(stereo, [300.0, -300.0]);
    }

    #[test]
    fn a_stream_plays_its_lead_behind_and_waits_for_it_again_when_dry() {
        let mut sound = Sound::default();
        let (mut at, mut waiting) = (None, false);
        let mut pcm = vec![9.0f32; 2 * 200];
        // Not yet `lead` (1000) read: silence, waiting at the start.
        sound.push(&frames(0, 600), 4000);
        assert_eq!(sound.play(&mut at, &mut waiting, &mut pcm, 2, 1.0, 1000), 200);
        assert!(waiting && pcm.iter().all(|&v| v == 0.0));
        // Once it is: from where it waited, faded in.
        sound.push(&frames(600, 600), 4000);
        assert_eq!(sound.play(&mut at, &mut waiting, &mut pcm, 2, 1.0, 1000), 0);
        assert!(!waiting);
        assert_eq!(pcm[0], 0.0);
        assert!(pcm[2 * 10] > 0.0 && pcm[2 * 10] < 10.0, "half way in at frame 10: {}", pcm[2 * 10]);
        assert_eq!(pcm[2 * 150], 150.0);
        // It runs dry: what is left, faded out, then silence, and it waits again.
        let mut long = vec![9.0f32; 2 * 1200];
        assert_eq!(sound.play(&mut at, &mut waiting, &mut long, 2, 1.0, 1000), 200);
        assert!(waiting);
        assert_eq!(long[2 * 999], 0.0);
        assert_eq!(long[2 * 800], 1000.0);
        assert_eq!(&long[2 * 1000..], &vec![0.0; 2 * 200][..]);
        // A stream that starts once plenty is read joins `lead` behind the end, and plays at once.
        sound.push(&frames(1200, 3000), 4000);
        let (mut b, mut wb) = (None, false);
        assert_eq!(sound.play(&mut b, &mut wb, &mut pcm, 2, 1.0, 1000), 0);
        assert_eq!(b, Some(4200 - 1000 + 200));
    }

    /// The whole reader with a real ffmpeg (`LARP_TEST_RADIO_URL`, or a file): `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs ffmpeg and LARP_TEST_RADIO_URL"]
    fn reads_a_stream() {
        let url = std::env::var("LARP_TEST_RADIO_URL").expect("LARP_TEST_RADIO_URL");
        let live: &'static Live = Box::leak(Box::new(Live::new(Index::default(), url, "ffmpeg".into(), 1.0, 3000, 1000, false)));
        std::thread::spawn(|| live.read());
        std::thread::sleep(Duration::from_secs(10));
        let mut pcm = vec![0f32; RATE];
        let mut waiting = false;
        live.lock().play(&mut None, &mut waiting, &mut pcm, 2, 1.0, live.lead);
        assert_eq!(live.lock().play(&mut None, &mut waiting, &mut pcm, 2, 1.0, live.lead), 0, "half a second of sound");
        let loud = pcm.iter().fold(0f32, |m, v| m.max(v.abs()));
        println!("loudest sample {loud}");
        assert!(loud > 0.001 && loud < 4.0);
    }
}
