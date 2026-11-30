// Cargo builds again when the client of the build changes. `src/config.rs` reads
// the values with `option_env!`. This script never prints them.
fn main() {
    println!("cargo:rerun-if-env-changed=FAX_GOOGLE_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=FAX_GOOGLE_CLIENT_SECRET");
}
