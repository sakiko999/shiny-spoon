//! Embeds Windows 11 PerMonitorV2 DPI manifest and executable metadata.
fn main() {
    println!("cargo:rerun-if-changed=res");
    let mut res = winresource::WindowsResource::new();
    res.set_manifest_file("res/smoothdeck.manifest")
        .set("ProductName", "SmoothDeck")
        .set(
            "FileDescription",
            "SmoothDeck - Windows 11 App Entry Manager",
        )
        .set("OriginalFilename", "smoothdeck.exe")
        .set("InternalName", "smoothdeck")
        .set(
            "LegalCopyright",
            "SmoothDeck contributors, MIT OR Apache-2.0",
        );
    if !env!("CARGO_PKG_VERSION_PRE").is_empty() {
        use winresource::VersionInfo;
        res.set_version_info(VersionInfo::FILEFLAGS, VersionInfo::VS_FF_PRERELEASE);
    }
    res.compile()
        .expect("Windows version metadata and application manifest are required");
}
