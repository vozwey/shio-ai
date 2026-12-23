//! Встраиваем персоны из src/prompts/ в бинарь: статичный бинарь должен
//! запускаться сам по себе, без соседнего дерева файлов. Новый файл в
//! src/prompts/ автоматически становится новым скиллом (как в Python-версии).

use std::path::PathBuf;

fn main() {
    let prompts_dir = PathBuf::from("src/prompts");
    println!("cargo:rerun-if-changed=src/prompts");

    let mut files: Vec<PathBuf> = std::fs::read_dir(&prompts_dir)
        .expect("src/prompts must exist")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    files.sort();

    let mut out = String::from("pub const PROMPTS: &[(&str, &str)] = &[\n");
    for path in &files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let abs = std::fs::canonicalize(path).expect("canonicalize prompt path");
        out.push_str(&format!("    ({name:?}, include_str!({:?})),\n", abs.to_string_lossy()));
    }
    out.push_str("];\n");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out_dir.join("prompts.rs"), out).expect("write generated prompts");
}
