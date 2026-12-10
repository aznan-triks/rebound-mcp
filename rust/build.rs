// Embeds rust/icone.ico, a standard Windows RT_MANIFEST (asInvoker, Win10/11 compatibility,
// PerMonitorV2 DPI, longPathAware), and a PE VS_VERSION_INFO resource into the Windows exe.
// Complete PE metadata + manifest prevent unsigned Rust binaries from looking like stripped stubs
// to Windows Defender ML heuristics. Uses rc.exe from the Windows SDK (already required by MSVC).
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=icone.ico");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }
    if !target.contains("msvc") {
        println!("cargo:warning=windows resources not embedded: only the MSVC toolchain is handled ({target})");
        return;
    }
    let rc = trouver_rc().expect("rc.exe not found: install the Windows SDK (Visual Studio Build Tools) or set RC to its path");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = Path::new(env!("CARGO_MANIFEST_DIR")).join("icone.ico");
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let parts: Vec<u16> = ver
        .split('.')
        .map(|p| p.split('-').next().unwrap_or("0").parse::<u16>().unwrap_or(0))
        .collect();
    let maj = *parts.first().unwrap_or(&0);
    let min = *parts.get(1).unwrap_or(&0);
    let pat = *parts.get(2).unwrap_or(&0);
    let ver_commas = format!("{maj},{min},{pat},0");
    let ver_dots = format!("{maj}.{min}.{pat}.0");

    let manifest_path = out.join("rebound-mcp.manifest");
    let manifest_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="{ver_dots}" processorArchitecture="*" name="aznan-triks.rebound-mcp" type="win32"/>
  <description>rebound-mcp - Local MCP bridge, Studio IDE &amp; sandbox controller</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#
    );
    std::fs::write(&manifest_path, manifest_xml).unwrap();

    let ico_escaped = ico.display().to_string().replace('\\', "\\\\");
    let manifest_escaped = manifest_path.display().to_string().replace('\\', "\\\\");
    let rc_content = format!(
        r#"1 ICON "{ico_escaped}"
1 24 "{manifest_escaped}"

1 VERSIONINFO
FILEVERSION {ver_commas}
PRODUCTVERSION {ver_commas}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "aznan-triks (open-source MIT)"
      VALUE "FileDescription", "rebound-mcp - Local MCP bridge & Studio"
      VALUE "FileVersion", "{ver}"
      VALUE "InternalName", "rebound-mcp"
      VALUE "LegalCopyright", "Copyright (c) aznan-triks / mrkaylabs (MIT License)"
      VALUE "OriginalFilename", "rebound-mcp.exe"
      VALUE "ProductName", "rebound-mcp"
      VALUE "ProductVersion", "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );

    let script = out.join("icone.rc");
    std::fs::write(&script, rc_content).unwrap();
    let res = out.join("icone.res");
    let st = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res)
        .arg(&script)
        .status()
        .expect("cannot run rc.exe");
    assert!(st.success(), "rc.exe failed on {}", script.display());
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

fn trouver_rc() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RC") {
        return Some(PathBuf::from(p));
    }
    let base = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
    let mut versions: Vec<PathBuf> = std::fs::read_dir(base).ok()?.flatten().map(|e| e.path()).filter(|p| p.join(arch).join("rc.exe").is_file()).collect();
    versions.sort(); // "10.0.26100.0" sorts after older SDKs
    versions.pop().map(|p| p.join(arch).join("rc.exe")).or_else(|| Some(base.join(arch).join("rc.exe")).filter(|p| p.is_file()))
}
