# Loops Rust core

This crate is the first, isolated step in a gradual migration of the GTK4
desktop client. It contains UI-independent preferences and durable JSON storage
primitives. The current application remains on its existing entry point until
each Rust replacement is implemented and validated against the existing
behavior.

## Build

Install the Rust toolchain and run `cargo test --manifest-path rust-core/Cargo.toml`.

Do not replace `gtk4-app/main.py` or change the Flatpak command to this crate
until the Rust GTK application covers login, feed playback, comments, profile,
messages, notifications, settings, and translation.
