//! The one piece of VODKA's `larp-core` that `live_radio.rs` uses, so that the mod builds the very same file.

pub mod switch {
    /// A switch read from the environment as VODKA reads it: `1`, `on`, `true` or `yes` (any case) turn it on.
    pub fn on(name: &str) -> bool {
        std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
    }
}
