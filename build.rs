use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=.git/HEAD");

    let git_hash = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=BUILD_GIT_HASH={git_hash}");

    let target = std::env::var("TARGET").unwrap_or_else(|_| "x86_64-pc-windows-msvc".to_string());
    println!("cargo:rustc-env=BUILD_TARGET={target}");

    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "release".to_string());
    println!("cargo:rustc-env=BUILD_PROFILE={profile}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/app.ico", "1");
        res.set_manifest_file("app.manifest");
        res.set("ProductName", "Windows QR Reader");
        res.set(
            "FileDescription",
            "Leitor de QR Code leve para bandeja do sistema",
        );
        if let Err(e) = res.compile() {
            panic!("Falha ao compilar recursos do Windows (.ico / manifest): {e}");
        }
    }
}
