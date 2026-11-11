//! Пакет Source-режима (`src/source/mod.rs`): `source.pack` из корня пакета или из `EXM_SOURCE_PACK` — в бинарь; нет
//! его — пустой, и `/source` скажет, что exe собран без моделей.

fn main() {
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("source.pack");
    let src = std::env::var("EXM_SOURCE_PACK").map(std::path::PathBuf::from).unwrap_or_else(|_| "source.pack".into());
    println!("cargo:rerun-if-env-changed=EXM_SOURCE_PACK");
    println!("cargo:rerun-if-changed={}", src.display());
    if src.is_file() {
        std::fs::copy(&src, &out).unwrap();
    } else {
        std::fs::write(&out, []).unwrap();
    }
}
