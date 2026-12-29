use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=src/connectors");
    let mut modules = Vec::new();
    for entry in fs::read_dir("src/connectors").unwrap() {
        let path = entry.unwrap().path();
        let file = path.join("mod.rs");
        if !file.is_file() {
            continue;
        }
        let slug = path.file_name().unwrap().to_str().unwrap();
        assert!(
            slug.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        );
        modules.push((slug.to_owned(), file.canonicalize().unwrap()));
    }
    modules.sort();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Keep modules at crate scope so Rust's test harness sees their fixtures.
    let mut source = String::new();
    for (slug, file) in &modules {
        source.push_str(&format!("#[path = {file:?}] mod connector_{slug};\n"));
    }
    source.push_str("fn modules() -> Vec<Box<dyn Adapter>> { vec![\n");
    for (slug, _) in &modules {
        source.push_str(&format!("Box::new(connector_{slug}::connector()),\n"));
    }
    source.push_str("] }\n");
    fs::write(out.join("modules.rs"), source).unwrap();
}
