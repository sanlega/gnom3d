//! On Windows, embeds the GNOM3D icon and version details in gnom3d.exe (Explorer, taskbar,
//! shortcuts). Nothing to do on other systems.

fn main() {
    println!("cargo:rerun-if-changed=../../assets/gnom3d.ico");
    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("../../assets/gnom3d.ico")
                .set("ProductName", "GNOM3D")
                .set("FileDescription", "GNOM3D — stage lighting design & visualization")
                .set("CompanyName", "Santi Legaristi")
                .set("LegalCopyright", "© 2026 Santi Legaristi · MIT OR Apache-2.0");
            if let Err(e) = res.compile() {
                println!("cargo:warning=could not embed the Windows icon: {e}");
            }
        }
    }
}
