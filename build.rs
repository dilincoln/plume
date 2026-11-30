//! Tells the desktop build whether the browser client is there to be carried inside it.
//!
//! `build-web.sh` builds Plume for the browser into `web-dist/`. When its two files exist, the
//! desktop program includes them (cfg `web_client`, see src/backend.rs) and can serve the client
//! from Settings › Web; when they don't, it builds without the client and says so when asked.

use std::path::Path;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(web_client)");
    let dist = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default()).join("web-dist");
    let (js, wasm) = (dist.join("plume.js"), dist.join("plume_bg.wasm.gz"));
    println!("cargo::rerun-if-changed={}", js.display());
    println!("cargo::rerun-if-changed={}", wasm.display());
    // The browser build is the client itself: it carries nothing.
    let for_browser = std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32");
    if !for_browser && js.is_file() && wasm.is_file() {
        println!("cargo::rustc-cfg=web_client");
        println!("cargo::rustc-env=PLUME_WEB_JS={}", js.display());
        println!("cargo::rustc-env=PLUME_WEB_WASM_GZ={}", wasm.display());
    }
}
