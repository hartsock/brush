//! Defines a `pty` cfg for platforms that have a working PTY backend (i.e.
//! where the harness can allocate a controlling terminal).
//!
//! Keep this predicate in sync with the `[target.'cfg(...)'.dependencies]`
//! section in `Cargo.toml` (Cargo manifests can't reference custom cfg names).

fn main() {
    cfg_aliases::cfg_aliases! {
        pty: { any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd") },
    }
}

// Model: gpt-6.3-astra | Harness: Codex CLI | Operator: Shawn Hartsock | Time: 19:51 EST | Date: 2026-12-25
