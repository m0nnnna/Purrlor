//! On Windows the program carries its icon, its version and a manifest. The manifest is needed to start at all:
//! the tray's menus want version 6 of the common controls.
use std::{env, fs, path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = |name: &str| env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") != "windows" || target("CARGO_FEATURE_DESKTOP").is_empty() {
        return;
    }
    // Only MinGW's tools are used here: that is what the releases are built with.
    if target("CARGO_CFG_TARGET_ENV") != "gnu" {
        println!("cargo:warning=no icon or manifest is put in: build for x86_64-pc-windows-gnu");
        return;
    }
    let (out, version) = (target("OUT_DIR"), target("CARGO_PKG_VERSION"));
    let numbers = format!("{},0", version.split(['.', '-']).take(3).collect::<Vec<_>>().join(","));
    let icon = Path::new(&target("CARGO_MANIFEST_DIR")).join("../deploy/desktop/icons/purrlor.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let manifest = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency><dependentAssembly><assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/></dependentAssembly></dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness></windowsSettings></application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application><supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
</assembly>"#;
    let script = format!(
        r#"1 ICON "{icon}"
1 24 "purrlor.manifest"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "MeowOps"
      VALUE "FileDescription", "Purrlor"
      VALUE "FileVersion", "{version}"
      VALUE "ProductName", "Purrlor"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "Purrlor.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = icon.display()
    );
    let done = fs::write(Path::new(&out).join("purrlor.manifest"), manifest)
        .and_then(|()| fs::write(Path::new(&out).join("purrlor.rc"), script))
        .and_then(|()| Command::new(env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into())).current_dir(&out).args(["purrlor.rc", "-O", "coff", "-o", "purrlor.res.o"]).status());
    assert!(done.as_ref().is_ok_and(std::process::ExitStatus::success), "windres couldn't make the program's resources: {done:?}");
    println!("cargo:rustc-link-arg-bins={out}/purrlor.res.o");
}
