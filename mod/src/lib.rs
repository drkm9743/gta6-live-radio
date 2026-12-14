//! kultura-breakz.dll: the live radio as a VODKA native mod.
//!
//! VODKA loads every `.dll` in the `mods` folder beside `vodka.exe` before it maps the title. This one waits for the
//! title's image, then, once VODKA has bound its imports and before the title runs, points three of its import slots
//! at functions of its own: `XApuConnect`, `XApuDequeueResult` and `XApuDisconnect` of `xapu.dll` (the console's
//! Opus decoder, which VODKA implements). Each calls VODKA's own; a decoded packet's samples then go through the same
//! live radio as the patched `vodka.exe` (`live_radio.rs`, the very same file), before the title reads them. No
//! `vodka.exe` of our own: the official one, updated by its launcher.
//!
//! The same settings as the patch: `LARP_LIVE_RADIO_INDEX` and `LARP_LIVE_RADIO_URL` (and the other
//! `LARP_LIVE_RADIO_*`), which `scripts/Set-LiveRadio.ps1 -Vodka` sets. What it does goes to
//! `%LOCALAPPDATA%\gta6-live-radio\kultura-breakz.log`. It does nothing under a `vodka.exe` that has the live radio
//! built in (the patch), so that the two never both replace the same sound.

// Off Windows (the tests) nothing calls the decoder's side.
#![cfg_attr(not(any(windows, check_windows)), allow(dead_code))]

mod apu;
#[rustfmt::skip] // VODKA's file, as the patch puts it there: kept byte for byte.
mod live_radio;
mod pe;
#[cfg(any(windows, check_windows))]
mod win;

/// Text only a `vodka.exe` with the live-radio patch holds: under one, the mod stays off.
pub const PATCHED_MARKER: &[u8] = b"live radio: on (LARP_LIVE_RADIO_*)";

/// Whether `exe` (a `vodka.exe`'s bytes) has the live radio built in.
pub fn has_live_radio_built_in(exe: &[u8]) -> bool {
    exe.windows(PATCHED_MARKER.len()).any(|w| w == PATCHED_MARKER)
}

/// The settings the live radio needs, as `live_radio::prepare` reads them.
pub fn configured() -> bool {
    let set = |name: &str| std::env::var(name).is_ok_and(|v| !v.trim().is_empty());
    set("LARP_LIVE_RADIO_INDEX") && set("LARP_LIVE_RADIO_URL")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_marker_is_what_the_patch_logs() {
        let module = include_str!("live_radio.rs");
        let marker = std::str::from_utf8(super::PATCHED_MARKER).unwrap();
        assert!(module.contains(marker), "live_radio.rs no longer logs {marker:?}");
        assert!(super::has_live_radio_built_in(format!("..{marker}..").as_bytes()));
        assert!(!super::has_live_radio_built_in(b"live radio: off"));
    }
}
