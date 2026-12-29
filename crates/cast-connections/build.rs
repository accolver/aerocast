use std::{env, fs, path::PathBuf};

// Discovery runs fixtures for every candidate. Only reviewed adapters are
// linked into desktop builds; providers.rs independently checks their grants.
const REVIEWED: &[&str] = &[
    "gmail",
    "google_calendar",
    "google_drive",
    "google_tasks",
    "youtube",
    "outlook_calendar",
    "outlook_mail",
    "microsoft_teams",
    "microsoft_to_do",
    "onedrive",
    "onenote",
    "sharepoint",
    "spotify",
];

fn main() {
    println!("cargo:rerun-if-changed=src/connectors");
    let mut modules = Vec::new();
    for entry in fs::read_dir("src/connectors").unwrap() {
        let path = entry.unwrap().path();
        let Some(file) = ["mod.rs", "shortcut.rs", "local.rs", "open_in_app.rs"]
            .map(|name| path.join(name))
            .into_iter()
            .find(|p| p.is_file())
        else {
            continue;
        };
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
    let mut local = String::from("pub mod local {\n");
    for (slug, file) in &modules {
        if !file.ends_with("mod.rs") {
            local.push_str(&format!("#[path = {file:?}] pub mod r#{slug};\n"));
            continue;
        }
        if !REVIEWED.contains(&slug.as_str()) && slug != "google_meet" {
            source.push_str("#[cfg(test)]\n#[allow(dead_code)]\n");
        }
        source.push_str(&format!("#[path = {file:?}] mod connector_{slug};\n"));
    }
    source.push_str(&local);
    source.push_str("}\n");
    source.push_str("fn modules() -> Vec<Box<dyn Adapter>> { vec![\n");
    for slug in REVIEWED {
        source.push_str(&format!("Box::new(connector_{slug}::connector()),\n"));
    }
    source.push_str("] }\n");
    fs::write(out.join("modules.rs"), source).unwrap();
}
