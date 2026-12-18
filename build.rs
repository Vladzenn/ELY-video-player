//! Embeds the application icon and version metadata into the Windows executable.
//!
//! Explorer, shortcuts and the Windows Default Apps list read the icon from the
//! executable's resources, so `eframe`'s runtime window icon alone is not enough.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/icon.ico");
    resource.set("FileDescription", "ELY Video Player");
    resource.set("ProductName", "ELY Video Player");
    resource.set("OriginalFilename", "ely-video-player.exe");
    resource.set("LegalCopyright", "GPL-3.0-or-later");
    if let Err(error) = resource.compile() {
        panic!("failed to compile Windows resources: {error}");
    }
}
