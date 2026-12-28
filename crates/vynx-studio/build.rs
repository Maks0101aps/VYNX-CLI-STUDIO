fn main() -> Result<(), Box<dyn std::error::Error>> {
    slint_build::compile("ui/app-window.slint")?;
    embed_windows_icon();
    Ok(())
}

/// Embed `assets/vynx.ico` into `vynx-studio.exe` on Windows MSVC without
/// adding any external build dependencies. Gracefully skips if `rc.exe` is
/// unavailable.
fn embed_windows_icon() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    println!("cargo:rerun-if-changed=assets/vynx.ico");
    let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };

    let icon_path = std::path::Path::new(&manifest_dir).join("assets/vynx.ico");
    if !icon_path.exists() {
        return;
    }
    let Some(rc_exe) = find_rc_exe() else {
        return;
    };

    let rc_file = std::path::Path::new(&out_dir).join("vynx_icon.rc");
    let res_file = std::path::Path::new(&out_dir).join("vynx_icon.res");
    let escaped_icon = icon_path.to_string_lossy().replace('\\', "/");
    if std::fs::write(&rc_file, format!("1 ICON \"{escaped_icon}\"\n")).is_err() {
        return;
    }

    let status = std::process::Command::new(rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_file)
        .arg(&rc_file)
        .status();

    if matches!(status, Ok(s) if s.success()) && res_file.exists() {
        println!("cargo:rustc-link-arg-bins={}", res_file.display());
    }
}

fn find_rc_exe() -> Option<std::path::PathBuf> {
    // Check PATH first.
    if std::process::Command::new("rc.exe")
        .arg("/?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
    {
        return Some(std::path::PathBuf::from("rc.exe"));
    }

    // Fallback: search standard Windows 10/11 SDK bin directories.
    let sdk_root = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = std::fs::read_dir(sdk_root).ok()?;
    let mut versions: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("x64/rc.exe").exists())
        .collect();
    versions.sort();
    versions.pop().map(|p| p.join("x64/rc.exe"))
}
