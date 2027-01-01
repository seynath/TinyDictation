//! Embed the app icon + version info on Windows by compiling
//! assets/tinydictation.rc with rc.exe from the Windows SDK.
//! If rc.exe is not found the build still succeeds (tray/window fall
//! back to the stock icon) with a cargo warning — never a hard failure.
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    if let Ok(rc) = std::env::var("RC") {
        let p = PathBuf::from(rc);
        if p.exists() {
            return Some(p);
        }
    }
    for root in [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
        r"C:\Program Files (x86)\Windows Kits\8.1\bin",
    ] {
        let root = Path::new(root);
        if !root.exists() {
            continue;
        }
        // Direct layout (8.1) and versioned layout (10\bin\<ver>\x64).
        let direct = root.join(r"x64\rc.exe");
        if direct.exists() {
            return Some(direct);
        }
        if let Ok(entries) = std::fs::read_dir(root) {
            let mut versions: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            versions.sort();
            for v in versions.iter().rev() {
                let candidate = v.join(r"x64\rc.exe");
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=assets/tinydictation.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon-recording.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let rc_file = manifest.join("assets").join("tinydictation.rc");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let res_file = out_dir.join("tinydictation.res");
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found; building without embedded icon/version info");
        return;
    };
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg(format!("/fo{}", res_file.display()))
        .arg(&rc_file)
        .current_dir(manifest.join("assets"))
        .status();
    match status {
        Ok(s) if s.success() && res_file.exists() => {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
        }
        other => {
            println!("cargo:warning=rc.exe failed ({other:?}); building without embedded icon");
        }
    }
}
