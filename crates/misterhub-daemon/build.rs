//! Gives MisterHUB.exe its icon and version details, which Explorer, Task Manager and the
//! Start menu show. Windows only.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=assets/misterhub.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by Cargo"));
    let icon = dir.join("assets").join("misterhub.ico");
    let version = env::var("CARGO_PKG_VERSION").expect("set by Cargo");
    // "1.2.3" as the four numbers Windows keeps: 1,2,3,0.
    let mut numbers: Vec<u16> = version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|n| n.parse().unwrap_or(0))
        .collect();
    numbers.resize(4, 0);
    let numbers = numbers
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let icon = icon.display().to_string().replace('\\', "\\\\");
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "MisterHUB contributors"
      VALUE "FileDescription", "MisterHUB"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "misterhubd"
      VALUE "LegalCopyright", "MIT or Apache-2.0"
      VALUE "OriginalFilename", "MisterHUB.exe"
      VALUE "ProductName", "MisterHUB"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = PathBuf::from(env::var("OUT_DIR").expect("set by Cargo")).join("misterhubd.rc");
    std::fs::write(&out, rc).expect("writing misterhubd.rc");
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_optional()
        .expect("adding the icon and version details");
}
