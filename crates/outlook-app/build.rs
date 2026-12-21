fn main() {
    println!("cargo:rerun-if-changed=../../assets/icons/AppIcon.ico");
    println!("cargo:rerun-if-changed=../../assets/icons/AppIcon.icns");

    #[cfg(target_os = "windows")]
    {
        let ico_path = std::path::Path::new("../../assets/icons/AppIcon.ico");
        assert!(
            ico_path.exists(),
            "Windows icon asset missing at {}",
            ico_path.display()
        );
        let version = env!("CARGO_PKG_VERSION");
        let mut res = winres::WindowsResource::new();
        res.set_icon(ico_path.to_str().expect("valid utf-8 icon path"))
            .set("ProductName", "Outlook Desktop")
            .set("FileDescription", "Outlook Desktop")
            .set("InternalName", "outlook-desktop")
            .set("OriginalFilename", "outlook-desktop.exe")
            .set("FileVersion", version)
            .set("ProductVersion", version);
        res.compile().expect("failed to embed Windows AppIcon.ico");
    }

    #[cfg(not(target_os = "windows"))]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_resources_cross();
    }
}

#[cfg(not(target_os = "windows"))]
fn embed_windows_resources_cross() {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir
        .join("../../assets/icons/AppIcon.ico")
        .canonicalize()
        .expect("Windows icon asset missing at ../../assets/icons/AppIcon.ico");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));

    let major = std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".into());
    let minor = std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "0".into());
    let patch = std::env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".into());
    let version =
        std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| format!("{major}.{minor}.{patch}"));

    let escaped_ico = ico_path
        .to_str()
        .expect("valid utf-8 icon path")
        .replace('\\', "\\\\");

    let rc_content = format!(
        r#"1 ICON "{escaped_ico}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "Outlook Desktop"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "outlook-desktop"
      VALUE "OriginalFilename", "outlook-desktop.exe"
      VALUE "ProductName", "Outlook Desktop"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 0x04B0
  END
END
"#
    );

    let rc_path = out_dir.join("outlook-desktop.rc");
    let res_path = out_dir.join("outlook-desktop.res");
    std::fs::write(&rc_path, rc_content).expect("failed to write Windows .rc file");

    let llvm_rc = find_tool(
        "LLVM_RC",
        "llvm-rc",
        &[
            "/opt/homebrew/opt/llvm/bin/llvm-rc",
            "/usr/local/opt/llvm/bin/llvm-rc",
        ],
    )
    .expect("llvm-rc not found for Windows resource cross-compilation");

    let status = Command::new(&llvm_rc)
        .arg("/fo")
        .arg(&res_path)
        .arg("--")
        .arg(&rc_path)
        .status()
        .expect("failed to execute llvm-rc");
    assert!(status.success(), "llvm-rc failed with status {status}");

    // Pass the compiled .res file directly so lld-link merges it with any
    // other .res inputs (such as gpui's embedded application manifest).
    println!(
        "cargo:rustc-link-arg-bin=outlook-desktop={}",
        res_path.display()
    );

    fn find_tool(env_var: &str, bin_name: &str, fallbacks: &[&str]) -> Option<PathBuf> {
        if let Ok(path) = std::env::var(env_var) {
            let p = PathBuf::from(path);
            if p.exists() {
                return Some(p);
            }
        }
        if let Ok(paths) = std::env::var("PATH") {
            for dir in std::env::split_paths(&paths) {
                let candidate = dir.join(bin_name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        fallbacks
            .iter()
            .map(Path::new)
            .find(|p| p.is_file())
            .map(Path::to_path_buf)
    }
}
