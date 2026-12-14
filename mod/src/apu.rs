//! The results of the title's audio decoder (`xapu.dll`, which VODKA implements) as they reach the title: the live
//! radio sees each decoded packet there, with its samples, and changes them in place before the title reads them.
//!
//! The structures are the title's (the console's `xapu.dll` ABI), as VODKA's `larp-hle/src/modules/apu.rs` declares
//! them: VODKA has to keep them, or the title would not run.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::live_radio::{self, StreamLive};

pub const ACTIVATE: u32 = 1;
pub const DEACTIVATE: u32 = 2;
pub const PROCESS: u32 = 3;
pub const RESET: u32 = 5;
/// A connection option: stereo output as all the left samples, then all the right ones.
pub const DEINTERLEAVED_OUTPUT: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ConnectInput {
    pub process: u32,
    pub streams: u32,
    pub commands_per_stream: u32,
    pub memory: u32,
    pub frames_per_output: u32,
    pub options: u32,
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct CommandId {
    pub kind: u32,
    pub stream: u32,
    pub sequence: u32,
    pub options: u32,
    pub context: u64,
}

#[repr(C, packed)]
#[derive(Clone, Copy, Debug)]
pub struct ApuResult {
    pub id: CommandId,
    pub state: u32,
    pub state_data: u64,
    pub usec: u64,
    pub error: i32,
    pub frames: u32,
    pub output_length: u32,
    pub output: *mut u8,
    pub pitch: f32,
    pub input_length: u32,
    pub input: *const u8,
}

const _: () = assert!(size_of::<ApuResult>() == 80 && size_of::<CommandId>() == 24 && size_of::<ConnectInput>() == 24);

/// What is done with a decoded packet's samples: [`live_radio::after_decode`], or a stand-in in the tests.
pub type Decoded = fn(&mut StreamLive, usize, &[u8], &mut [f32], usize);

#[derive(Default)]
struct State {
    /// Each connection's options, from `XApuConnect`.
    connections: HashMap<usize, u32>,
    /// Each stream's live-radio state, by connection and stream.
    streams: HashMap<(usize, u32), StreamLive>,
    /// Interleaved samples of the packet at hand.
    pcm: Vec<f32>,
    /// Results of a connection this mod did not see connect (its options are not known): said once.
    unknown_said: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(State::default))
}

/// The title connected to the decoder: `handle` is its connection.
pub fn connected(handle: usize, options: u32) {
    with(|s| {
        s.connections.insert(handle, options);
        s.streams.retain(|(c, _), _| *c != handle);
    });
}

pub fn disconnected(handle: usize) {
    with(|s| {
        s.connections.remove(&handle);
        s.streams.retain(|(c, _), _| *c != handle);
    });
}

/// A result the title has just taken from `handle`: a decoded packet's samples go through `decoded`, in place.
///
/// # Safety
/// `result` is a result the decoder has just given: for a decoded packet, its input and output point at the
/// title's memory, `input_length` and `output_length` bytes.
pub unsafe fn on_result(handle: usize, result: &ApuResult, decoded: Decoded) {
    let r = *result;
    let (kind, stream) = (r.id.kind, r.id.stream);
    with(|s| match kind {
        ACTIVATE | DEACTIVATE | RESET => {
            let state = s.streams.entry((handle, stream)).or_default();
            live_radio::reset(state, stream as usize);
        }
        PROCESS => {
            let (frames, bytes, output, input, input_length) =
                (r.frames, r.output_length, r.output, r.input, r.input_length);
            if r.error != 0 || frames == 0 || output.is_null() || input.is_null() || input_length == 0 {
                return;
            }
            let Some(&options) = s.connections.get(&handle) else {
                if !s.unknown_said {
                    s.unknown_said = true;
                    tracing::warn!(
                        "live radio: the title connected to the decoder before this mod was in place; the radio plays as usual"
                    );
                }
                return;
            };
            let frames = frames as usize;
            let channels = bytes as usize / (4 * frames);
            if !(1..=2).contains(&channels) || channels * frames * 4 != bytes as usize {
                return;
            }
            let split = options & DEINTERLEAVED_OUTPUT != 0 && channels == 2;
            let n = frames * channels;
            let mut pcm = std::mem::take(&mut s.pcm);
            pcm.clear();
            pcm.resize(n, 0.0);
            // SAFETY: the decoder wrote `bytes` bytes of f32 samples at `output` (the title's memory, unaligned).
            let at = |i: usize| unsafe { output.add(4 * i).cast::<[u8; 4]>().read_unaligned() };
            for (i, v) in pcm.iter_mut().enumerate() {
                let from = if split { (i % 2) * frames + i / 2 } else { i };
                *v = f32::from_le_bytes(at(from));
            }
            // SAFETY: the packet the decoder read, `input_length` bytes of the title's memory.
            let packet = unsafe { std::slice::from_raw_parts(input, input_length as usize) };
            let state = s.streams.entry((handle, stream)).or_default();
            decoded(state, stream as usize, packet, &mut pcm, channels);
            for (i, v) in pcm.iter().enumerate() {
                let to = if split { (i % 2) * frames + i / 2 } else { i };
                // SAFETY: as above, inside the `bytes` the decoder wrote.
                unsafe { output.add(4 * to).cast::<[u8; 4]>().write_unaligned(v.to_le_bytes()) };
            }
            s.pcm = pcm;
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(kind: u32, stream: u32, packet: &[u8], out: &mut [u8], frames: u32) -> ApuResult {
        ApuResult {
            id: CommandId {
                kind,
                stream,
                sequence: 0,
                options: 0,
                context: 0,
            },
            state: 0,
            state_data: 0,
            usec: 0,
            error: 0,
            frames,
            output_length: out.len() as u32,
            output: out.as_mut_ptr(),
            pitch: 1.0,
            input_length: packet.len() as u32,
            input: packet.as_ptr(),
        }
    }

    fn samples(out: &[u8]) -> Vec<f32> {
        out.chunks(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect()
    }

    fn bytes(v: &[f32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// Stands in for the live radio: the left channel becomes 10+frame, the right 20+frame (interleaved order),
    /// on stream 7 only; counts the packets it sees.
    fn mark(state: &mut StreamLive, stream: usize, packet: &[u8], pcm: &mut [f32], channels: usize) {
        assert_eq!(packet, b"opus");
        if stream != 7 {
            return;
        }
        let _ = state;
        for (i, v) in pcm.iter_mut().enumerate() {
            *v = if channels == 2 {
                [10.0, 20.0][i % 2] + (i / 2) as f32
            } else {
                30.0 + i as f32
            };
        }
    }

    #[test]
    fn interleaved_and_deinterleaved_stereo_and_mono() {
        let (a, b) = (0x1000usize, 0x2000usize);
        connected(a, 0);
        connected(b, DEINTERLEAVED_OUTPUT);
        // Interleaved stereo: L R L R L R.
        let mut out = bytes(&[0.0; 6]);
        unsafe { on_result(a, &result(PROCESS, 7, b"opus", &mut out, 3), mark) };
        assert_eq!(samples(&out), [10.0, 20.0, 11.0, 21.0, 12.0, 22.0]);
        // Deinterleaved: L L L R R R.
        let mut out = bytes(&[0.0; 6]);
        unsafe { on_result(b, &result(PROCESS, 7, b"opus", &mut out, 3), mark) };
        assert_eq!(samples(&out), [10.0, 11.0, 12.0, 20.0, 21.0, 22.0]);
        // Mono under the deinterleaved option is just mono.
        let mut out = bytes(&[0.0; 3]);
        unsafe { on_result(b, &result(PROCESS, 7, b"opus", &mut out, 3), mark) };
        assert_eq!(samples(&out), [30.0, 31.0, 32.0]);
        disconnected(a);
        disconnected(b);
    }

    #[test]
    fn other_streams_errors_and_unknown_connections_stay_as_they_are() {
        let c = 0x3000usize;
        connected(c, 0);
        let mut out = bytes(&[0.5; 4]);
        unsafe { on_result(c, &result(PROCESS, 3, b"opus", &mut out, 2), mark) };
        assert_eq!(samples(&out), [0.5; 4]);
        let mut r = result(PROCESS, 7, b"opus", &mut out, 2);
        r.error = -1;
        unsafe { on_result(c, &r, mark) };
        assert_eq!(samples(&out), [0.5; 4]);
        // A connection made before the mod was in place.
        unsafe { on_result(0x4000, &result(PROCESS, 7, b"opus", &mut out, 2), mark) };
        assert_eq!(samples(&out), [0.5; 4]);
        // Lengths that do not add up.
        let mut odd = bytes(&[0.5; 5]);
        unsafe { on_result(c, &result(PROCESS, 7, b"opus", &mut odd, 2), mark) };
        assert_eq!(samples(&odd), [0.5; 5]);
        // Activate / reset / deactivate pass through.
        for kind in [ACTIVATE, RESET, DEACTIVATE] {
            unsafe { on_result(c, &result(kind, 7, b"", &mut [], 0), mark) };
        }
        disconnected(c);
    }

    #[test]
    fn unaligned_output() {
        let c = 0x5000usize;
        connected(c, 0);
        let mut buf = [0u8; 4 * 4 + 1];
        let out = &mut buf[1..];
        unsafe { on_result(c, &result(PROCESS, 7, b"opus", out, 2), mark) };
        assert_eq!(samples(out), [10.0, 20.0, 11.0, 21.0]);
        disconnected(c);
    }
}
