// Cargo builds again when the client of the build or the update key changes.
// `src/config.rs` and `src/update.rs` read the values with `option_env!`. This
// script never prints them.
fn main() {
    println!("cargo:rerun-if-env-changed=FAX_GOOGLE_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=FAX_GOOGLE_CLIENT_SECRET");
    println!("cargo:rerun-if-env-changed=FAX_UPDATE_PUBLIC_KEY");
    // A malformed update key fails the build, not the install on the Mac of a user.
    if let Ok(key) = std::env::var("FAX_UPDATE_PUBLIC_KEY")
        && !key.trim().is_empty()
    {
        let key = key.trim();
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            panic!("FAX_UPDATE_PUBLIC_KEY must be 64 hex characters: the 32 bytes of an Ed25519 public key");
        }
    }
}
