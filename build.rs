fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    {
        if std::path::Path::new("assets/icon.ico").exists()
            && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/icon.ico")
                .set("ProductName", "OpenRar")
                .set("FileDescription", "OpenRar")
                .set("LegalCopyright", "MIT License");
            if let Err(e) = res.compile() {
                println!("cargo:warning=icon not embedded: {e}");
            }
        }
    }
}
