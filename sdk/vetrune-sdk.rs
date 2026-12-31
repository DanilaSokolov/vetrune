//! Build with rustc --edition=2024 sdk/vetrune-sdk.rs -o target/vetrune-sdk.
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Vetrune SDK\nUsage: vetrune-sdk new <app-name>\n       vetrune-sdk --version";

fn create(name: &str) -> io::Result<()> {
    if name.len() > 60
        || !name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        || name.ends_with('-')
        || name.contains("--")
        || matches!(
            name,
            "vetrune-ui" | "build" | "deps" | "examples" | "incremental" | "test"
        )
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a short lowercase app name like hello-vetrune",
        ));
    }
    let root = Path::new(name);
    // create_dir fails atomically if the destination already exists.
    fs::create_dir(root)?;
    let result: io::Result<()> = (|| {
        for dir in [
            "src",
            "vendor",
            "vendor/vetrune-ui",
            "vendor/vetrune-ui/src",
            "vendor/vetrune-ui/src/glyph",
        ] {
            fs::create_dir(root.join(dir))?;
        }
        let put = |path: &str, data: &str| -> io::Result<()> {
            fs::File::create_new(root.join(path))?.write_all(data.as_bytes())
        };
        put(
            "Cargo.toml",
            &include_str!("template/Cargo.toml.in").replace("@APP@", name),
        )?;
        put(
            "src/main.rs",
            &include_str!("template/main.rs").replace("@APP@", name),
        )?;
        put(".gitignore", "/target/\n")?;
        put(
            "README.md",
            &format!(
                "# {name}\n\nRun `cargo check` once to resolve dependencies, then use `cargo run`. Edit `src/main.rs` to customize the app. Commit `Cargo.lock` for reproducible builds. The bundled Vetrune UI source and MIT license are in `vendor/vetrune-ui`.\n"
            ),
        )?;
        for (path, body) in [
            ("LICENSE", include_str!("../LICENSE")),
            ("Cargo.toml", include_str!("../ui/Cargo.toml")),
            ("README.md", include_str!("../ui/README.md")),
            ("src/lib.rs", include_str!("../ui/src/lib.rs")),
            ("src/layout.rs", include_str!("../ui/src/layout.rs")),
            ("src/widgets.rs", include_str!("../ui/src/widgets.rs")),
            ("src/window.rs", include_str!("../ui/src/window.rs")),
            (
                "src/window_style.rs",
                include_str!("../ui/src/window_style.rs"),
            ),
            ("src/frames.rs", include_str!("../ui/src/frames.rs")),
            ("src/glyph.rs", include_str!("../ui/src/glyph.rs")),
            (
                "src/glyph/actions.rs",
                include_str!("../ui/src/glyph/actions.rs"),
            ),
        ] {
            put(&format!("vendor/vetrune-ui/{path}"), body)?;
        }
        Ok(())
    })();
    if result.is_err() {
        // Do not leave a half-generated project that looks usable on retry.
        let _ = fs::remove_dir_all(root);
    }
    result?;
    println!("Created {name}\ncd {name} && cargo run");
    Ok(())
}
fn main() -> ExitCode {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [cmd, name] if cmd == "new" => {
            if let Err(e) = create(name) {
                eprintln!("vetrune-sdk: {e}");
                return ExitCode::FAILURE;
            }
        }
        [cmd] if cmd == "--version" => println!("vetrune-sdk 0.1.0"),
        [cmd] if cmd == "--help" || cmd == "-h" => println!("{HELP}"),
        _ => {
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}
