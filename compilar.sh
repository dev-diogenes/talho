#!/bin/sh
# Compila o Talho com o Rust e o MinGW portáteis de E:\Claude\_rust
export RUSTUP_HOME='E:\Claude\_rust\rustup' CARGO_HOME='E:\Claude\_rust\cargo'
export PATH="/e/Claude/_rust/cargo/bin:/e/Claude/_rust/mingw/w64devkit/bin:$PATH"
cd "$(dirname "$0")" && exec cargo "$@"
