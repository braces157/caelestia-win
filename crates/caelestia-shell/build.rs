//! Embeds Windows PE VERSIONINFO metadata and an asInvoker + PerMonitorV2
//! application manifest into `caelestia-shell.exe` using the Windows SDK `rc.exe`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (maj, min, pat) = parse_version(&version);

    let manifest_path = out_dir.join("caelestia-shell.manifest");
    let rc_path = out_dir.join("caelestia-shell.rc");
    let res_path = out_dir.join("caelestia-shell.res");

    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="{maj}.{min}.{pat}.0" processorArchitecture="*" name="CaelestiaWin.Shell" type="win32"/>
  <description>Caelestia Win desktop bar and dashboard</description>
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

    let rc = format!(
        r#"#pragma code_page(65001)

1 24 "caelestia-shell.manifest"

1 VERSIONINFO
FILEVERSION {maj},{min},{pat},0
PRODUCTVERSION {maj},{min},{pat},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "Caelestia Win"
            VALUE "FileDescription", "Caelestia Win Desktop Bar and Dashboard"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "caelestia-shell"
            VALUE "LegalCopyright", "Copyright (c) Caelestia Win contributors (GPL-3.0)"
            VALUE "OriginalFilename", "caelestia-shell.exe"
            VALUE "ProductName", "Caelestia Win"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );

    fs::write(&manifest_path, manifest).expect("failed to write application manifest");
    fs::write(&rc_path, rc).expect("failed to write resource script");

    // GNU ld cannot read a .res file, so MinGW builds need a COFF object from windres.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        // GCC links its own default-manifest.o, which would clash with ours. An object
        // of that name without a manifest, found first through -B, takes its place.
        fs::write(out_dir.join("empty.rc"), "1 RCDATA { 0 }\n").expect("failed to write resource script");
        for (source, object) in [("caelestia-shell.rc", "caelestia-shell-res.o"), ("empty.rc", "default-manifest.o")] {
            let status = Command::new("windres")
                .current_dir(&out_dir)
                .args(["--codepage=65001", "-O", "coff", "-i", source, "-o", object])
                .status()
                .expect("windres (MinGW-w64 binutils) is required on PATH to embed PE version metadata");
            assert!(status.success(), "windres failed with {status}");
        }
        println!("cargo:rustc-link-arg-bin=caelestia-shell=-B{}", out_dir.display());
        println!("cargo:rustc-link-arg-bin=caelestia-shell={}", out_dir.join("caelestia-shell-res.o").display());
        return;
    }

    let rc_exe = find_rc_compiler()
        .expect("Windows SDK rc.exe (or llvm-rc.exe) is required to embed PE version metadata");

    let status = Command::new(&rc_exe)
        .current_dir(&out_dir)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", rc_exe.display()));

    assert!(status.success(), "{} failed with {status}", rc_exe.display());
    println!("cargo:rustc-link-arg-bin=caelestia-shell={}", res_path.display());
}

fn parse_version(version: &str) -> (u16, u16, u16) {
    let core = version.split('-').next().unwrap_or(version);
    let mut parts = core.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn find_rc_compiler() -> Option<PathBuf> {
    if command_exists("rc.exe") {
        return Some(PathBuf::from("rc.exe"));
    }

    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    let mut kit_roots = Vec::new();
    if let Some(sdk) = env::var_os("WindowsSdkDir") {
        kit_roots.push(PathBuf::from(sdk).join("bin"));
    }
    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(pf) = env::var_os(env_key) {
            kit_roots.push(PathBuf::from(pf).join(r"Windows Kits\10\bin"));
        }
    }

    let mut candidates = Vec::new();
    for root in kit_roots {
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path().join(arch).join("rc.exe");
                if path.is_file() {
                    candidates.push(path);
                }
            }
        }
        let flat = root.join(arch).join("rc.exe");
        if flat.is_file() {
            candidates.push(flat);
        }
    }
    candidates.sort();
    if let Some(latest) = candidates.pop() {
        return Some(latest);
    }

    if command_exists("llvm-rc.exe") {
        return Some(PathBuf::from("llvm-rc.exe"));
    }
    None
}

fn command_exists(name: &str) -> bool {
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&paths).any(|dir| dir.join(name).is_file())
}
