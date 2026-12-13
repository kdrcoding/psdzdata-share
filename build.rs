use embed_manifest::{embed_manifest, new_manifest, manifest::ExecutionLevel};

fn main() {
    // The ISTA setting lives in HKLM, so Windows must start the tool as administrator.
    // PSDZ_SHARE_NO_ADMIN=1 builds a copy for the sandbox test (HKCU only), which needs no administrator.
    println!("cargo:rerun-if-env-changed=PSDZ_SHARE_NO_ADMIN");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() && std::env::var_os("PSDZ_SHARE_NO_ADMIN").is_none() {
        embed_manifest(new_manifest("PSdZDataShare").requested_execution_level(ExecutionLevel::RequireAdministrator))
            .expect("unable to embed manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
