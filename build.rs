fn main() {
    println!("cargo:rerun-if-changed=app.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("app.ico");
        res.set_manifest_file("app.manifest");
        res.set("FileDescription", "CMF Tray");
        res.set("ProductName", "CMF Tray");
        res.set("OriginalFilename", "CmfTray.exe");
        res.set("InternalName", "CmfTray");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Failed to embed Windows resources: {err}");
            std::process::exit(1);
        }
    }
}
