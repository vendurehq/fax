//! The release key of Fax updates. See RELEASING.md.
//!
//!   cargo run --example update-key -- new <file>
//!       Make a key pair. Write the private key to the new file <file> (mode
//!       0600) and print only the public key. Never commit <file>.
//!   cargo run --example update-key -- sign <version> <archive>
//!       Print the signature of <archive> for <version>. The private key comes
//!       from the variable FAX_UPDATE_PRIVATE_KEY and is never printed.
//!   cargo run --example update-key -- check <version> <archive> <signature> <public-key> <dir> [<bundle-id>]
//!       Do the checks of the app: verify the signature, extract the archive
//!       into the empty directory <dir> with the reader of the app, and compare
//!       the version and the bundle id in Info.plist. Print the path of the app.

#[path = "../src/update/archive.rs"]
mod archive;
#[path = "../src/update/sign.rs"]
mod sign;

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use base64::Engine;
use ring::signature::{Ed25519KeyPair, KeyPair};

const BASE64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn new(file: &Path) -> Result<()> {
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
        .map_err(|_| anyhow::anyhow!("No key pair"))?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| anyhow::anyhow!("Bad key"))?;
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
        .with_context(|| format!("Cannot make {}", file.display()))?;
    writeln!(out, "{}", BASE64.encode(pkcs8.as_ref()))?;
    println!("{}", hex(pair.public_key().as_ref()));
    Ok(())
}

fn sign(version: &str, archive: &Path) -> Result<()> {
    let key = std::env::var("FAX_UPDATE_PRIVATE_KEY").context("FAX_UPDATE_PRIVATE_KEY is not set")?;
    let pkcs8 = BASE64
        .decode(key.trim())
        .context("FAX_UPDATE_PRIVATE_KEY is not base64")?;
    let pair = Ed25519KeyPair::from_pkcs8(&pkcs8)
        .map_err(|_| anyhow::anyhow!("FAX_UPDATE_PRIVATE_KEY is not an Ed25519 key of this tool"))?;
    let data = std::fs::read(archive)?;
    println!("{}", BASE64.encode(pair.sign(&sign::message(version, &data)).as_ref()));
    Ok(())
}

fn check(args: &[String]) -> Result<()> {
    let [version, archive, signature, key, dir, rest @ ..] = args else {
        bail!("check needs <version> <archive> <signature> <public-key> <dir> [<bundle-id>]");
    };
    let id = rest.first().map_or("io.vendure.fax", String::as_str);
    let key = sign::parse_key(key).context("The public key is not 64 hex characters")?;
    let data = std::fs::read(archive)?;
    let signature = std::fs::read_to_string(signature)?;
    if !sign::verify(&key, version, &data, &signature) {
        bail!("The signature is not valid for version {version}");
    }
    let app = archive::extract(&data, Path::new(dir))?;
    let (bundle_version, bundle_id) = archive::bundle_info(&app)?;
    if bundle_version != *version {
        bail!("Info.plist has version {bundle_version}, not {version}");
    }
    if bundle_id != id {
        bail!("Info.plist has the bundle id {bundle_id}, not {id}");
    }
    println!("{}", app.display());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["new", file] => new(Path::new(file)),
        ["sign", version, archive] => sign(version, Path::new(archive)),
        ["check", ..] => check(&args[1..]),
        _ => Err(anyhow::anyhow!(
            "usage: update-key new <file> | sign <version> <archive> | check <version> <archive> <signature> <public-key> <dir> [<bundle-id>]"
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("update-key: {error:#}");
            ExitCode::FAILURE
        }
    }
}
