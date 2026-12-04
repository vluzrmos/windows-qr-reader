fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/app.ico", "1");
        res.set_manifest_file("app.manifest");
        res.set("ProductName", "Leitor de QR Code");
        res.set("FileDescription", "Leitor de QR Code leve para bandeja do sistema");
        if let Err(e) = res.compile() {
            panic!("Falha ao compilar recursos do Windows (.ico / manifest): {e}");
        }
    }
}
