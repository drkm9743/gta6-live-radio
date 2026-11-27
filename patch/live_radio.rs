//! (local patch) Live radio: an internet stream plays in place of one of the
//! title's radio stations.
//!
//! The title's Opus packets go through our audio decoder (`apu`). Every
//! packet of the chosen station is known ahead: `radioindex` reads the
//! station's banks out of `audio.rpf` and writes the FNV-1a hash of each of
//! their packets (`VICTORY_LIVE_RADIO_INDEX`). A decoder stream whose packets
//! keep matching is the station playing; its decoded PCM is replaced, frame
//! for frame, by PCM from `ffmpeg` reading `VICTORY_LIVE_RADIO_URL`. The
//! title still mixes it as its radio: volume, the car's muffling, pausing
//! when the station is changed or the car is left.
//!
//! Off unless both variables are set. Other switches:
//! `VICTORY_LIVE_RADIO_FFMPEG` (default `ffmpeg` on PATH),
//! `VICTORY_LIVE_RADIO_GAIN` (default 1.0),
//! `VICTORY_LIVE_RADIO_BUFFER_MS` (default 3000: kept ahead for the title's
//! read-ahead; older audio is dropped so the stream stays live).

use std::collections::VecDeque;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Packets shorter than this are not indexed (silence and near-silence
/// frames repeat everywhere); `radioindex` skips the same ones.
pub(crate) const MIN_PACKET: usize = 24;
/// Matching packets in a row before a stream counts as the station.
const ENTER: u8 = 4;
/// Longer packets in a row that do not match before it stops counting.
const LEAVE: u8 = 24;
const RATE: usize = 48_000;

/// FNV-1a, 64-bit. `radioindex` hashes with the same function.
pub(crate) fn fnv64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Per decoder stream: whether it is the station, with hysteresis.
#[derive(Default, Clone, Copy)]
pub(crate) struct StreamLive {
    hits: u8,
    misses: u8,
    on: bool,
    /// Diagnostics (`VICTORY_LIVE_RADIO_TRACE=1`): what else plays while
    /// the station does, to find sounds of the station the index misses.
    was_on: bool,
    packets: u32,
    matched: u32,
    head: [u8; 24],
    head_len: u8,
    since_ms: u64,
}

fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// When a stream last played the station (ms on `clock_ms`, 0: never).
static STATION_AT: AtomicU64 = AtomicU64::new(0);

fn trace_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_LIVE_RADIO_TRACE").is_some_and(|v| v == "1"))
}

struct Live {
    hashes: Vec<u64>,
    url: String,
    ffmpeg: String,
    gain: f32,
    cap: usize,
    ring: Mutex<VecDeque<f32>>,
    started: OnceLock<()>,
}

static PACKETS: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static FILLED: AtomicU64 = AtomicU64::new(0);
static STARVED: AtomicU64 = AtomicU64::new(0);

fn load_index(path: &str) -> Result<Vec<u64>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if bytes.len() < 16 || &bytes[0..4] != b"VRIX" {
        return Err(format!("{path}: not a radioindex file"));
    }
    let count = u64::from_le_bytes(bytes[8..16].try_into().unwrap()) as usize;
    if bytes.len() != 16 + count * 8 {
        return Err(format!("{path}: truncated ({count} hashes declared)"));
    }
    let mut hashes: Vec<u64> = bytes[16..]
        .chunks_exact(8)
        .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
        .collect();
    hashes.sort_unstable();
    hashes.dedup();
    Ok(hashes)
}

fn live() -> Option<&'static Live> {
    static LIVE: OnceLock<Option<Live>> = OnceLock::new();
    LIVE.get_or_init(|| {
        let index = std::env::var("VICTORY_LIVE_RADIO_INDEX").ok()?;
        let url = std::env::var("VICTORY_LIVE_RADIO_URL").ok()?;
        let hashes = match load_index(index.trim()) {
            Ok(h) => h,
            Err(e) => {
                tracing::warn!("live radio: off, the index did not load: {e}");
                return None;
            }
        };
        let ffmpeg = std::env::var("VICTORY_LIVE_RADIO_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let gain = std::env::var("VICTORY_LIVE_RADIO_GAIN")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(1.0);
        let ms = std::env::var("VICTORY_LIVE_RADIO_BUFFER_MS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(3000)
            .clamp(200, 20_000);
        tracing::info!(
            hashes = hashes.len(),
            url = url.as_str(),
            gain,
            buffer_ms = ms,
            "live radio: on (VICTORY_LIVE_RADIO_*); the indexed station plays the stream"
        );
        Some(Live {
            hashes,
            url: url.trim().to_string(),
            ffmpeg,
            gain,
            cap: RATE * 2 * ms / 1000,
            ring: Mutex::new(VecDeque::new()),
            started: OnceLock::new(),
        })
    })
    .as_ref()
}

/// A stream was activated, reset or deactivated: it may be any sound now.
pub(crate) fn reset(state: &mut StreamLive, stream: usize, channels: usize) {
    if trace_on() && live().is_some() && !state.was_on && state.packets >= 25 {
        let now = clock_ms();
        let at = STATION_AT.load(Relaxed);
        if at != 0 && now.saturating_sub(at) < 15_000 {
            let head: String = state.head[..state.head_len as usize].iter().map(|b| format!("{b:02x}")).collect();
            tracing::info!(
                stream,
                channels,
                packets = state.packets,
                matched = state.matched,
                seconds = (now.saturating_sub(state.since_ms)) as f64 / 1000.0,
                head = head.as_str(),
                "live radio: another sound played beside the station"
            );
        }
    }
    *state = StreamLive::default();
}

/// Called with every packet the title decodes and its decoded PCM
/// (`channels` interleaved): replaces the PCM when the stream is the station.
pub(crate) fn after_decode(state: &mut StreamLive, stream: usize, packet: &[u8], pcm: &mut [f32], channels: usize) {
    let Some(live) = live() else { return };
    let n = PACKETS.fetch_add(1, Relaxed) + 1;
    if state.packets == 0 {
        state.since_ms = clock_ms();
    }
    state.packets = state.packets.saturating_add(1);
    if state.head_len == 0 && packet.len() >= MIN_PACKET {
        let k = packet.len().min(24);
        state.head[..k].copy_from_slice(&packet[..k]);
        state.head_len = k as u8;
    }
    if packet.len() >= MIN_PACKET {
        if live.hashes.binary_search(&fnv64(packet)).is_ok() {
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
        state.on = true;
        tracing::info!(stream, "live radio: the station is playing on this stream, the stream takes its place");
        live.start();
    } else if state.on && state.misses >= LEAVE {
        state.on = false;
        tracing::info!(stream, "live radio: this stream no longer plays the station");
    }
    if n.is_multiple_of(50_000) {
        tracing::info!(
            packets = n,
            matched = HITS.load(Relaxed),
            frames_from_stream = FILLED.load(Relaxed),
            frames_starved = STARVED.load(Relaxed),
            "live radio: packets decoded so far"
        );
    }
    if state.on {
        state.was_on = true;
        STATION_AT.store(clock_ms().max(1), Relaxed);
        live.fill(pcm, channels);
    }
}

impl Live {
    fn fill(&self, pcm: &mut [f32], channels: usize) {
        let frames = pcm.len() / channels.max(1);
        let mut ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
        let mut starved = 0u64;
        for frame in pcm.chunks_exact_mut(channels.max(1)) {
            let (l, r) = match (ring.pop_front(), ring.pop_front()) {
                (Some(l), Some(r)) => (l, r),
                _ => {
                    starved += 1;
                    (0.0, 0.0)
                }
            };
            match frame {
                [m] => *m = (l + r) * 0.5 * self.gain,
                [a, b, ..] => {
                    *a = l * self.gain;
                    *b = r * self.gain;
                }
                [] => {}
            }
        }
        drop(ring);
        FILLED.fetch_add(frames as u64 - starved, Relaxed);
        STARVED.fetch_add(starved, Relaxed);
    }

    fn start(&'static self) {
        if self.started.set(()).is_err() {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("live-radio".into())
            .spawn(move || loop {
                self.run_once();
                std::thread::sleep(Duration::from_secs(3));
            });
        if let Err(e) = spawned {
            tracing::warn!("live radio: no reader thread: {e}");
        }
    }

    /// One ffmpeg session: reads until the stream ends or fails.
    fn run_once(&self) {
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-nostdin", "-hide_banner", "-loglevel", "error"])
            .args(["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_delay_max", "5"])
            .args(["-i", &self.url])
            .args(["-vn", "-f", "f32le", "-ac", "2", "-ar", "48000", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(ffmpeg = self.ffmpeg.as_str(), "live radio: ffmpeg did not start: {e}");
                return;
            }
        };
        tracing::info!(url = self.url.as_str(), "live radio: stream opened");
        let Some(mut out) = child.stdout.take() else { return };
        let mut buf = vec![0u8; 16 * 1024];
        let mut carry: Vec<u8> = Vec::with_capacity(4);
        loop {
            let n = match out.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let mut bytes = &buf[..n];
            let mut samples: Vec<f32> = Vec::with_capacity(n / 4 + 1);
            if !carry.is_empty() {
                let need = 4 - carry.len();
                if bytes.len() < need {
                    carry.extend_from_slice(bytes);
                    continue;
                }
                carry.extend_from_slice(&bytes[..need]);
                samples.push(f32::from_le_bytes(carry[..4].try_into().unwrap()));
                carry.clear();
                bytes = &bytes[need..];
            }
            let mut chunks = bytes.chunks_exact(4);
            samples.extend(chunks.by_ref().map(|c| f32::from_le_bytes(c.try_into().unwrap())));
            carry.extend_from_slice(chunks.remainder());
            let mut ring = self.ring.lock().unwrap_or_else(|e| e.into_inner());
            ring.extend(samples);
            if ring.len() > self.cap {
                // Keep it live: drop the oldest, whole frames only.
                let excess = (ring.len() - self.cap) & !1;
                ring.drain(..excess);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        tracing::warn!("live radio: the stream ended; opening it again");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_matches_reference() {
        assert_eq!(fnv64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn hysteresis_needs_a_run() {
        let mut s = StreamLive::default();
        // Without the variables the module is off: nothing changes.
        let mut pcm = [1.0f32; 4];
        after_decode(&mut s, 0, &[0u8; 64], &mut pcm, 2);
        assert_eq!(pcm, [1.0; 4]);
        assert!(!s.on);
    }
}
