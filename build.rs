use embed_manifest::{embed_manifest, manifest::ExecutionLevel, new_manifest};

fn main() {
    println!("cargo:rerun-if-env-changed=GM_REPO");
    println!("cargo:rerun-if-env-changed=GM_PUBKEY");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    // A kiadási exe rendszergazdai jogot kér, a fejlesztői nem (különben a `cargo run` nem indulna).
    let level = if std::env::var("PROFILE").as_deref() == Ok("release") {
        ExecutionLevel::RequireAdministrator
    } else {
        ExecutionLevel::AsInvoker
    };
    embed_manifest(new_manifest("Geomega.Launcher").requested_execution_level(level))
        .expect("manifest beágyazása sikertelen");
}
