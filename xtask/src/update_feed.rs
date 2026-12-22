//! `cargo xtask update-key` and `cargo xtask update-feed`: the signed update feed (#540).
//!
//! A release's feed, `nodecraft-update.json`, names each platform's update payload with its size
//! and BLAKE3 hash; `nodecraft-update.json.sig` is the Ed25519 signature of
//! `NodeCraft update feed v1\n` followed by the feed's bytes, in hex. The app checks both against
//! the public keys in `packaging/update-key.pub` (crates/engine/src/update_install.rs) before it
//! installs anything. The private key is the release secret `NODECRAFT_UPDATE_SIGNING_KEY`: 64
//! hex digits, never committed.

use ed25519_dalek::{Signer, SigningKey};
use std::path::Path;

/// Must match `update_install::SIGNED_PREFIX`.
const SIGNED_PREFIX: &[u8] = b"NodeCraft update feed v1\n";
const FEED_FILE: &str = "nodecraft-update.json";
const SIGNATURE_FILE: &str = "nodecraft-update.json.sig";
const PUBLIC_KEYS: &str = "packaging/update-key.pub";
const SECRET_ENV: &str = "NODECRAFT_UPDATE_SIGNING_KEY";

/// Each platform's payload: its feed target and its file name's ending after the version. macOS is
/// Apple Silicon only; the retired `macos-universal` payload is deliberately not mapped, so an Intel
/// Mac is never offered an arm64 app (docs/decisions/2026-12-18-macos-apple-silicon-only.md).
const PAYLOADS: &[(&str, &str)] = &[
    ("macos-arm64", "-macos-arm64.app.zip"),
    ("linux-x86_64", "-linux-x86_64.AppImage"),
    ("linux-aarch64", "-linux-aarch64.AppImage"),
    ("windows-x64", "-windows-x64.msi"),
    ("windows-arm64", "-windows-arm64.msi"),
];

pub fn key(root: &Path, rest: &[&str]) -> Result<(), String> {
    let [secret] = rest else {
        return Err("usage: cargo xtask update-key <file for the private key, outside the repository> | --check".into());
    };
    if *secret == "--check" {
        let public = std::fs::read_to_string(root.join(PUBLIC_KEYS)).map_err(|e| format!("{PUBLIC_KEYS}: {e}"))?;
        println!("{}", check(&public, &std::env::var(SECRET_ENV).unwrap_or_default())?);
        return Ok(());
    }
    let secret = Path::new(secret);
    let public = new_pair(root, &Pair { public: PUBLIC_KEYS, secret: SECRET_ENV }, secret)?;
    println!("public key {public} added to {PUBLIC_KEYS}; commit it.");
    println!("private key written to {}. Store it as the release secret, then delete the file:", secret.display());
    println!("  gh secret set {SECRET_ENV} --env release < {}", secret.display());
    println!("Do both before the next release, and take the \"can't install updates yet\" note out of docs/install.md (docs/releasing.md, owner checklist).");
    Ok(())
}

/// Where a signing key's two halves live.
pub struct Pair {
    /// The committed file of public keys.
    pub public: &'static str,
    /// The secret holding the private key.
    pub secret: &'static str,
}

/// Makes a key pair: the private key goes in the new file `secret`, the public one, returned as
/// hex, is added to `pair`'s file.
pub fn new_pair(root: &Path, pair: &Pair, secret: &Path) -> Result<String, String> {
    let keys = root.join(pair.public);
    let mut text = std::fs::read_to_string(&keys).map_err(|e| format!("{}: {e}", pair.public))?;
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("no randomness for a key: {e}"))?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(secret).map_err(|e| format!("{}: {e} (it must not exist yet)", secret.display()))?;
    std::io::Write::write_all(&mut file, format!("{}\n", hex(&seed)).as_bytes()).map_err(|e| format!("{}: {e}", secret.display()))?;
    let public = hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes());
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&public);
    text.push('\n');
    std::fs::write(&keys, text).map_err(|e| format!("{}: {e}", pair.public))?;
    Ok(public)
}

/// The keys in the committed file `public`, as written.
pub fn public_keys(root: &Path, public: &str) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(root.join(public)).map_err(|e| format!("{public}: {e}"))?;
    Ok(key_lines(&text).map(str::to_owned).collect())
}

fn key_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// What a release built now can say about updates: the two halves of the key must both be there and
/// belong together, or both be missing. With only one, the app would claim it can install updates
/// no release provides, or a release would carry a feed every installed copy refuses.
fn check(public: &str, secret: &str) -> Result<&'static str, String> {
    let keys: Vec<&str> = key_lines(public).collect();
    let secret = secret.trim();
    match (keys.is_empty(), secret.is_empty()) {
        (true, true) => Ok("No update key: this release has no update feed, and the app links its release notes instead of installing."),
        (false, true) => Err(format!(
            "{PUBLIC_KEYS} has a key but {SECRET_ENV} is not set, so the app would offer to install updates that no release signs. Store the private key in the `release` environment (docs/releasing.md), or remove the public key."
        )),
        (true, false) => Err(format!(
            "{SECRET_ENV} is set but {PUBLIC_KEYS} has no key, so no copy of the app would accept the feed. Commit the public key first (docs/releasing.md)."
        )),
        (false, false) => {
            let public = hex(signing_key(secret, SECRET_ENV)?.verifying_key().as_bytes());
            if keys.iter().any(|key| key.eq_ignore_ascii_case(&public)) {
                Ok("The update signing key matches: this release gets a signed update feed.")
            } else {
                Err(format!("{SECRET_ENV}'s public key {public} isn't in {PUBLIC_KEYS}, so the app would refuse this release's feed"))
            }
        }
    }
}

/// The private key in `secret`, the value of the variable `name`.
pub fn signing_key(secret: &str, name: &str) -> Result<SigningKey, String> {
    let seed: [u8; 32] = unhex(secret.trim()).and_then(|bytes| bytes.try_into().ok()).ok_or_else(|| format!("{name} isn't 64 hex digits"))?;
    Ok(SigningKey::from_bytes(&seed))
}

pub fn feed(root: &Path, rest: &[&str]) -> Result<(), String> {
    let [dir, version] = rest else {
        return Err("usage: cargo xtask update-feed <release artifact folder> <version>".into());
    };
    crate::version::validate(version)?;
    let secret = std::env::var(SECRET_ENV).map_err(|_| format!("{SECRET_ENV} is not set"))?;
    let signing = signing_key(&secret, SECRET_ENV)?;
    // A feed the app can't verify would only fail on people's machines: refuse it here.
    check(&std::fs::read_to_string(root.join(PUBLIC_KEYS)).map_err(|e| format!("{PUBLIC_KEYS}: {e}"))?, &secret)?;
    let dir = Path::new(dir);
    let (body, found) = build(dir, version)?;
    std::fs::write(dir.join(FEED_FILE), &body).map_err(|e| format!("{FEED_FILE}: {e}"))?;
    std::fs::write(dir.join(SIGNATURE_FILE), format!("{}\n", sign(&signing, &body))).map_err(|e| format!("{SIGNATURE_FILE}: {e}"))?;
    println!("signed {FEED_FILE} for {version}: {}", found.join(", "));
    Ok(())
}

/// The feed for the payloads in `dir`, and the targets it lists.
fn build(dir: &Path, version: &str) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut targets = serde_json::Map::new();
    for (target, ending) in PAYLOADS {
        let file = format!("nodecraft-{version}{ending}");
        let path = dir.join(&file);
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("{file}: {e}"))?;
        targets.insert((*target).into(), serde_json::json!({"file": file, "size": bytes.len(), "blake3": blake3::hash(&bytes).to_hex().as_str()}));
    }
    if targets.is_empty() {
        return Err(format!("no update payloads for {version} in {}", dir.display()));
    }
    let found = targets.keys().cloned().collect();
    // A prerelease as the release workflow decides it: the version has a `-pre` tag.
    let feed = serde_json::json!({"format": 1, "version": version, "prerelease": version.contains('-'), "targets": targets});
    let mut body = serde_json::to_vec_pretty(&feed).map_err(|e| e.to_string())?;
    body.push(b'\n');
    Ok((body, found))
}

fn sign(key: &SigningKey, feed: &[u8]) -> String {
    let mut message = SIGNED_PREFIX.to_vec();
    message.extend_from_slice(feed);
    hex(&key.sign(&message).to_bytes())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    (0..text.len()).step_by(2).map(|at| text.get(at..at + 2).and_then(|pair| u8::from_str_radix(pair, 16).ok())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The engine's `the_signature_scheme_matches_the_release_tooling` checks this same vector.
    #[test]
    fn signatures_match_the_app_s_scheme() {
        let key = SigningKey::from_bytes(&[7; 32]);
        assert_eq!(hex(key.verifying_key().as_bytes()), "ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c");
        assert_eq!(
            sign(&key, b"{}"),
            "d83f7739e03e935b511ef87ddb6cd096ba08b912074caf58d2ce97bc4657c9dfa08b9bcd10ff87cadd1d2a25c662bee95b78901a6e20f06ae039116c64678b06"
        );
        assert_eq!(unhex("0aFf"), Some(vec![0x0a, 0xff]));
        assert_eq!(unhex("0"), None);
        assert_eq!(unhex("zz"), None);
        assert_eq!(unhex("é0"), None);
    }

    #[test]
    fn a_release_needs_both_halves_of_the_key_or_neither() {
        // The seed the tests above sign with; no real key.
        let secret = hex(&[7; 32]);
        let public = hex(SigningKey::from_bytes(&[7; 32]).verifying_key().as_bytes());
        let comments = "# Only comments.\n\n";
        let with_key = format!("{comments}{}\n", public.to_uppercase());
        assert!(check(comments, "").unwrap().starts_with("No update key"));
        assert!(check(&with_key, &format!("{secret}\n")).unwrap().contains("signed update feed"));
        for (keys, secret, why) in [
            (with_key.as_str(), "", "is not set"),
            (with_key.as_str(), " \n", "is not set"),
            (comments, secret.as_str(), "has no key"),
            (with_key.as_str(), &hex(&[8; 32]), "isn't in"),
            (with_key.as_str(), "not a key", "64 hex digits"),
        ] {
            let error = check(keys, secret).unwrap_err();
            assert!(error.contains(why), "{error}");
            assert!(secret.trim().is_empty() || !error.contains(secret), "the private key must not be printed");
        }
    }

    #[test]
    fn the_feed_lists_the_payloads_present() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("nodecraft-0.3.0-linux-x86_64.AppImage"), b"appimage").unwrap();
        std::fs::write(dir.path().join("nodecraft-0.3.0-windows-x64.msi"), b"msi").unwrap();
        // Another version's payload and other artifacts are left out.
        std::fs::write(dir.path().join("nodecraft-0.2.0-windows-arm64.msi"), b"old").unwrap();
        std::fs::write(dir.path().join("nodecraft-0.3.0-macos-arm64.dmg"), b"dmg").unwrap();
        let (body, found) = build(dir.path(), "0.3.0").unwrap();
        assert_eq!(found, ["linux-x86_64", "windows-x64"]);
        // The macOS app bundle is the arm64 payload; a universal one is no longer published.
        std::fs::write(dir.path().join("nodecraft-0.3.0-macos-arm64.app.zip"), b"app").unwrap();
        std::fs::write(dir.path().join("nodecraft-0.3.0-macos-universal.app.zip"), b"universal").unwrap();
        let (with_mac, found) = build(dir.path(), "0.3.0").unwrap();
        assert_eq!(found, ["linux-x86_64", "macos-arm64", "windows-x64"]);
        let mac: serde_json::Value = serde_json::from_slice(&with_mac).unwrap();
        assert_eq!(mac["targets"]["macos-arm64"]["file"], "nodecraft-0.3.0-macos-arm64.app.zip");
        assert!(mac["targets"].get("macos-universal").is_none());
        let feed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(feed["version"], "0.3.0");
        assert_eq!(feed["format"], 1);
        assert_eq!(feed["prerelease"], false);
        assert_eq!(feed["targets"]["windows-x64"]["file"], "nodecraft-0.3.0-windows-x64.msi");
        assert_eq!(feed["targets"]["windows-x64"]["size"], 3);
        assert_eq!(feed["targets"]["windows-x64"]["blake3"], blake3::hash(b"msi").to_hex().as_str());
        assert!(build(dir.path(), "9.9.9").is_err());
        std::fs::write(dir.path().join("nodecraft-0.4.0-rc.1-windows-x64.msi"), b"rc").unwrap();
        let (body, _) = build(dir.path(), "0.4.0-rc.1").unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["prerelease"], true);
    }
}
