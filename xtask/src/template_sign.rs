//! `cargo xtask template-key` and `cargo xtask template-sign`: the signed workflow-template index.
//!
//! The templates repository publishes `index.json`, which names every template with its BLAKE3
//! hash; `index.json.sig` beside it is a serial (8 bytes, big-endian) and the Ed25519 signature of
//! `NodeCraft templates index v2\n`, the serial and the index's bytes. The app checks both against
//! the public keys in `packaging/template-index-key.pub` (crates/engine/src/templates/fetch.rs)
//! and refuses a serial below one it has seen. The private key is that repository's secret
//! `NODECRAFT_TEMPLATES_SIGNING_KEY`: 64 hex digits, never committed, and not the update feed's.

use crate::update_feed::{Pair, hex, new_pair, public_keys, signing_key};
use ed25519_dalek::{Signer, SigningKey};
use std::path::Path;

/// Must match `templates::update::SIGNATURE_CONTEXT`.
const SIGNATURE_CONTEXT: &[u8] = b"NodeCraft templates index v2\n";
/// The largest index the app reads (`templates::MAX_INDEX_BYTES`).
const MAX_INDEX_BYTES: usize = 128 * 1024;
const PAIR: Pair = Pair { public: "packaging/template-index-key.pub", secret: "NODECRAFT_TEMPLATES_SIGNING_KEY" };

pub fn key(root: &Path, rest: &[&str]) -> Result<(), String> {
    let [secret] = rest else {
        return Err("usage: cargo xtask template-key <file for the private key, outside the repository>".into());
    };
    let secret = Path::new(secret);
    let public = new_pair(root, &PAIR, secret)?;
    println!("public key {public} added to {}.", PAIR.public);
    println!("private key written to {}. Store it as the templates repository's secret, then delete the file:", secret.display());
    println!("  gh secret set {} --repo CypherNaught-0x/nodecraft-templates < {}", PAIR.secret, secret.display());
    println!("Commit the public key only once that repository publishes a signed index: an app that carries it refuses an unsigned one (docs/releasing.md).");
    Ok(())
}

pub fn sign(root: &Path, rest: &[&str]) -> Result<(), String> {
    let [index] = rest else {
        return Err("usage: cargo xtask template-sign <index.json>".into());
    };
    let secret = std::env::var(PAIR.secret).map_err(|_| format!("{} is not set", PAIR.secret))?;
    let key = signing_key(&secret, PAIR.secret)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| "this machine's clock is before 1970")?.as_secs();
    let index = Path::new(index);
    let serial = write(&key, &public_keys(root, PAIR.public)?, index, now)?;
    println!("signed {} with serial {serial}, for the public key {}", index.display(), hex(key.verifying_key().as_bytes()));
    Ok(())
}

/// Writes `index`'s signature beside it, with a serial above the last one's; the serial.
fn write(key: &SigningKey, known: &[String], index: &Path, now: u64) -> Result<u64, String> {
    // A signature no copy of the app accepts would only fail on people's machines.
    let public = hex(key.verifying_key().as_bytes());
    if !known.is_empty() && !known.iter().any(|known| known.eq_ignore_ascii_case(&public)) {
        return Err(format!("{}'s public key {public} isn't in {}, so the app would refuse this index", PAIR.secret, PAIR.public));
    }
    let bytes = std::fs::read(index).map_err(|e| format!("{}: {e}", index.display()))?;
    if bytes.len() > MAX_INDEX_BYTES {
        return Err(format!("{} is larger than the {MAX_INDEX_BYTES} bytes the app reads", index.display()));
    }
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", index.display()))?;
    if parsed.get("templates").and_then(serde_json::Value::as_array).is_none() {
        return Err(format!("{} isn't a template index", index.display()));
    }
    let signature = Path::new(index).with_file_name("index.json.sig");
    let last = match std::fs::read(&signature) {
        Ok(last) => last.first_chunk::<8>().map(|serial| u64::from_be_bytes(*serial)).ok_or_else(|| format!("{} is damaged", signature.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(format!("{}: {e}", signature.display())),
    };
    // The time, so that signing needs nothing remembered; above the last one also on a clock that
    // runs behind.
    let serial = now.max(last.checked_add(1).ok_or("no serial is left above the last one")?);
    std::fs::write(&signature, signed(key, serial, &bytes)).map_err(|e| format!("{}: {e}", signature.display()))?;
    Ok(serial)
}

fn signed(key: &SigningKey, serial: u64, index: &[u8]) -> Vec<u8> {
    let serial = serial.to_be_bytes();
    let message = [SIGNATURE_CONTEXT, &serial, index].concat();
    [&serial[..], &key.sign(&message).to_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine's `the_index_signature_matches_the_publishing_tool` checks this same vector.
    #[test]
    fn signatures_match_the_app_s_scheme() {
        assert_eq!(
            hex(&signed(&SigningKey::from_bytes(&[7; 32]), 258, b"{}")),
            "00000000000001025f6bcf863aa447f677f4cf9fe049da6f5bad5c3583c44e3d6c4e17d99e91085589c8559c00763fb51780f4235772bd6b44ffed92b9eb4af1fff39df5b33ab60a"
        );
    }

    #[test]
    fn each_signature_has_a_higher_serial_and_a_key_the_app_knows() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.json");
        let key = SigningKey::from_bytes(&[7; 32]);
        std::fs::write(&index, br#"{"schema_version":1,"templates":[]}"#).unwrap();
        assert_eq!(write(&key, &[], &index, 100).unwrap(), 100);
        assert_eq!(write(&key, &[hex(key.verifying_key().as_bytes()).to_uppercase()], &index, 90).unwrap(), 101, "a clock behind the last one");
        let written = std::fs::read(dir.path().join("index.json.sig")).unwrap();
        assert_eq!(written, signed(&key, 101, &std::fs::read(&index).unwrap()));
        let other = hex(SigningKey::from_bytes(&[8; 32]).verifying_key().as_bytes());
        assert!(write(&key, &[other], &index, 200).unwrap_err().contains("isn't in"));
        for bad in [&b"[]"[..], b"not json", b"{}"] {
            std::fs::write(&index, bad).unwrap();
            assert!(write(&key, &[], &index, 200).is_err());
        }
        assert_eq!(std::fs::read(dir.path().join("index.json.sig")).unwrap(), written, "a refusal leaves the last signature");
    }

    #[test]
    fn a_new_pair_adds_the_public_key_and_never_replaces_a_file() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("packaging")).unwrap();
        std::fs::write(root.path().join(PAIR.public), "# Comments.").unwrap();
        let secret = root.path().join("secret");
        key(root.path(), &[secret.to_str().unwrap()]).unwrap();
        let made = signing_key(&std::fs::read_to_string(&secret).unwrap(), PAIR.secret).unwrap();
        assert_eq!(public_keys(root.path(), PAIR.public).unwrap(), [hex(made.verifying_key().as_bytes())]);
        assert!(key(root.path(), &[secret.to_str().unwrap()]).is_err());
        assert_eq!(public_keys(root.path(), PAIR.public).unwrap().len(), 1);
    }
}
