use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rustc-check-cfg=cfg(pilot_stub_dist)");
    println!("cargo:rerun-if-changed=web/dist");
    if Path::new("web/dist/index.html").exists() {
        println!("cargo:rerun-if-changed=web/dist/index.html");
    }
    if Path::new("web/dist/assets").exists() {
        println!("cargo:rerun-if-changed=web/dist/assets");
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()));
    let real_dist = manifest_dir.join("web").join("dist");
    let has_real_bundle = real_dist.join("index.html").is_file();

    let profile = env::var("PROFILE").unwrap_or_default();
    let embed_feature = env::var_os("CARGO_FEATURE_EMBED_ASSETS").is_some();

    if has_real_bundle || profile == "release" || embed_feature {
        println!("cargo:rustc-env=PILOT_EMBED_DIR={}", real_dist.display());
        return Ok(());
    }

    // Fresh checkout without `web/dist` during debug `cargo test` / `cargo clippy`:
    // stage a minimal CSP-compliant stub in OUT_DIR so tests compile & pass without polluting `web/dist`,
    // while `pilot_stub_dist` ensures the `pilot-gate` binary still fails closed unless `--dist-dir` is given.
    let out_dir = PathBuf::from(env::var("OUT_DIR")?);
    let stub_dir = out_dir.join("pilot_stub_dist");
    let stub_assets = stub_dir.join("assets");
    fs::create_dir_all(&stub_assets)?;
    fs::write(
        stub_dir.join("index.html"),
        "<!doctype html><html><head>\
         <meta name=\"app-admin-base\" content=\"__ADMIN_PATH__\" />\
         <link rel=\"icon\" href=\"./favicon.svg\" />\
         <link rel=\"stylesheet\" nonce=\"__CSP_NONCE__\" href=\"./assets/index-stub.css\" />\
         <script type=\"module\" nonce=\"__CSP_NONCE__\" src=\"./assets/index-stub.js\"></script>\
         </head><body></body></html>",
    )?;
    fs::write(stub_assets.join("index-stub.js"), "console.log('stub');")?;
    fs::write(stub_assets.join("index-stub.css"), "body{margin:0}")?;
    fs::write(
        stub_dir.join("favicon.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
    )?;

    println!("cargo:rustc-cfg=pilot_stub_dist");
    println!("cargo:rustc-env=PILOT_EMBED_DIR={}", stub_dir.display());
    Ok(())
}
