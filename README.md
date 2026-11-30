# Airbreather

A lightweight, keyboard-first macOS client for Bluesky and the AT Protocol, built in Rust with
[GPUI](https://gpui.rs). It is aimed at developers and power users: Vim-style navigation, a
Zed-like look, and AT Protocol tooling alongside the social client.

Airbreather is at an early stage. See [PLAN.md](PLAN.md) for the roadmap.

## Building

Requirements: an Apple Silicon Mac running macOS 15 or later, the Xcode Command Line Tools
(`xcode-select --install`), and [rustup](https://rustup.rs). The Rust toolchain version is pinned
in `rust-toolchain.toml` and is installed by rustup on first use.

```sh
cargo run
```

The first build compiles the UI framework with optimisations and takes several minutes.

## Licence

[MIT](LICENSE)
