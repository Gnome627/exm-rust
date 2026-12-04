fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = std::path::Path::new(".");
    let mut build = cc::Build::new();
    build.include(root).warnings(false).define("_CRT_SECURE_NO_WARNINGS", None)
        .define("MOJOSHADER_EFFECT_SUPPORT", None);
    for profile in ["D3D", "BYTECODE", "HLSL", "GLSL", "GLSL120", "GLSLES", "GLSLES3", "ARB1", "ARB1_NV", "METAL", "GLSPIRV"] {
        build.define(&format!("SUPPORT_PROFILE_{profile}"), Some("0"));
    }
    for file in ["mojoshader.c", "mojoshader_common.c", "mojoshader_effects.c", "profiles/mojoshader_profile_common.c", "profiles/mojoshader_profile_spirv.c", "bridge.c"] {
        build.file(root.join(file));
    }
    build.compile("exm_mojoshader");
    println!("cargo:rerun-if-changed={}", root.display());
}
