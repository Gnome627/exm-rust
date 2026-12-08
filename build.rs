fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    // Загрузка мира и кадр без оптимизации могут занять больше стандартного стека MSVC.
    let reserve = 4 * 1024 * 1024;
    let link_arg = match std::env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => format!("/STACK:{reserve}"),
        Ok("gnu") => format!("-Wl,--stack,{reserve}"),
        _ => return,
    };
    println!("cargo:rustc-link-arg-bin=exm-rust={link_arg}");
}
