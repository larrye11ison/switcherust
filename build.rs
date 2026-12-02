// Embeds the app icon, the application manifest and a Windows VERSIONINFO resource.
// The version comes from Cargo.toml (bumped by release-plz), so the exe's Details tab,
// the manifest and the About page always agree.
include!("src/icon_art.rs");

fn main() {
    println!("cargo:rerun-if-changed=src/icon_art.rs");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=Cargo.toml");

    // Resources are Windows-only; let other hosts (e.g. release-plz on Linux CI) build metadata.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    // "1.2.3-beta.1" -> [1, 2, 3]; Windows wants four 16-bit numbers.
    let core = version.split(['-', '+']).next().unwrap_or("0.0.0");
    let mut nums: Vec<u16> = core.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    nums.resize(3, 0);
    let (major, minor, patch) = (nums[0], nums[1], nums[2]);

    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let esc = |p: &std::path::Path| p.display().to_string().replace('\\', "\\\\");

    let ico = out.join("app.ico");
    std::fs::write(&ico, build_ico(&[16, 20, 24, 32, 40, 48, 64, 256])).unwrap();

    let template = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("app.manifest")).unwrap();
    let manifest = out.join("app.manifest");
    std::fs::write(&manifest, template.replace("$(VERSION)", &format!("{major}.{minor}.{patch}.0"))).unwrap();

    let rc = out.join("app.rc");
    std::fs::write(
        &rc,
        format!(
            r#"1 ICON "{ico}"
1 24 "{manifest}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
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
            VALUE "FileDescription", "switcherust, the Rust Switcher"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "switcherust"
            VALUE "OriginalFilename", "switcherust.exe"
            VALUE "ProductName", "switcherust"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
            ico = esc(&ico),
            manifest = esc(&manifest),
        ),
    )
    .unwrap();
    embed_resource::compile(&rc, embed_resource::NONE).manifest_required().unwrap();
}
