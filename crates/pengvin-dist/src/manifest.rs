//! Signed BEP-44 release manifest format, strict Ed25519 verification, and key loading.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use ed25519_dalek::pkcs8::DecodePrivateKey;
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use mainline::MutableItem;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// PengVIn maintainer's pinned Ed25519 public key (same key as Radicle delegate
/// `z6MkkqggdCL9gzKmDcrEYVjT4NW5TbB8E6jmkrnW34sj9oih`).
pub const MAINTAINER_PUBLIC_KEY: [u8; 32] = [
    0x5e, 0xe4, 0xc2, 0x1a, 0x15, 0xb4, 0x96, 0x51, 0x44, 0xd4, 0xc7, 0x38, 0xa3, 0x50, 0x0c, 0xf8,
    0x78, 0xbb, 0x34, 0x6e, 0xd7, 0x16, 0xaa, 0xd6, 0xc6, 0x8b, 0xb6, 0xbe, 0x73, 0x34, 0x67, 0xca,
];

/// BEP-44 salt scoping the mutable DHT target for PengVIn releases.
pub const DHT_SALT: &[u8] = b"pengvin-release-v1";

/// Required ancestry floor for `main` commits on updates.
pub const STABLE_BASE: &str = "23376d0b1deb0dfa6a8473d3ac7fa60f442c3153";
/// Required ancestry floor for `main` commits during first-time installation.
pub const INSTALLER_STABLE_BASE: &str = "bd66bedcb0c35edd55cee7e90a3a0a9e207dce47";
/// Required ancestry floor for `unstable` (Nightly) commits.
pub const UNSTABLE_BASE: &str = "a0d914e0ac6ba6685e6edf4eb7a87b34dfa75f8b";

/// BEP-44 maximum encoded value length.
pub const MAX_BEP44_BYTES: usize = 1000;
/// Maximum accepted size for a full `base` Git bundle (512 MiB).
pub const MAX_BASE_BYTES: u64 = 512 << 20;
/// Maximum accepted size for a cumulative `delta` Git bundle (256 MiB).
pub const MAX_DELTA_BYTES: u64 = 256 << 20;
pub const LAUNCHER_IMAGE: &str = "PengVIn.AppImage";
pub const MAX_INSTALLER_BYTES: u64 = 128 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Main,
    Unstable,
}

impl Channel {
    pub fn branch_name(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Unstable => "unstable",
        }
    }
}

/// Cryptographically pinned reference to a single Git bundle torrent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleRef {
    /// 40-char lowercase hex BitTorrent v1 infohash.
    pub ih: String,
    /// 64-char lowercase hex SHA-256 digest of the `.bundle` file.
    pub sha256: String,
    /// Exact byte length of the `.bundle` file.
    pub bytes: u64,
    /// Safe single-component filename ending in `.bundle`.
    pub name: String,
}

impl BundleRef {
    pub fn validate(&self, max_bytes: u64) -> Result<()> {
        ensure!(is_lower_hex(&self.ih, 40), "invalid bundle infohash");
        ensure!(is_lower_hex(&self.sha256, 64), "invalid bundle sha256");
        ensure!(
            self.bytes > 0 && self.bytes <= max_bytes,
            "bundle size {} out of allowed range (1..={max_bytes})",
            self.bytes
        );
        Ok(())
    }

    pub fn magnet(&self) -> String {
        format!("magnet:?xt=urn:btih:{}&dn={}", self.ih, self.name)
    }
}

/// Compact release manifest stored inside a BEP-44 mutable DHT item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    /// Schema version (must be 1).
    pub v: u32,
    /// 40-char lowercase hex commit SHA-1 of the `main` (Stable) release.
    pub m: String,
    /// Optional 40-char lowercase hex commit SHA-1 of the `unstable` (Nightly) release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub u: Option<String>,
    /// Full base Git bundle (needed only for fresh installs or when local history lacks the base).
    pub b: BundleRef,
    /// Cumulative delta Git bundle from the base to `m` / `u` (omitted when `b` already has them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d: Option<BundleRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub i: Option<BundleRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torrent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<[String; 2]>,
}

impl ReleaseManifest {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.v == 1,
            "unsupported release manifest version {}",
            self.v
        );
        ensure!(is_lower_hex(&self.m, 40), "invalid main commit id");
        if let Some(u) = &self.u {
            ensure!(is_lower_hex(u, 40), "invalid unstable commit id");
        }
        ensure!(is_safe_bundle_name(&self.b.name), "invalid base filename");
        self.b.validate(MAX_BASE_BYTES).context("base bundle")?;
        if let Some(d) = &self.d {
            ensure!(
                is_safe_bundle_name(&d.name) && d.name != self.b.name,
                "invalid update filename"
            );
            d.validate(MAX_DELTA_BYTES).context("delta bundle")?;
        }
        if let Some(i) = &self.i {
            ensure!(i.name == LAUNCHER_IMAGE, "invalid launcher filename");
            i.validate(MAX_INSTALLER_BYTES).context("installer")?;
        }
        Ok(())
    }

    pub fn files(&self) -> impl Iterator<Item = &BundleRef> {
        std::iter::once(&self.b).chain(&self.d).chain(&self.i)
    }

    pub fn commit_for(&self, channel: Channel) -> Option<&str> {
        match channel {
            Channel::Main => Some(&self.m),
            Channel::Unstable => self.u.as_deref(),
        }
    }

    pub fn inline_torrent(&self, file: &BundleRef) -> Option<Vec<u8>> {
        if self.d.as_ref().unwrap_or(&self.b) != file {
            return None;
        }
        base64::engine::general_purpose::STANDARD
            .decode(self.torrent.as_ref()?)
            .ok()
    }

    pub fn to_compact_bytes(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).context("serializing release manifest")?;
        ensure!(
            bytes.len() <= MAX_BEP44_BYTES,
            "release manifest is {} bytes, exceeding BEP-44 limit ({MAX_BEP44_BYTES})",
            bytes.len()
        );
        Ok(bytes)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_BEP44_BYTES,
            "release manifest exceeds BEP-44 size limit"
        );
        let manifest: Self =
            serde_json::from_slice(bytes).context("parsing release manifest JSON")?;
        manifest.validate()?;
        Ok(manifest)
    }
}

/// Raw signed BEP-44 mutable DHT item persisted locally so clients can verify offline,
/// enforce monotonic `seq` anti-downgrade, and republish to Mainline DHT without the private key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedRecord {
    pub key: [u8; 32],
    pub salt: Vec<u8>,
    pub seq: i64,
    pub sig: [u8; 64],
    pub value: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct StoredRecordJson {
    key: String,
    salt: String,
    seq: i64,
    sig: String,
    value: String,
}

impl SignedRecord {
    pub fn sign(signing_key: &SigningKey, seq: i64, manifest: &ReleaseManifest) -> Result<Self> {
        ensure!(seq > 0, "release seq must be positive");
        let value = manifest.to_compact_bytes()?;
        let item = MutableItem::new(signing_key.clone(), &value, seq, Some(DHT_SALT));
        Ok(Self::from_mutable_item(&item))
    }

    pub fn from_mutable_item(item: &MutableItem) -> Self {
        Self {
            key: *item.key(),
            salt: item.salt().unwrap_or_default().to_vec(),
            seq: item.seq(),
            sig: *item.signature(),
            value: item.value().to_vec(),
        }
    }

    pub fn to_mutable_item(&self) -> MutableItem {
        let salt = (!self.salt.is_empty()).then_some(self.salt.as_slice());
        MutableItem::new_signed_unchecked(self.key, self.sig, &self.value, self.seq, salt)
    }

    /// Verifies the Ed25519 signature strictly against `expected_key` over the canonical BEP-44
    /// signable buffer and parses the embedded `ReleaseManifest`.
    pub fn verify(&self, expected_key: &[u8; 32]) -> Result<ReleaseManifest> {
        ensure!(
            self.key == *expected_key,
            "signed record public key does not match maintainer key"
        );
        ensure!(self.salt == DHT_SALT, "signed record salt mismatch");
        ensure!(self.seq > 0, "signed record seq must be positive");
        ensure!(
            self.value.len() <= MAX_BEP44_BYTES,
            "signed record payload exceeds BEP-44 limit"
        );
        let signable = encode_bep44_signable(self.seq, &self.value, Some(&self.salt));
        let vk = VerifyingKey::from_bytes(&self.key).context("invalid Ed25519 public key")?;
        let sig = Signature::from_bytes(&self.sig);
        vk.verify_strict(&signable, &sig)
            .context("invalid Ed25519 signature on BEP-44 release record")?;
        ReleaseManifest::from_bytes(&self.value)
    }

    pub fn compare(&self, other: &Self) -> Result<std::cmp::Ordering> {
        ensure!(
            self.seq != other.seq || self.value == other.value,
            "conflicting release payload for seq {}",
            self.seq
        );
        Ok(self.seq.cmp(&other.seq))
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let stored = StoredRecordJson {
            key: hex_encode(&self.key),
            salt: String::from_utf8(self.salt.clone()).context("non-utf8 salt")?,
            seq: self.seq,
            sig: hex_encode(&self.sig),
            value: String::from_utf8(self.value.clone()).context("non-utf8 manifest value")?,
        };
        Ok(serde_json::to_vec_pretty(&stored)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        let parent = path.parent().context("missing release directory")?;
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&self.encode()?)?;
        tmp.write_all(b"\n")?;
        tmp.persist(path)?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text =
            fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::decode(text.as_bytes()).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let stored: StoredRecordJson = serde_json::from_slice(bytes)?;
        let key: [u8; 32] = hex_decode_exact(&stored.key).context("decoding key hex")?;
        let sig: [u8; 64] = hex_decode_exact(&stored.sig).context("decoding sig hex")?;
        Ok(Self {
            key,
            salt: stored.salt.into_bytes(),
            seq: stored.seq,
            sig,
            value: stored.value.into_bytes(),
        })
    }
}

/// Canonical BEP-44 signable byte string: `4:salt<len>:<salt>3:seqi<seq>e1:v<len>:<value>`.
pub fn encode_bep44_signable(seq: i64, value: &[u8], salt: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + value.len());
    if let Some(salt) = salt
        && !salt.is_empty()
    {
        out.extend_from_slice(format!("4:salt{}:", salt.len()).as_bytes());
        out.extend_from_slice(salt);
    }
    out.extend_from_slice(format!("3:seqi{seq}e1:v{}:", value.len()).as_bytes());
    out.extend_from_slice(value);
    out
}

pub fn sha256_file(path: &Path) -> Result<(String, u64)> {
    let mut file = fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)
            .with_context(|| format!("reading {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex_encode(&hasher.finalize()), total))
}

/// Loads an Ed25519 signing key from a PKCS#8 PEM file, an unencrypted OpenSSH key file
/// (such as Radicle's Ed25519 key), or a raw 32-byte seed file.
pub fn load_signing_key(path: &Path) -> Result<SigningKey> {
    let bytes =
        fs::read(path).with_context(|| format!("reading signing key {}", path.display()))?;
    if bytes.len() == 32 {
        let seed: [u8; 32] = bytes.try_into().expect("checked length 32");
        return Ok(SigningKey::from_bytes(&seed));
    }
    let text =
        std::str::from_utf8(&bytes).context("signing key must be PEM, OpenSSH, or 32-byte seed")?;
    if let Ok(key) = SigningKey::from_pkcs8_pem(text) {
        return Ok(key);
    }
    if let Some(b64) = extract_pem_body(text, "OPENSSH PRIVATE KEY") {
        return parse_openssh_ed25519(&b64);
    }
    bail!("unrecognized signing key format in {}", path.display())
}

fn extract_pem_body(pem: &str, expected_label: &str) -> Option<String> {
    let mut b64 = String::new();
    let mut inside = false;
    for line in pem.lines() {
        let line = line.trim();
        if !inside {
            if let Some(label) = line
                .strip_prefix("-----BEGIN ")
                .and_then(|s| s.strip_suffix("-----"))
                && label == expected_label
            {
                inside = true;
            }
            continue;
        }
        if let Some(label) = line
            .strip_prefix("-----END ")
            .and_then(|s| s.strip_suffix("-----"))
            && label == expected_label
        {
            return Some(b64);
        }
        b64.push_str(line);
    }
    None
}

fn parse_openssh_ed25519(b64: &str) -> Result<SigningKey> {
    let blob = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .context("decoding OpenSSH base64 key")?;
    let rest = blob
        .strip_prefix(b"openssh-key-v1\0")
        .context("missing openssh-key-v1 header")?;
    let (cipher, rest) = read_ssh_bytes(rest)?;
    let (kdf, rest) = read_ssh_bytes(rest)?;
    let (_kdf_opts, rest) = read_ssh_bytes(rest)?;
    if cipher != b"none" || kdf != b"none" {
        bail!("OpenSSH key is encrypted; export an unlocked PKCS#8 or OpenSSH Ed25519 key first");
    }
    let (num_keys, rest) = read_ssh_u32(rest)?;
    ensure!(
        num_keys == 1,
        "expected 1 key in OpenSSH key file, found {num_keys}"
    );
    let (_pubkey_blob, rest) = read_ssh_bytes(rest)?;
    let (priv_section, _rest) = read_ssh_bytes(rest)?;

    let (check1, r) = read_ssh_u32(priv_section)?;
    let (check2, r) = read_ssh_u32(r)?;
    ensure!(check1 == check2, "OpenSSH private key checkint mismatch");
    let (key_type, r) = read_ssh_bytes(r)?;
    ensure!(key_type == b"ssh-ed25519", "OpenSSH key is not ssh-ed25519");
    let (pub_bytes, r) = read_ssh_bytes(r)?;
    let (priv_bytes, _r) = read_ssh_bytes(r)?;
    ensure!(
        pub_bytes.len() == 32 && priv_bytes.len() == 64,
        "unexpected ssh-ed25519 key lengths"
    );
    ensure!(
        &priv_bytes[32..64] == pub_bytes,
        "OpenSSH Ed25519 public/private key mismatch"
    );
    let seed: [u8; 32] = priv_bytes[..32].try_into().expect("checked 32 bytes");
    Ok(SigningKey::from_bytes(&seed))
}

fn read_ssh_u32(data: &[u8]) -> Result<(u32, &[u8])> {
    let (head, rest) = data.split_at_checked(4).context("truncated OpenSSH key")?;
    Ok((u32::from_be_bytes(head.try_into().expect("4 bytes")), rest))
}

fn read_ssh_bytes(data: &[u8]) -> Result<(&[u8], &[u8])> {
    let (len, rest) = read_ssh_u32(data)?;
    rest.split_at_checked(len as usize)
        .context("truncated OpenSSH key field")
}

pub fn is_lower_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_safe_bundle_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.ends_with(".bundle")
        && !name.starts_with(['.', '-'])
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode_exact<const N: usize>(hex: &str) -> Result<[u8; N]> {
    ensure!(
        hex.len() == N * 2,
        "expected {} hex chars, got {}",
        N * 2,
        hex.len()
    );
    let mut out = [0u8; N];
    let bytes = hex.as_bytes();
    let (chunks, remainder) = bytes.as_chunks::<2>();
    debug_assert!(remainder.is_empty());
    for (slot, pair) in out.iter_mut().zip(chunks) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => bail!("invalid hex byte"),
    }
}
