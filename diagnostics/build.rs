use std::process::Command;
fn main() {
    for name in ["VETRUNE_BUILD_COMMIT", "GITHUB_SHA"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if std::path::Path::new("../.git").is_dir() {
        println!("cargo:rerun-if-changed=../.git/HEAD");
        println!("cargo:rerun-if-changed=../.git/refs");
    } else {
        println!("cargo:rerun-if-changed=build.rs");
    }
    let git = std::env::var("VETRUNE_BUILD_COMMIT")
        .or_else(|_| std::env::var("GITHUB_SHA"))
        .ok()
        .or_else(|| {
            if !std::path::Path::new("../.git").exists() {
                return None;
            }
            let output = Command::new("git")
                .args(["rev-parse", "HEAD"])
                .output()
                .ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        })
        .filter(|id| (7..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=VETRUNE_REVISION={git}");
}
