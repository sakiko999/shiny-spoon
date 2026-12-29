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
    if let Err(e) = res.compile() {
        println!("cargo:warning=windows resource compile skipped: {e}");
    }
}
