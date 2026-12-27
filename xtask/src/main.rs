#![forbid(unsafe_code)]

//! Workspace guardrails (`cargo run -p xtask -- verify-deps`) verifying `#![forbid(unsafe_code)]`
//! on all pure microkernel crates and `cast-cli`.

use std::fs;
use std::path::Path;
use std::process;

const FORBID_UNSAFE_CRATES: &[&str] = &[
    "crates/cast-protocol/src/lib.rs",
    "crates/cast-plugin-api/src/lib.rs",
    "crates/cast-platform/src/lib.rs",
    "crates/cast-cli-args/src/lib.rs",
    "crates/cast-config/src/lib.rs",
    "crates/cast-calc/src/lib.rs",
    "crates/cast-script/src/lib.rs",
    "crates/cast-core/src/lib.rs",
    "crates/cast-plugins-builtin/src/lib.rs",
    "crates/cast-storage/src/lib.rs",
    "crates/cast-ipc/src/lib.rs",
    "crates/cast-cli/src/main.rs",
    "crates/cast-backend-linux/src/lib.rs",
];

fn main() {
    let mut failed = false;
    for rel in FORBID_UNSAFE_CRATES {
        let p = Path::new(rel);
        match fs::read_to_string(p) {
            Ok(content) => {
                if !content.contains("#![forbid(unsafe_code)]") {
                    eprintln!("FAIL: {rel} is missing #![forbid(unsafe_code)]");
                    failed = true;
                }
            }
            Err(e) => {
                eprintln!("FAIL: cannot read {rel}: {e}");
                failed = true;
            }
        }
    }

    // Ensure cast-cli has zero tokio/gpui dependencies
    if let Ok(cli_toml) = fs::read_to_string("crates/cast-cli/Cargo.toml") {
        for banned in ["tokio", "gpui", "objc2", "rusqlite"] {
            if cli_toml.contains(banned) {
                eprintln!("FAIL: cast-cli/Cargo.toml must not depend on `{banned}`");
                failed = true;
            }
        }
    }

    if failed {
        process::exit(1);
    }
    println!("xtask verify-deps: all purity & crate DAG checks passed!");
}
