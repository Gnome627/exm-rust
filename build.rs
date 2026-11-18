//! Шейдеры `src/render/*.wgsl` — в exe без комментариев и отступов (`render/wgsl.rs` берёт их из `OUT_DIR`): в них
//! больше пояснений, чем кода. Переводы строк остаются — номера строк в ошибках naga те же, что в исходнике.
//! Метки `// @…` (подмена текста кодом, `// @RT_REFLECT` в `raytrace.rs`) не трогаются. Строк в WGSL нет, поэтому
//! `//` — всегда комментарий; `/* */` в шейдерах не писать (срезка их не знает) — проверяется здесь.

use std::path::Path;

fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let code = match line.find("//") {
            Some(i) if !line[i + 2..].trim_start().starts_with('@') => &line[..i],
            _ => line,
        };
        out.push_str(code.trim());
        out.push('\n');
    }
    out
}

fn main() {
    let dir = Path::new("src/render");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", dir.display());
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "wgsl") {
            println!("cargo:rerun-if-changed={}", path.display());
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!text.contains("/*"), "{}: блочный комментарий — build.rs его не срежет", path.display());
            std::fs::write(out.join(path.file_name().unwrap()), strip(&text)).unwrap();
        }
    }
}
