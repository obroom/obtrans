// 把清单 (Common Controls v6、PerMonitorV2 DPI)、图标和版本信息嵌进 exe。
// 不用 winres / embed-resource: MSVC 链接器自己会嵌清单, rc.exe 跟 Windows SDK 一起装。
// 抄自 ObCleaner 的 build.rs, 删掉了用不上的。
fn main() {
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap();
    let ver4 = format!("{ver}.0");
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="ObTrans" version="{ver4}"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls"
        version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#
    );
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let manifest = out_dir.join("app.manifest");
    std::fs::write(&manifest, xml).expect("write manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    embed_resources(&out_dir, &ver, &ver4);
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/obtrans.ico");
    println!("cargo:rerun-if-changed=assets/siblings");
}

/// 图标 + 版本信息, 走 rc.exe。找不到 rc.exe 只是 exe 没图标, 不让编译失败
fn embed_resources(out_dir: &std::path::Path, ver: &str, ver4: &str) {
    let Some(rc_exe) = find_rc() else {
        println!("cargo:warning=rc.exe (Windows SDK) not found, exe has no icon or version info");
        return;
    };
    let ico = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/obtrans.ico");
    assert!(ico.exists(), "missing {}", ico.display());
    let ver_commas = ver4.replace('.', ",");
    // 关于页「效率搭档」的图标, 资源号 2..5 跟 settings::SIBLINGS 的顺序对上
    let siblings: String = [(2, "hotkit"), (3, "obcommander"), (4, "obedit"), (5, "obcleaner")]
        .iter()
        .map(|(id, file)| {
            let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("assets/siblings/{file}.ico"));
            format!("{id} ICON \"{}\"\n", p.to_string_lossy().replace('\\', "\\\\"))
        })
        .collect();
    // 图标放在资源号 1: obui 按这个号取 (win::ICON_ID)
    let script = format!(
        r#"1 ICON "{}"
{siblings}
1 VERSIONINFO
FILEVERSION {ver_commas}
PRODUCTVERSION {ver_commas}
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName",      "Obroom"
      VALUE "FileDescription",  "ObTrans"
      VALUE "FileVersion",      "{ver}"
      VALUE "InternalName",     "obtrans"
      VALUE "OriginalFilename", "obtrans.exe"
      VALUE "ProductName",      "ObTrans"
      VALUE "ProductVersion",   "{ver}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico.to_string_lossy().replace('\\', "\\\\")
    );
    let (rc_path, res_path) = (out_dir.join("app.rc"), out_dir.join("app.res"));
    // 带 BOM 的 UTF-16LE: rc.exe 见到 BOM 才按 Unicode 读 (OUT_DIR 里可能有中文用户名)
    let mut bytes = vec![0xFF, 0xFE];
    for u in script.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&rc_path, bytes).expect("write app.rc");
    match std::process::Command::new(&rc_exe).arg("/nologo").arg("/fo").arg(&res_path).arg(&rc_path).status() {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", res_path.display()),
        other => println!("cargo:warning=rc.exe failed ({other:?}), exe has no icon or version info"),
    }
}

/// PATH 里的 rc.exe, 没有就找 Windows Kits\10\bin 下最新的 (先 x64)
fn find_rc() -> Option<std::path::PathBuf> {
    use std::process::{Command, Stdio};
    if Command::new("rc.exe").arg("/?").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok() {
        return Some("rc.exe".into());
    }
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        let Ok(pf) = std::env::var(var) else { continue };
        let Ok(rd) = std::fs::read_dir(std::path::PathBuf::from(pf).join("Windows Kits").join("10").join("bin")) else { continue };
        for e in rd.flatten() {
            for arch in ["x86", "x64"] {
                let p = e.path().join(arch).join("rc.exe");
                if p.is_file() {
                    found.push(p);
                }
            }
        }
    }
    found.sort();
    found.pop()
}
