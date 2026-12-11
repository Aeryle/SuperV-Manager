//! Checks that what was downloaded was really published by the project it
//! claims to come from.
//!
//! The signing keys are part of the program: a key is never fetched from the
//! network, and a signature made by any other key is refused. Nothing in a
//! checksum list is used before its signature has been verified.
//!
//! Projects sign in three ways, and all three are understood here:
//!
//! * a checksum list with a detached signature beside it (Ubuntu, Debian,
//!   Kali, Linux Mint): [`verify_detached`];
//! * a checksum list with the signature inside the same file (Fedora):
//!   [`verify_clearsigned`];
//! * a detached signature of the image itself (Arch Linux):
//!   [`verify_detached_stream`].

use pgp::composed::{CleartextSignedMessage, Deserializable, DetachedSignature, SignedPublicKey};
use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::{Signature, SignatureType};
use pgp::types::{ExpirationDuration, KeyDetails};

/// A signing key that ships with the program.
pub struct PinnedKey {
    /// Who the key belongs to, for messages.
    pub owner: &'static str,
    /// The full fingerprint, forty upper case hexadecimal digits. The
    /// embedded key must match it, which guards against a swapped key file.
    pub fingerprint: &'static str,
    /// Where the project documents this fingerprint.
    pub documented_at: &'static str,
    armored: &'static str,
}

pub static UBUNTU: PinnedKey = PinnedKey {
    owner: "Ubuntu",
    fingerprint: "843938DF228D22F7B3742BC0D94AA3F0EFE21092",
    documented_at: "https://ubuntu.com/tutorials/how-to-verify-ubuntu",
    armored: include_str!("keys/ubuntu.asc"),
};

pub static DEBIAN: PinnedKey = PinnedKey {
    owner: "Debian",
    fingerprint: "DF9B9C49EAA9298432589D76DA87E80D6294BE9B",
    documented_at: "https://www.debian.org/CD/verify",
    armored: include_str!("keys/debian.asc"),
};

pub static KALI: PinnedKey = PinnedKey {
    owner: "Kali Linux",
    fingerprint: "827C8569F2518CC677FECA1AED65462EC8D5E4C5",
    documented_at: "https://www.kali.org/docs/introduction/download-images-securely/",
    armored: include_str!("keys/kali.asc"),
};

pub static MINT: PinnedKey = PinnedKey {
    owner: "Linux Mint",
    fingerprint: "27DEB15644C6B3CF3BD7D291300F846BA25BAE09",
    documented_at: "https://linuxmint-installation-guide.readthedocs.io/en/latest/verify.html",
    armored: include_str!("keys/mint.asc"),
};

/// The release engineer who signs Arch Linux's installation images.
pub static ARCH: PinnedKey = PinnedKey {
    owner: "Arch Linux",
    fingerprint: "3E80CA1A8B89F69CBA57D98A76A5EF9054449A5C",
    documented_at: "https://archlinux.org/download/",
    armored: include_str!("keys/arch.asc"),
};

// Fedora makes a new key for every release. The next release's key is
// published well ahead, which is why it can already be here.
pub static FEDORA_45: PinnedKey = PinnedKey {
    owner: "Fedora",
    fingerprint: "4F50A6114CD5C6976A7F1179655A4B02F577861E",
    documented_at: "https://fedoraproject.org/security/",
    armored: include_str!("keys/fedora-45.asc"),
};

pub static FEDORA_46: PinnedKey = PinnedKey {
    owner: "Fedora",
    fingerprint: "D924B10D3E810DABDD8B56B596E7E91491211FCE",
    documented_at: "https://fedoraproject.org/security/",
    armored: include_str!("keys/fedora-46.asc"),
};

/// A throwaway key made for the tests; it vouches for nothing real.
#[cfg(test)]
pub static TEST: PinnedKey = PinnedKey {
    owner: "Test",
    fingerprint: "BFFF1CED1E4377F18570311782654D956C35E72C",
    documented_at: "https://example.invalid/",
    armored: include_str!("keys/test.asc"),
};

/// What a good signature proves.
#[derive(Clone, Debug, PartialEq)]
pub struct Signer {
    /// The name on the key, such as "Debian CD signing key <…>".
    pub name: String,
    pub fingerprint: String,
    /// When the signature was made, in seconds since 1970.
    pub signed_at: i64,
}

/// How far a signature may lie in the future before it is refused, to allow
/// for a clock that is a little off.
const CLOCK_SLACK: i64 = 24 * 3600;

/// Groups a fingerprint in blocks of four, the way it is printed elsewhere.
pub fn spaced(fingerprint: &str) -> String {
    let mut out = String::with_capacity(fingerprint.len() + fingerprint.len() / 4);
    for (i, c) in fingerprint.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn seconds(duration: ExpirationDuration) -> Option<i64> {
    match duration {
        ExpirationDuration::NoExpiration => None,
        ExpirationDuration::Expiring { duration } => Some(i64::from(duration.get())),
    }
}

/// Loads a pinned key and checks that it is the expected one, that it is
/// intact, and that it can still be used at `now`.
fn load(pinned: &PinnedKey, now: i64) -> Result<SignedPublicKey, String> {
    let owner = pinned.owner;
    let (key, _) = SignedPublicKey::from_string(pinned.armored)
        .map_err(|e| t!("The built-in {owner} signing key could not be read: {error}", owner = owner, error = e))?;
    let fingerprint = format!("{:X}", key.fingerprint());
    if fingerprint != pinned.fingerprint {
        return Err(t!("The built-in {owner} signing key is not the expected one (found {fingerprint}).", owner = owner, fingerprint = fingerprint));
    }
    key.verify_bindings()
        .map_err(|e| t!("The built-in {owner} signing key is damaged: {error}", owner = owner, error = e))?;
    if !key.details.revocation_signatures.is_empty() {
        return Err(t!("The built-in {owner} signing key has been revoked.", owner = owner));
    }
    // The newest self-signature decides when the key expires.
    let newest = key
        .details
        .users
        .iter()
        .flat_map(|user| user.signatures.iter())
        .chain(key.details.direct_signatures.iter())
        .filter(|sig| sig.created().is_some())
        .max_by_key(|sig| sig.created().map(|t| t.as_secs()));
    if let Some(lifetime) = newest.and_then(|sig| sig.key_expiration_time()).and_then(seconds) {
        let expires = i64::from(key.created_at().as_secs()) + lifetime;
        if now >= expires {
            return Err(format!(
                "The {owner} signing key built into this version expired on {}. \
                 Update the application to download {owner} images again.",
                crate::util::fmt_date(expires)
            ));
        }
    }
    Ok(key)
}

fn strong(hash: Option<HashAlgorithm>) -> bool {
    matches!(
        hash,
        Some(HashAlgorithm::Sha256 | HashAlgorithm::Sha384 | HashAlgorithm::Sha512)
    )
}

/// Whether `signature` is a good signature by `key`: either by its primary
/// key, or by one of its subkeys that is allowed to sign. `data` hands out
/// what was signed, from the start, each time it is called; `None` means it
/// could not be read.
fn made_by<R: std::io::Read>(key: &SignedPublicKey, signature: &Signature, mut data: impl FnMut() -> Option<R>) -> bool {
    // A key that the signature does not name is turned down before any of
    // the data is read, so a large file is read once at most per candidate.
    if data().is_some_and(|data| signature.verify(&key.primary_key, data).is_ok()) {
        return true;
    }
    key.public_subkeys.iter().any(|subkey| {
        subkey.signatures.iter().any(|binding| binding.key_flags().sign())
            && data().is_some_and(|data| signature.verify(&subkey.key, data).is_ok())
    })
}

/// What was signed, for messages.
#[derive(Clone, Copy)]
enum Signed<'a> {
    List,
    File(&'a str),
}

/// Looks for a signature that is both genuine (`genuine` says so) and
/// acceptable, and says who made it.
fn judge<'a>(
    pinned: &PinnedKey,
    key: &SignedPublicKey,
    signatures: impl Iterator<Item = &'a Signature>,
    mut genuine: impl FnMut(&Signature) -> bool,
    what: Signed<'_>,
    now: i64,
) -> Result<Signer, String> {
    let owner = pinned.owner;
    let mut seen = 0;
    let mut refusal = None;
    for signature in signatures {
        seen += 1;
        if !matches!(
            signature.typ(),
            Some(SignatureType::Binary | SignatureType::Text)
        ) {
            continue;
        }
        if !genuine(signature) {
            continue;
        }
        // From here on the signature is genuine; what is left is policy.
        if !strong(signature.hash_alg()) {
            refusal = Some(t!("it uses an outdated hash algorithm").to_owned());
            continue;
        }
        let Some(created) = signature.created().map(|t| i64::from(t.as_secs())) else {
            refusal = Some(t!("it does not say when it was made").to_owned());
            continue;
        };
        if created > now + CLOCK_SLACK {
            refusal = Some(t!("it is dated in the future (check the date and time of this PC)").to_owned());
            continue;
        }
        if created < i64::from(key.created_at().as_secs()) {
            refusal = Some(t!("it is dated before its key existed").to_owned());
            continue;
        }
        if let Some(lifetime) = signature.signature_expiration_time().and_then(seconds)
            && now >= created + lifetime
        {
            refusal = Some(t!("it has expired").to_owned());
            continue;
        }
        let name = key
            .details
            .users
            .first()
            .and_then(|user| user.id.as_str())
            .unwrap_or(owner)
            .to_owned();
        return Ok(Signer {
            name,
            fingerprint: pinned.fingerprint.to_owned(),
            signed_at: created,
        });
    }

    Err(match (refusal, what) {
        (Some(reason), _) => t!("The {owner} signature was refused: {reason}.", owner = owner, reason = reason),
        (None, _) if seen == 0 => t!("The signature file holds no signature.").to_owned(),
        (None, Signed::List) => t!("The checksum list is not signed by the {owner} key built into this application, or it was changed after it was signed. Nothing was kept.", owner = owner),
        (None, Signed::File(file)) => t!("{file} is not signed by the {owner} key built into this application, or it was changed after it was signed.", file = file, owner = owner),
    })
}

/// The signatures in a detached signature file, armored or binary.
fn detached(signature: &[u8]) -> Result<Vec<Signature>, String> {
    let (signatures, _) = DetachedSignature::from_reader_many(signature)
        .map_err(|e| t!("The signature file is not an OpenPGP signature: {error}", error = e))?;
    Ok(signatures.flatten().map(|candidate| candidate.signature).collect())
}

/// Verifies a detached OpenPGP signature (armored or binary) over `data`
/// against a pinned key. `now` is the current time in seconds since 1970.
pub fn verify_detached(
    pinned: &PinnedKey,
    data: &[u8],
    signature: &[u8],
    now: i64,
) -> Result<Signer, String> {
    let key = load(pinned, now)?;
    let signatures = detached(signature)?;
    judge(pinned, &key, signatures.iter(), |signature| made_by(&key, signature, || Some(data)), Signed::List, now)
}

/// Verifies a detached signature over something too large to hold in
/// memory, such as a whole image. `open` hands out the data from its start
/// each time it is called. `file` names it in messages.
pub fn verify_detached_stream<R: std::io::Read>(
    pinned: &PinnedKey,
    file: &str,
    mut open: impl FnMut() -> Option<R>,
    signature: &[u8],
    now: i64,
) -> Result<Signer, String> {
    let key = load(pinned, now)?;
    let signatures = detached(signature)?;
    judge(pinned, &key, signatures.iter(), |signature| made_by(&key, signature, &mut open), Signed::File(file), now)
}

/// Verifies a document that carries its signature inside (`-----BEGIN PGP
/// SIGNED MESSAGE-----`). Returns the signer and the text that was signed:
/// only that text may be used, never the document as it was downloaded.
pub fn verify_clearsigned(pinned: &PinnedKey, document: &[u8], now: i64) -> Result<(Signer, String), String> {
    let key = load(pinned, now)?;
    let text = std::str::from_utf8(document).map_err(|_| t!("The checksum list is not text.").to_owned())?;
    let (message, _) = CleartextSignedMessage::from_string(text)
        .map_err(|e| t!("The checksum list is not a signed document: {error}", error = e))?;
    let signed = message.signed_text();
    let signer = judge(
        pinned,
        &key,
        message.signatures().iter(),
        |signature| made_by(&key, signature, || Some(signed.as_bytes())),
        Signed::List,
        now,
    )?;
    Ok((signer, signed))
}

/// One line of a checksum list.
#[derive(Clone, Debug, PartialEq)]
pub struct SumEntry {
    pub file_name: String,
    pub sha256: [u8; 32],
}

/// A SHA-256 written as 64 hexadecimal digits.
pub fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file name that is safe to use as it is: no folders, nothing but plain
/// letters, digits, dots, dashes and underscores, and not a hidden file.
pub fn plain_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Parses a checksum list: lines of "<hash>  <name>" or "<hash> *<name>", or
/// of "SHA256 (<name>) = <hash>" as Fedora writes them. Lines of another
/// form are an error rather than skipped: the list is signed, so it should
/// be clean. Entries that name a file in a folder are left out.
pub fn parse_sums(text: &[u8]) -> Result<Vec<SumEntry>, String> {
    let text = std::str::from_utf8(text).map_err(|_| t!("The checksum list is not text.").to_owned())?;
    let mut entries = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (hash, name) = match line.strip_prefix("SHA256 (") {
            Some(rest) => rest.rsplit_once(") = ").map(|(name, hash)| (hash, name)),
            None => line
                .split_once(' ')
                .map(|(hash, name)| (hash, name.strip_prefix([' ', '*']).unwrap_or(name))),
        }
        .ok_or_else(|| t!("The checksum list has a line that is not a checksum.").to_owned())?;
        let sha256 = unhex(hash)
            .ok_or_else(|| t!("The checksum list has a line that is not a SHA-256 checksum.").to_owned())?;
        if plain_file_name(name) {
            entries.push(SumEntry {
                file_name: name.to_owned(),
                sha256,
            });
        }
    }
    if entries.is_empty() {
        return Err(t!("The checksum list names no usable file.").to_owned());
    }
    Ok(entries)
}

/// The numbers of a version such as "26.04.1" or "45-1.4", or `None` if
/// `text` is not one.
pub fn version(text: &str) -> Option<Vec<u32>> {
    if text.is_empty() {
        return None;
    }
    text.split(['.', '-']).map(|part| part.parse().ok()).collect()
}

/// What a folder listing (an HTML index page) links to, as plain names:
/// "22.3/" gives "22.3". Links that lead anywhere else are left out.
///
/// A listing is not signed. It only decides which files are asked for;
/// whatever comes back is still verified.
pub fn listing(page: &[u8]) -> Vec<String> {
    let page = String::from_utf8_lossy(page);
    let mut names: Vec<String> = Vec::new();
    for part in page.split("href=\"").skip(1) {
        let Some((link, _)) = part.split_once('"') else { continue };
        let name = link.strip_suffix('/').unwrap_or(link);
        if plain_file_name(name) && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// The newest of `names` that is a version and that `wanted` accepts.
pub fn newest<'a>(names: &'a [String], wanted: impl Fn(&str) -> bool) -> Option<&'a str> {
    names
        .iter()
        .filter(|name| wanted(name))
        .filter_map(|name| Some((version(name)?, name.as_str())))
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, name)| name)
}

/// The newest name of the form `<prefix><version><suffix>`.
pub fn newest_named<'a>(names: &'a [String], prefix: &str, suffix: &str) -> Option<&'a str> {
    names
        .iter()
        .filter_map(|name| {
            let middle = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((version(middle)?, name.as_str()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, name)| name)
}

/// Picks the newest file named `<prefix><version><suffix>` from a list.
pub fn pick<'a>(entries: &'a [SumEntry], prefix: &str, suffix: &str) -> Option<&'a SumEntry> {
    entries
        .iter()
        .filter_map(|entry| {
            let middle = entry.file_name.strip_prefix(prefix)?.strip_suffix(suffix)?;
            Some((version(middle)?, entry))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, entry)| entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real files, fetched on 2026-12-10 and checked with GnuPG as well.
    const UBUNTU_SUMS: &[u8] = include_bytes!("fixtures/ubuntu-SHA256SUMS");
    const UBUNTU_SIG: &[u8] = include_bytes!("fixtures/ubuntu-SHA256SUMS.gpg");
    const DEBIAN_SUMS: &[u8] = include_bytes!("fixtures/debian-SHA256SUMS");
    const DEBIAN_SIG: &[u8] = include_bytes!("fixtures/debian-SHA256SUMS.sign");
    const KALI_SUMS: &[u8] = include_bytes!("fixtures/kali-SHA256SUMS");
    const KALI_SIG: &[u8] = include_bytes!("fixtures/kali-SHA256SUMS.gpg");
    const MINT_SUMS: &[u8] = include_bytes!("fixtures/mint-sha256sum.txt");
    const MINT_SIG: &[u8] = include_bytes!("fixtures/mint-sha256sum.txt.gpg");
    const FEDORA_LIST: &[u8] = include_bytes!("fixtures/fedora-CHECKSUM");
    const ARCH_NAMES: &[u8] = include_bytes!("fixtures/arch-sha256sums.txt");
    /// The signature of archlinux-2026.12.01-x86_64.iso. The image itself is
    /// far too large to keep here; `live_download` checks the two together.
    const ARCH_SIG: &[u8] = include_bytes!("fixtures/arch-image.sig");
    const TEST_IMAGE: &[u8] = include_bytes!("fixtures/test-image.bin");
    const TEST_IMAGE_SIG: &[u8] = include_bytes!("fixtures/test-image.bin.sig");

    /// 2026-12-10, the day the fixtures were fetched.
    const NOW: i64 = 1_796_860_800;

    #[test]
    fn genuine_lists_verify_against_their_own_key() {
        let ubuntu = verify_detached(&UBUNTU, UBUNTU_SUMS, UBUNTU_SIG, NOW).unwrap();
        assert!(ubuntu.name.contains("Ubuntu CD Image Automatic Signing Key"), "{}", ubuntu.name);
        assert_eq!(ubuntu.fingerprint, UBUNTU.fingerprint);
        assert!(ubuntu.signed_at > 1_780_000_000 && ubuntu.signed_at < NOW);

        let debian = verify_detached(&DEBIAN, DEBIAN_SUMS, DEBIAN_SIG, NOW).unwrap();
        assert!(debian.name.contains("Debian CD signing key"), "{}", debian.name);

        let kali = verify_detached(&KALI, KALI_SUMS, KALI_SIG, NOW).unwrap();
        assert!(kali.name.contains("Kali Linux"), "{}", kali.name);
    }

    #[test]
    fn a_list_signed_beside_it_or_inside_it_verifies() {
        let mint = verify_detached(&MINT, MINT_SUMS, MINT_SIG, NOW).unwrap();
        assert!(mint.name.contains("Linux Mint ISO Signing Key"), "{}", mint.name);
        let entries = parse_sums(MINT_SUMS).unwrap();
        assert_eq!(pick(&entries, "linuxmint-", "-cinnamon-64bit.iso").unwrap().file_name, "linuxmint-22.3-cinnamon-64bit.iso");

        // Fedora's list carries its signature inside.
        let (fedora, text) = verify_clearsigned(&FEDORA_45, FEDORA_LIST, NOW).unwrap();
        assert!(fedora.name.contains("Fedora (45)"), "{}", fedora.name);
        assert_eq!(fedora.fingerprint, FEDORA_45.fingerprint);
        let entries = parse_sums(text.as_bytes()).unwrap();
        assert_eq!(entries.len(), 1);
        let image = pick(&entries, "Fedora-Workstation-Live-", ".x86_64.iso").unwrap();
        assert_eq!(image.file_name, "Fedora-Workstation-Live-45-1.4.x86_64.iso");
        assert_eq!(hex(&image.sha256), "68338c6bfe4f0d64151f2e47efe9f44a8855ad05b460e56b844fb3fa2c9a3beb");

        // Every Fedora release has its own key; the next one's does not do.
        assert!(verify_clearsigned(&FEDORA_46, FEDORA_LIST, NOW).is_err());
        // One changed digit inside the signed text.
        let changed = String::from_utf8_lossy(FEDORA_LIST).replace("68338c6b", "78338c6b");
        let error = verify_clearsigned(&FEDORA_45, changed.as_bytes(), NOW).unwrap_err();
        assert!(error.contains("not signed by the Fedora key"), "{error}");
        // What stands outside the signed part is not part of the answer.
        let mut padded = b"SHA256 (evil.iso) = 0000000000000000000000000000000000000000000000000000000000000000\n".to_vec();
        padded.extend_from_slice(FEDORA_LIST);
        if let Ok((_, text)) = verify_clearsigned(&FEDORA_45, &padded, NOW) {
            assert!(!text.contains("evil"));
        }
        // Something that is not a signed document at all.
        assert!(verify_clearsigned(&FEDORA_45, MINT_SUMS, NOW).is_err());
        assert!(verify_clearsigned(&FEDORA_45, b"", NOW).is_err());
        assert!(verify_clearsigned(&FEDORA_45, &[0xff, 0xfe, 0x00], NOW).is_err());
    }

    #[test]
    fn a_signature_of_an_image_is_checked_while_the_image_is_read() {
        let mut opened = 0;
        let signer = verify_detached_stream(
            &TEST,
            "test.iso",
            || {
                opened += 1;
                Some(TEST_IMAGE)
            },
            TEST_IMAGE_SIG,
            NOW,
        )
        .unwrap();
        assert!(signer.name.contains("Test image signing key"));
        assert_eq!(opened, 1, "a large image is read once");

        let mut changed = TEST_IMAGE.to_vec();
        *changed.last_mut().unwrap() ^= 1;
        let error = verify_detached_stream(&TEST, "test.iso", || Some(changed.as_slice()), TEST_IMAGE_SIG, NOW).unwrap_err();
        assert!(error.contains("test.iso is not signed by the Test key"), "{error}");
        // A file that cannot be read proves nothing.
        assert!(verify_detached_stream(&TEST, "test.iso", || None::<&[u8]>, TEST_IMAGE_SIG, NOW).is_err());
        // Nor does a signature of the list say anything about the image.
        assert!(verify_detached_stream(&TEST, "test.iso", || Some(TEST_IMAGE), include_bytes!("fixtures/test-SHA256SUMS.gpg"), NOW).is_err());

        // Arch Linux signs its image this way. The real signature names the
        // key that is built in, and fits nothing but the image.
        let signatures = detached(ARCH_SIG).unwrap();
        assert_eq!(signatures.len(), 1);
        let named: Vec<String> = signatures[0].issuer_fingerprint().iter().map(|f| format!("{f:X}")).collect();
        assert_eq!(named, [ARCH.fingerprint]);
        assert!(strong(signatures[0].hash_alg()));
        let error = verify_detached_stream(&ARCH, "archlinux.iso", || Some(TEST_IMAGE), ARCH_SIG, NOW).unwrap_err();
        assert!(error.contains("archlinux.iso is not signed by the Arch Linux key"), "{error}");
        let names = parse_sums(ARCH_NAMES).unwrap();
        assert_eq!(pick(&names, "archlinux-", "-x86_64.iso").unwrap().file_name, "archlinux-2026.12.01-x86_64.iso");
    }

    #[test]
    fn folder_listings_only_give_plain_names() {
        let page = br#"<html><a href="?C=N;O=D">Name</a> <a href="../">Parent</a> <a href="/pub/linux/">Up</a>
            <a href="22/">22/</a> <a href="22.3/">22.3/</a> <a href="9/">9/</a> <a href="10/">10/</a> <a href="test/">test/</a>
            <a href="https://elsewhere.example/23/">23/</a> <a href="a/b/">nested</a> <a href="22.3/">again</a>
            <a href="Thing-45-1.4-x86_64-CHECKSUM">list</a> <a href="Thing-45-1.10-x86_64-CHECKSUM">list</a></html>"#;
        let names = listing(page);
        assert_eq!(names, ["22", "22.3", "9", "10", "test", "Thing-45-1.4-x86_64-CHECKSUM", "Thing-45-1.10-x86_64-CHECKSUM"]);
        assert_eq!(newest(&names, |_| true), Some("22.3"));
        assert_eq!(newest(&names, |name| name.len() < 3), Some("22"));
        assert_eq!(newest(&names, |name| name == "test"), None);
        assert_eq!(newest_named(&names, "Thing-", "-x86_64-CHECKSUM"), Some("Thing-45-1.10-x86_64-CHECKSUM"));
        assert_eq!(newest_named(&names, "Other-", "-CHECKSUM"), None);
        assert!(listing(b"").is_empty());
        assert!(listing(&[0xff, b'h', b'r', b'e', b'f', b'=', b'"']).is_empty());

        assert_eq!(version("26.04.1"), Some(vec![26, 4, 1]));
        assert_eq!(version("45-1.4"), Some(vec![45, 1, 4]));
        assert_eq!(version("edu-13.8.0"), None);
        assert_eq!(version("1..2"), None);
        assert_eq!(version(""), None);
    }

    #[test]
    fn a_single_changed_character_is_refused() {
        let mut tampered = UBUNTU_SUMS.to_vec();
        // Flip one digit of the first checksum.
        tampered[0] = if tampered[0] == b'0' { b'1' } else { b'0' };
        let error = verify_detached(&UBUNTU, &tampered, UBUNTU_SIG, NOW).unwrap_err();
        assert!(error.contains("not signed by the Ubuntu key"), "{error}");

        let mut longer = DEBIAN_SUMS.to_vec();
        longer.extend_from_slice(b"0000000000000000000000000000000000000000000000000000000000000000  evil.iso\n");
        assert!(verify_detached(&DEBIAN, &longer, DEBIAN_SIG, NOW).is_err());
    }

    #[test]
    fn a_signature_by_another_project_is_refused() {
        // A perfectly good Debian signature does not vouch for Ubuntu.
        assert!(verify_detached(&UBUNTU, DEBIAN_SUMS, DEBIAN_SIG, NOW).is_err());
        assert!(verify_detached(&KALI, UBUNTU_SUMS, UBUNTU_SIG, NOW).is_err());
        // Nor for another project's list.
        assert!(verify_detached(&DEBIAN, KALI_SUMS, DEBIAN_SIG, NOW).is_err());
    }

    #[test]
    fn garbage_instead_of_a_signature_is_refused() {
        assert!(verify_detached(&UBUNTU, UBUNTU_SUMS, b"", NOW).is_err());
        assert!(verify_detached(&UBUNTU, UBUNTU_SUMS, b"<html>Not found</html>", NOW).is_err());
        assert!(verify_detached(&UBUNTU, UBUNTU_SUMS, UBUNTU_SUMS, NOW).is_err());
        let mut cut = UBUNTU_SIG.to_vec();
        cut.truncate(400);
        assert!(verify_detached(&UBUNTU, UBUNTU_SUMS, &cut, NOW).is_err());
    }

    #[test]
    fn signatures_from_the_future_and_expired_keys_are_refused() {
        // A clock set before the signature was made.
        let early = 1_750_000_000;
        let error = verify_detached(&UBUNTU, UBUNTU_SUMS, UBUNTU_SIG, early).unwrap_err();
        assert!(error.contains("dated in the future"), "{error}");
        // The Kali key expires in April 2028.
        let late = 1_840_000_000;
        let error = verify_detached(&KALI, KALI_SUMS, KALI_SIG, late).unwrap_err();
        assert!(error.contains("expired on 2028-04-1"), "{error}");
    }

    #[test]
    fn the_built_in_keys_are_the_documented_ones() {
        for pinned in [&UBUNTU, &DEBIAN, &KALI, &MINT, &ARCH, &FEDORA_45, &FEDORA_46, &TEST] {
            let key = load(pinned, NOW).unwrap();
            assert_eq!(format!("{:X}", key.fingerprint()), pinned.fingerprint);
            assert_eq!(pinned.fingerprint.len(), 40);
            assert!(pinned.documented_at.starts_with("https://"));
        }
        assert_eq!(spaced("843938DF228D"), "8439 38DF 228D");
    }

    #[test]
    fn checksum_lists_are_parsed_strictly() {
        let ubuntu = parse_sums(UBUNTU_SUMS).unwrap();
        assert_eq!(ubuntu.len(), 6);
        assert_eq!(ubuntu[0].file_name, "ubuntu-26.04-desktop-amd64.iso");
        assert_eq!(
            hex(&ubuntu[0].sha256),
            "487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2"
        );
        let debian = parse_sums(DEBIAN_SUMS).unwrap();
        assert_eq!(debian[0].file_name, "debian-13.8.0-amd64-netinst.iso");

        assert!(parse_sums(b"not a checksum list").is_err());
        assert!(parse_sums(b"").is_err());
        assert!(parse_sums(b"abcd  short.iso\n").is_err());
        // Names that point somewhere else are never offered.
        let odd = b"487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2  ../../evil.iso\n\
                    487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2  sub/evil.iso\n\
                    487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2  C:\\evil.iso\n\
                    487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2  fine.iso\n";
        let names: Vec<_> = parse_sums(odd).unwrap().into_iter().map(|e| e.file_name).collect();
        assert_eq!(names, ["fine.iso"]);

        // The other way of writing a list, as Fedora does.
        let other = b"# fine.iso: 12 bytes\n\
                      SHA256 (fine.iso) = 487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2\n\
                      SHA256 (../evil.iso) = 487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2\n";
        let entries = parse_sums(other).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], parse_sums(odd).unwrap()[0]);
        assert!(parse_sums(b"SHA256 (fine.iso) = abcd\n").is_err());
        assert!(parse_sums(b"SHA256 (fine.iso) 487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2\n").is_err());
        assert!(parse_sums(b"SHA512 (fine.iso) = 487f87faaf547ea30e0aba4d5b53346292571256b25333a978db1692bcee9dd2\n").is_err());
    }

    #[test]
    fn the_newest_matching_image_is_picked() {
        let ubuntu = parse_sums(UBUNTU_SUMS).unwrap();
        let desktop = pick(&ubuntu, "ubuntu-", "-desktop-amd64.iso").unwrap();
        assert_eq!(desktop.file_name, "ubuntu-26.04.1-desktop-amd64.iso");
        let server = pick(&ubuntu, "ubuntu-", "-live-server-amd64.iso").unwrap();
        assert_eq!(server.file_name, "ubuntu-26.04.1-live-server-amd64.iso");

        let debian = parse_sums(DEBIAN_SUMS).unwrap();
        // Not the "edu" or "mac" variants.
        assert_eq!(
            pick(&debian, "debian-", "-amd64-netinst.iso").unwrap().file_name,
            "debian-13.8.0-amd64-netinst.iso"
        );
        let kali = parse_sums(KALI_SUMS).unwrap();
        assert_eq!(
            pick(&kali, "kali-linux-", "-installer-amd64.iso").unwrap().file_name,
            "kali-linux-2026.3-installer-amd64.iso"
        );
        assert!(pick(&kali, "kali-linux-", "-nothing.iso").is_none());
        // 10 is newer than 9, which plain text ordering gets wrong.
        let entries = [
            SumEntry { file_name: "x-9.2-a.iso".into(), sha256: [0; 32] },
            SumEntry { file_name: "x-10.0-a.iso".into(), sha256: [0; 32] },
        ];
        assert_eq!(pick(&entries, "x-", "-a.iso").unwrap().file_name, "x-10.0-a.iso");
    }
}
