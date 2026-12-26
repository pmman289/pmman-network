fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let path = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap())
            .join("app.manifest");
        // Only the broker-launched executable elevates. Library tests have
        // no process launcher or elevation manifest.
        let bin = "cargo:rustc-link-arg-bin=pmman-p2p-acceptance=";
        println!("{bin}/MANIFEST:EMBED");
        println!("{bin}/MANIFESTUAC:level='requireAdministrator' uiAccess='false'");
        println!("{bin}/MANIFESTINPUT:{}", path.display());
        println!("cargo:rerun-if-changed=app.manifest");
    }
}
