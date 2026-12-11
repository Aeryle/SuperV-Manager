# Vendored crates

## winscard

`winscard` 0.4.0 from crates.io, unchanged except for one line of its
`Cargo.toml`: the `flate2` dependency uses the `rust_backend` feature instead
of `zlib`.

The crate is pulled in by the RDP libraries behind the integrated console
(smart card support, which Super-V Manager does not use). With the `zlib`
feature it builds a C library, which needs a C compiler for the Windows
target; the pure Rust backend keeps `tools/build-windows.sh` working from WSL
with nothing but the Rust toolchain.

It is wired in through `[patch.crates-io]` in the top-level `Cargo.toml`.
