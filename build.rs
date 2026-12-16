use std::{env, path::PathBuf, process::Command};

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
    compile_icon();
}

fn compile_icon() {
    const RESOURCE: &str = "exm-rust.rc";
    println!("cargo:rerun-if-changed={RESOURCE}");
    println!("cargo:rerun-if-changed=exm-rust.ico");

    let target = env::var("TARGET").expect("Cargo должен передать TARGET");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo должен передать OUT_DIR"));
    let (mut compiler, resource);
    if target.ends_with("msvc") {
        resource = out_dir.join("exm-rust.res");
        compiler =
            find_msvc_tools::find(&target, "rc.exe").unwrap_or_else(|| Command::new("rc.exe"));
        compiler
            .arg("/nologo")
            .arg("/fo")
            .arg(&resource)
            .arg(RESOURCE);
    } else {
        resource = out_dir.join("exm-rust.o");
        println!("cargo:rerun-if-env-changed=WINDRES");
        let default_windres = if env::var("HOST").as_deref() == Ok(&target) {
            "windres".to_owned()
        } else {
            let arch = target.split('-').next().unwrap();
            format!("{arch}-w64-mingw32-windres")
        };
        compiler = Command::new(env::var_os("WINDRES").unwrap_or_else(|| default_windres.into()));
        compiler
            .args(["-O", "coff", "-i", RESOURCE, "-o"])
            .arg(&resource);
    }
    let status = compiler
        .status()
        .expect("Не удалось запустить компилятор ресурсов Windows");
    assert!(status.success(), "Не удалось собрать иконку EXE: {status}");
    println!("cargo:rustc-link-arg-bin=exm-rust={}", resource.display());
}
