//! A small crate to verify [Minisign](https://jedisct1.github.io/minisign/) signatures.
//!
//! This library provides zero-dependency verification of Minisign signatures. Minisign is a
//! dead simple tool to sign files and verify signatures, developed by Frank Denis
//! (author of libsodium).
//!
//! ## Features
//!
//! * Verify post-quantum SLH-DSA-SHA2-128s signatures (Minisign 2)
//! * Verify Ed25519 signatures for both standard and pre-hashed modes
//! * Streaming verification for large files
//! * No external dependencies
//! * Simple, auditable code
//!
//! ## Basic Usage
//!
//! ```rust
//! use minisign_verify::{PublicKey, Signature};
//!
//! // Create a public key from a base64 string
//! let public_key =
//!     PublicKey::from_base64("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3")
//!         .expect("Unable to decode the public key");
//!
//! // Create a signature from a string
//! let signature = Signature::decode(
//!     "untrusted comment: signature from minisign secret key
//! RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/\
//!      z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
//! trusted comment: timestamp:1633700835\tfile:test\tprehashed
//! wLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==",
//! )
//! .expect("Unable to decode the signature");
//!
//! // Verify the signature
//! let bin = b"test";
//! public_key
//!     .verify(&bin[..], &signature, false)
//!     .expect("Signature didn't verify");
//! ```
//!
//! ## Loading from Files
//!
//! ```rust,no_run
//! use minisign_verify::{PublicKey, Signature};
//! use std::path::Path;
//!
//! // Load a public key from a file
//! let public_key = PublicKey::from_file(Path::new("minisign.pub"))
//!     .expect("Unable to load the public key");
//!
//! // Load a signature from a file
//! let signature = Signature::from_file(Path::new("file.sig"))
//!     .expect("Unable to load the signature");
//!
//! // Load the file content to verify
//! let content = std::fs::read("file").expect("Unable to read the file");
//!
//! // Verify the signature
//! public_key
//!     .verify(&content, &signature, false)
//!     .expect("Signature didn't verify");
//! ```
//!
//! ## Streaming Verification
//!
//! For large files, you can use streaming verification to avoid loading
//! the entire file into memory at once:
//!
//! ```rust,no_run
//! use minisign_verify::{PublicKey, Signature};
//! use std::fs::File;
//! use std::io::{self, Read};
//! use std::path::Path;
//!
//! // Load a public key and signature
//! let public_key = PublicKey::from_file(Path::new("minisign.pub"))
//!     .expect("Unable to load the public key");
//!
//! let signature = Signature::from_file(Path::new("large_file.sig"))
//!     .expect("Unable to load the signature");
//!
//! // Create a stream verifier
//! let mut verifier = public_key.verify_stream(&signature)
//!     .expect("Unable to create stream verifier");
//!
//! // Process the file in chunks
//! let mut file = File::open("large_file").expect("Unable to open file");
//! let mut buffer = [0u8; 8192]; // 8KB buffer
//!
//! loop {
//!     let bytes_read = file.read(&mut buffer).expect("Error reading file");
//!     if bytes_read == 0 {
//!         break; // End of file
//!     }
//!
//!     verifier.update(&buffer[..bytes_read]);
//! }
//!
//! // Verify the signature
//! verifier.finalize().expect("Signature verification failed");
//! ```
//!
//! Note that streaming verification works with SLH-DSA and pre-hashed Ed25519 signatures, but not with legacy Ed25519 signatures.
//!
//! If the signature comes after the data, hash the data as you receive it, then check the signature at the end:
//!
//! ```rust,no_run
//! # use minisign_verify::{Error, PublicKey, Signature};
//! # fn receive(public_key: PublicKey, chunks: Vec<Vec<u8>>, signature: &str) -> Result<(), Error> {
//! let mut prehasher = public_key.prehasher();
//! for chunk in chunks {
//!     prehasher.update(&chunk);
//! }
//! let signature = Signature::decode(signature)?;
//! public_key.verify_prehashed(prehasher, &signature)?;
//! # Ok(())
//! # }
//! ```
//!
//! Don't trust the data until `verify_prehashed()` succeeds.

mod base64;
mod crypto;

use std::path::Path;
use std::{fmt, fs, io};

use base64::{Base64, Decoder};

use crate::crypto::blake2b::{Blake2b, BLAKE2B_OUTBYTES};
use crate::crypto::ed25519;
use crate::crypto::{sha256, slh_dsa};

const SIGALG: [u8; 2] = *b"Ed";
const SIGALG_PREHASHED: [u8; 2] = *b"ED";
const SIGALG_SLHDSA: [u8; 2] = *b"SL";
const SLHDSA_CTX: &[u8] = b"minisign";

#[derive(Debug)]
pub enum Error {
    /// The provided string couldn't be decoded properly
    InvalidEncoding,
    /// The signature verification failed
    InvalidSignature,
    /// An I/O error occurred
    IoError(io::Error),
    /// The algorithm doesn't match what was expected
    UnexpectedAlgorithm,
    /// The key ID from the signature doesn't match the public key
    UnexpectedKeyId,
    /// The specified algorithm is not supported by this implementation
    UnsupportedAlgorithm,
    /// Legacy mode is not supported in streaming verification
    UnsupportedLegacyMode,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidEncoding => write!(f, "Invalid encoding in minisign data"),
            Error::InvalidSignature => write!(f, "The signature verification failed"),
            Error::IoError(e) => write!(f, "I/O error: {}", e),
            Error::UnexpectedAlgorithm => write!(f, "Unexpected signature algorithm"),
            Error::UnexpectedKeyId => write!(
                f,
                "The signature was created with a different key than the one provided"
            ),
            Error::UnsupportedAlgorithm => write!(
                f,
                "This signature algorithm is not supported by this implementation"
            ),
            Error::UnsupportedLegacyMode => {
                write!(f, "StreamVerifier only supports non-legacy mode signatures")
            }
        }
    }
}

impl std::error::Error for Error {
    // Note: description() is deprecated in favor of Display implementation

    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::IoError(e) => Some(e),
            _ => None,
        }
    }
}

impl From<base64::Error> for Error {
    fn from(_e: base64::Error) -> Error {
        // We could consider adding a dedicated Base64Error variant that includes the original error
        // in the future, but for now we'll just use InvalidEncoding
        Error::InvalidEncoding
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::IoError(e)
    }
}

/// A Minisign public key
///
/// This struct represents a Minisign public key, which can be used to verify
/// signatures. A public key can be created from a base64 string, read from a file,
/// or parsed from a string in minisign.pub format.
///
/// The public key contains an SLH-DSA-SHA2-128s or Ed25519 key, a key ID for signature matching, and optionally an untrusted comment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublicKey {
    untrusted_comment: Option<String>,
    signature_algorithm: [u8; 2],
    key_id: [u8; 8],
    key: [u8; 32],
}

/// A StreamVerifier to verify a signature against a data stream
///
/// This mode of operation allows for verification of large files by processing them
/// in chunks, without having to load the entire file into memory.
///
/// Note that this mode only works with SLH-DSA and pre-hashed Ed25519 signatures, not legacy ones.
#[derive(Clone)]
pub struct StreamVerifier<'a> {
    public_key: &'a PublicKey,
    signature: &'a Signature,
    hasher: Prehasher,
}

/// Hashes data whose signature comes later
///
/// See [`PublicKey::prehasher`] and [`PublicKey::verify_prehashed`].
#[derive(Clone)]
pub struct Prehasher(StreamHasher);

#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
enum StreamHasher {
    Blake2b(Blake2b),
    Sha256(sha256::Hash),
}

/// A Minisign signature
///
/// This struct represents a Minisign signature, which contains:
/// - An untrusted comment (usually identifies the key that created the signature)
/// - The signature itself
/// - A trusted comment (usually contains timestamp and filename)
///
/// SLH-DSA signatures (Minisign 2) cover the SHA-256 hash of the file and the trusted comment.
///
/// Ed25519 signatures cover the file or its BLAKE2b hash, and come with a global signature for the trusted comment.
/// Hashing the file first (pre-hashed mode) is the default for Ed25519 in newer versions of Minisign.
#[derive(Clone)]
pub struct Signature {
    untrusted_comment: String,
    key_id: [u8; 8],
    trusted_comment: String,
    data: SignatureData,
}

#[derive(Clone)]
enum SignatureData {
    Ed25519 {
        signature: [u8; 64],
        global_signature: [u8; 64],
        is_prehashed: bool,
    },
    SlhDsa(Box<[u8; slh_dsa::SIGNATURE_BYTES]>),
}

impl Signature {
    /// Create a Minisign signature from a string
    pub fn decode(lines_str: &str) -> Result<Self, Error> {
        let mut lines = lines_str.lines();
        let untrusted_comment = lines.next().ok_or(Error::InvalidEncoding)?.to_string();
        let mut bin1 = [0u8; 10 + slh_dsa::SIGNATURE_BYTES];
        let bin1 = Base64::decode(&mut bin1, lines.next().ok_or(Error::InvalidEncoding)?)?;
        if bin1.len() < 10 {
            return Err(Error::InvalidEncoding);
        }
        let mut signature_algorithm = [0u8; 2];
        signature_algorithm.copy_from_slice(&bin1[0..2]);
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&bin1[2..10]);
        let sig = &bin1[10..];
        match signature_algorithm {
            SIGALG | SIGALG_PREHASHED if sig.len() == 64 => {}
            SIGALG_SLHDSA if sig.len() == slh_dsa::SIGNATURE_BYTES => {}
            SIGALG | SIGALG_PREHASHED | SIGALG_SLHDSA => return Err(Error::InvalidEncoding),
            _ => return Err(Error::UnsupportedAlgorithm),
        };
        let trusted_comment = lines.next().ok_or(Error::InvalidEncoding)?.to_string();
        if !trusted_comment.starts_with("trusted comment: ") {
            return Err(Error::InvalidEncoding);
        }
        let data = if signature_algorithm == SIGALG_SLHDSA {
            let mut signature = Box::new([0u8; slh_dsa::SIGNATURE_BYTES]);
            signature.copy_from_slice(sig);
            SignatureData::SlhDsa(signature)
        } else {
            let bin2 = Base64::decode_to_vec(lines.next().ok_or(Error::InvalidEncoding)?)?;
            if bin2.len() != 64 {
                return Err(Error::InvalidEncoding);
            }
            let mut signature = [0u8; 64];
            signature.copy_from_slice(sig);
            let mut global_signature = [0u8; 64];
            global_signature.copy_from_slice(&bin2);
            SignatureData::Ed25519 {
                signature,
                global_signature,
                is_prehashed: signature_algorithm == SIGALG_PREHASHED,
            }
        };
        Ok(Signature {
            untrusted_comment,
            key_id,
            trusted_comment,
            data,
        })
    }

    /// Load a Minisign signature from a file, such as a `.minisig` or `.minisig2` file
    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self, Error> {
        let bin = fs::read_to_string(path)?;
        Signature::decode(&bin)
    }

    /// Return the trusted comment of the signature
    pub fn trusted_comment(&self) -> &str {
        &self.trusted_comment[17..]
    }

    /// Return the untrusted comment of the signature
    pub fn untrusted_comment(&self) -> &str {
        &self.untrusted_comment
    }
}

impl PublicKey {
    /// Create a Minisign public key from a base64 string
    pub fn from_base64(public_key_b64: &str) -> Result<Self, Error> {
        let bin = Base64::decode_to_vec(public_key_b64)?;
        if bin.len() != 42 {
            return Err(Error::InvalidEncoding);
        }
        let mut signature_algorithm = [0u8; 2];
        signature_algorithm.copy_from_slice(&bin[0..2]);
        match signature_algorithm {
            SIGALG | SIGALG_PREHASHED | SIGALG_SLHDSA => {}
            _ => return Err(Error::UnsupportedAlgorithm),
        };
        let mut key_id = [0u8; 8];
        key_id.copy_from_slice(&bin[2..10]);
        let mut key = [0u8; 32];
        key.copy_from_slice(&bin[10..42]);
        Ok(PublicKey {
            untrusted_comment: None,
            signature_algorithm,
            key_id,
            key,
        })
    }

    /// Create a Minisign public key from a string, as in the `minisign.pub`
    /// file
    pub fn decode(lines_str: &str) -> Result<Self, Error> {
        let mut lines = lines_str.lines();
        let untrusted_comment = lines.next().ok_or(Error::InvalidEncoding)?;
        let public_key_b64 = lines.next().ok_or(Error::InvalidEncoding)?;
        let mut public_key = PublicKey::from_base64(public_key_b64)?;
        public_key.untrusted_comment = Some(untrusted_comment.to_string());
        Ok(public_key)
    }

    /// Load a Minisign key from a file (such as the `minisign.pub` file)
    pub fn from_file<P: AsRef<Path>>(path: P) -> Result<Self, Error> {
        let bin = fs::read_to_string(path)?;
        PublicKey::decode(&bin)
    }

    /// Return the untrusted comment, if there is one
    pub fn untrusted_comment(&self) -> Option<&str> {
        self.untrusted_comment.as_deref()
    }

    fn verify_ed25519(
        &self,
        bin: &[u8],
        signature: &[u8; 64],
        global_signature: &[u8; 64],
        trusted_comment: &str,
    ) -> Result<(), Error> {
        if !ed25519::verify(bin, &self.key, signature) {
            return Err(Error::InvalidSignature);
        }
        let global = [&signature[..], trusted_comment.as_bytes()].concat();
        if !ed25519::verify(&global, &self.key, global_signature) {
            return Err(Error::InvalidSignature);
        }
        Ok(())
    }

    fn verify_slh_dsa(
        &self,
        digest: &[u8; 32],
        trusted_comment: &str,
        sig: &[u8; slh_dsa::SIGNATURE_BYTES],
    ) -> Result<(), Error> {
        let msg = [&digest[..], trusted_comment.as_bytes()].concat();
        if !slh_dsa::verify(&self.key, &msg, SLHDSA_CTX, sig) {
            return Err(Error::InvalidSignature);
        }
        Ok(())
    }

    /// Verify that `signature` is a valid signature for `bin` using this public key.
    ///
    /// `allow_legacy` should only be set to `true` to accept legacy (not pre-hashed) Ed25519 signatures made by older versions of Minisign.
    /// It has no effect on SLH-DSA and pre-hashed Ed25519 signatures.
    pub fn verify(
        &self,
        bin: &[u8],
        signature: &Signature,
        allow_legacy: bool,
    ) -> Result<(), Error> {
        if (self.signature_algorithm == SIGALG_SLHDSA)
            != matches!(signature.data, SignatureData::SlhDsa(_))
        {
            return Err(Error::UnexpectedAlgorithm);
        }
        if self.key_id != signature.key_id {
            return Err(Error::UnexpectedKeyId);
        }
        match &signature.data {
            SignatureData::SlhDsa(sig) => {
                let digest = sha256::Hash::new().chain_update(bin).finalize();
                self.verify_slh_dsa(&digest, signature.trusted_comment(), sig)
            }
            SignatureData::Ed25519 {
                signature: sig,
                global_signature,
                is_prehashed,
            } => {
                let mut h;
                let bin = if *is_prehashed {
                    h = vec![0u8; BLAKE2B_OUTBYTES];
                    Blake2b::blake2b(&mut h, bin);
                    &h
                } else if !allow_legacy {
                    return Err(Error::UnexpectedAlgorithm);
                } else {
                    bin
                };
                self.verify_ed25519(bin, sig, global_signature, signature.trusted_comment())
            }
        }
    }

    /// Sets up a stream verifier that can be use iteratively.
    pub fn verify_stream<'a>(
        &'a self,
        signature: &'a Signature,
    ) -> Result<StreamVerifier<'a>, Error> {
        if (self.signature_algorithm == SIGALG_SLHDSA)
            != matches!(signature.data, SignatureData::SlhDsa(_))
        {
            return Err(Error::UnexpectedAlgorithm);
        }
        if self.key_id != signature.key_id {
            return Err(Error::UnexpectedKeyId);
        }
        let hasher = match signature.data {
            SignatureData::SlhDsa(_) => StreamHasher::Sha256(sha256::Hash::new()),
            SignatureData::Ed25519 {
                is_prehashed: true, ..
            } => StreamHasher::Blake2b(Blake2b::new(BLAKE2B_OUTBYTES)),
            SignatureData::Ed25519 {
                is_prehashed: false,
                ..
            } => return Err(Error::UnsupportedLegacyMode),
        };
        Ok(StreamVerifier {
            public_key: self,
            signature,
            hasher: Prehasher(hasher),
        })
    }

    /// Start hashing data when you don't have its signature yet.
    pub fn prehasher(&self) -> Prehasher {
        Prehasher(match self.signature_algorithm {
            SIGALG_SLHDSA => StreamHasher::Sha256(sha256::Hash::new()),
            _ => StreamHasher::Blake2b(Blake2b::new(BLAKE2B_OUTBYTES)),
        })
    }

    /// Check the signature of the data you gave to `prehasher`.
    ///
    /// Legacy Ed25519 signatures are not supported.
    pub fn verify_prehashed(
        &self,
        prehasher: Prehasher,
        signature: &Signature,
    ) -> Result<(), Error> {
        let mut verifier = self.verify_stream(signature)?;
        verifier.hasher = prehasher;
        verifier.finalize()
    }
}

impl Prehasher {
    /// Add the next chunk of data
    pub fn update(&mut self, buf: &[u8]) {
        match &mut self.0 {
            StreamHasher::Blake2b(hasher) => hasher.update(buf),
            StreamHasher::Sha256(hasher) => hasher.update(buf),
        }
    }
}

impl StreamVerifier<'_> {
    /// Update the verifier with a chunk of data
    ///
    /// This method can be called multiple times with different chunks of the file
    /// to be verified. The chunks will be hashed incrementally.
    pub fn update(&mut self, buf: &[u8]) {
        self.hasher.update(buf)
    }

    /// Finalize the verification process
    ///
    /// This method must be called after all data has been processed with `update()`.
    /// It computes the final hash and verifies the signature.
    ///
    /// Returns `Ok(())` if the signature is valid, or an error otherwise.
    pub fn finalize(&mut self) -> Result<(), Error> {
        let trusted_comment = self.signature.trusted_comment();
        match (&mut self.hasher.0, &self.signature.data) {
            (StreamHasher::Sha256(hasher), SignatureData::SlhDsa(sig)) => self
                .public_key
                .verify_slh_dsa(&hasher.finalize(), trusted_comment, sig),
            (
                StreamHasher::Blake2b(hasher),
                SignatureData::Ed25519 {
                    signature,
                    global_signature,
                    ..
                },
            ) => {
                let mut bin = [0u8; BLAKE2B_OUTBYTES];
                hasher.finalize(&mut bin);
                self.public_key
                    .verify_ed25519(&bin, signature, global_signature, trusted_comment)
            }
            _ => Err(Error::UnexpectedAlgorithm),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verify() {
        let public_key =
            PublicKey::from_base64("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3")
                .expect("Unable to decode the public key");
        assert_eq!(public_key.untrusted_comment(), None);
        let signature = Signature::decode(
            "untrusted comment: signature from minisign secret key
RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=
trusted comment: timestamp:1555779966\tfile:test
QtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==",
        )
        .expect("Unable to decode the signature");
        assert_eq!(
            signature.untrusted_comment(),
            "untrusted comment: signature from minisign secret key"
        );
        assert_eq!(
            signature.trusted_comment(),
            "timestamp:1555779966\tfile:test"
        );
        let bin = b"test";
        public_key
            .verify(&bin[..], &signature, true)
            .expect("Signature didn't verify");
        let bin = b"Test";
        match public_key.verify(&bin[..], &signature, true) {
            Err(Error::InvalidSignature) => {}
            _ => panic!("Invalid signature verified"),
        };

        let public_key2 = PublicKey::decode(
            "untrusted comment: minisign public key E7620F1842B4E81F
RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
        )
        .expect("Unable to decode the public key");
        assert_eq!(
            public_key2.untrusted_comment(),
            Some("untrusted comment: minisign public key E7620F1842B4E81F")
        );
        match public_key2.verify(&bin[..], &signature, true) {
            Err(Error::InvalidSignature) => {}
            _ => panic!("Invalid signature verified"),
        };
    }

    #[test]
    fn verify_prehashed() {
        let public_key =
            PublicKey::from_base64("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3")
                .expect("Unable to decode the public key");
        assert_eq!(public_key.untrusted_comment(), None);
        let signature = Signature::decode(
            "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/\
             z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1556193335\tfile:test
y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==",
        )
        .expect("Unable to decode the signature");
        assert_eq!(
            signature.untrusted_comment(),
            "untrusted comment: signature from minisign secret key"
        );
        assert_eq!(
            signature.trusted_comment(),
            "timestamp:1556193335\tfile:test"
        );
        let bin = b"test";
        public_key
            .verify(&bin[..], &signature, false)
            .expect("Signature didn't verify");
    }

    #[test]
    fn verify_stream() {
        let public_key =
            PublicKey::from_base64("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3")
                .expect("Unable to decode the public key");
        assert_eq!(public_key.untrusted_comment(), None);
        let signature = Signature::decode(
            "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/\
             z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1556193335\tfile:test
y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==",
        )
        .expect("Unable to decode the signature");
        assert_eq!(
            signature.untrusted_comment(),
            "untrusted comment: signature from minisign secret key"
        );
        assert_eq!(
            signature.trusted_comment(),
            "timestamp:1556193335\tfile:test"
        );
        let mut stream_verifier = public_key
            .verify_stream(&signature)
            .expect("Can't extract StreamerVerifier");

        let bin: &[u8] = b"te";
        stream_verifier.update(bin);

        let bin: &[u8] = b"st";
        stream_verifier.update(bin);

        stream_verifier.finalize().expect("Signature didn't verify");
    }

    const SLHDSA_PK: &str = "U0wBI0VniavN7yAhIiMkJSYnKCkqKywtLi+ZDOYph5KxKIRqjko6aJVM";
    const SLHDSA_SIG: &str = include_str!("testvectors/slh-dsa-sha2-128s.minisig");
    const ED25519_PK: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const ED25519_LEGACY_SIG: &str = "untrusted comment: signature from minisign secret key
RWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=
trusted comment: timestamp:1555779966\tfile:test
QtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";
    const ED25519_PREHASHED_SIG: &str = "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1556193335\tfile:test
y/rUw2y8/hOUYjZU71eHp/Wo1KZ40fGy2VJEDl34XMJM+TX48Ss/17u3IvIfbVR1FkZZSNCisQbuQY+bHwhEBg==";

    fn b64(bin: &[u8]) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bin.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |acc, (i, &b)| acc | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    #[test]
    fn verify_slh_dsa() {
        let public_key = PublicKey::decode(&format!(
            "untrusted comment: minisign public key EFCDAB8967452301\n{}\n",
            SLHDSA_PK
        ))
        .expect("Unable to decode the public key");
        assert_eq!(
            public_key.untrusted_comment(),
            Some("untrusted comment: minisign public key EFCDAB8967452301")
        );
        let signature = Signature::decode(SLHDSA_SIG).expect("Unable to decode the signature");
        assert_eq!(
            signature.untrusted_comment(),
            "untrusted comment: signature from minizign secret key"
        );
        assert_eq!(
            signature.trusted_comment(),
            "timestamp:1770197043\tfile:test\thashed"
        );
        for allow_legacy in [false, true] {
            public_key
                .verify(b"test", &signature, allow_legacy)
                .expect("Signature didn't verify");
        }
        assert!(matches!(
            public_key.verify(b"Test", &signature, false),
            Err(Error::InvalidSignature)
        ));

        let modified = Signature::decode(&SLHDSA_SIG.replace("file:test", "file:Test"))
            .expect("Unable to decode the signature");
        assert!(matches!(
            public_key.verify(b"test", &modified, false),
            Err(Error::InvalidSignature)
        ));

        let other_key = PublicKey {
            key_id: [0; 8],
            ..public_key
        };
        assert!(matches!(
            other_key.verify(b"test", &signature, false),
            Err(Error::UnexpectedKeyId)
        ));
        assert!(matches!(
            other_key.verify_stream(&signature),
            Err(Error::UnexpectedKeyId)
        ));
    }

    #[test]
    fn verify_stream_slh_dsa() {
        let public_key =
            PublicKey::from_base64(SLHDSA_PK).expect("Unable to decode the public key");
        let signature = Signature::decode(SLHDSA_SIG).expect("Unable to decode the signature");
        let mut stream_verifier = public_key
            .verify_stream(&signature)
            .expect("Can't extract StreamerVerifier");
        stream_verifier.update(b"t");
        stream_verifier.update(b"");
        stream_verifier.update(b"est");
        stream_verifier.finalize().expect("Signature didn't verify");
        stream_verifier.finalize().expect("Signature didn't verify");

        let mut stream_verifier = public_key
            .verify_stream(&signature)
            .expect("Can't extract StreamerVerifier");
        stream_verifier.update(b"Test");
        assert!(matches!(
            stream_verifier.finalize(),
            Err(Error::InvalidSignature)
        ));
    }

    #[test]
    fn verify_prehashed_stream() {
        let ed25519_pk =
            PublicKey::from_base64(ED25519_PK).expect("Unable to decode the public key");
        let slh_dsa_pk =
            PublicKey::from_base64(SLHDSA_PK).expect("Unable to decode the public key");
        for (pk, other_pk, sig) in [
            (&ed25519_pk, &slh_dsa_pk, ED25519_PREHASHED_SIG),
            (&slh_dsa_pk, &ed25519_pk, SLHDSA_SIG),
        ] {
            let signature = Signature::decode(sig).expect("Unable to decode the signature");
            let mut prehasher = pk.prehasher();
            prehasher.update(b"test");
            pk.verify_prehashed(prehasher, &signature)
                .expect("Signature didn't verify");
            assert!(matches!(
                pk.verify_prehashed(other_pk.prehasher(), &signature),
                Err(Error::UnexpectedAlgorithm)
            ));
        }
    }

    #[test]
    fn slh_dsa_line_endings_and_trailing_lines() {
        let public_key =
            PublicKey::from_base64(SLHDSA_PK).expect("Unable to decode the public key");
        for file in [
            SLHDSA_SIG.replace('\n', "\r\n"),
            format!("{}extra line\nanother one\n", SLHDSA_SIG),
        ] {
            let signature = Signature::decode(&file).expect("Unable to decode the signature");
            public_key
                .verify(b"test", &signature, false)
                .expect("Signature didn't verify");
        }
    }

    #[test]
    fn legacy_ed25519_requires_allow_legacy() {
        let public_key =
            PublicKey::from_base64(ED25519_PK).expect("Unable to decode the public key");
        let signature =
            Signature::decode(ED25519_LEGACY_SIG).expect("Unable to decode the signature");
        assert!(matches!(
            public_key.verify(b"test", &signature, false),
            Err(Error::UnexpectedAlgorithm)
        ));
        assert!(matches!(
            public_key.verify_stream(&signature),
            Err(Error::UnsupportedLegacyMode)
        ));
    }

    #[test]
    fn cross_algorithm_signatures_are_rejected() {
        let ed25519_pk =
            PublicKey::from_base64(ED25519_PK).expect("Unable to decode the public key");
        let slh_dsa_pk =
            PublicKey::from_base64(SLHDSA_PK).expect("Unable to decode the public key");
        let ed25519_sig =
            Signature::decode(ED25519_PREHASHED_SIG).expect("Unable to decode the signature");
        let slh_dsa_sig = Signature::decode(SLHDSA_SIG).expect("Unable to decode the signature");

        // Same key bytes and key ID, only the algorithm tag differs.
        let ed25519_as_slh_dsa = PublicKey {
            signature_algorithm: SIGALG_SLHDSA,
            ..ed25519_pk
        };
        let slh_dsa_as_ed25519 = PublicKey {
            signature_algorithm: SIGALG,
            ..slh_dsa_pk.clone()
        };
        assert_ne!(slh_dsa_as_ed25519, slh_dsa_pk);
        for (pk, sig) in [
            (&ed25519_as_slh_dsa, &ed25519_sig),
            (&slh_dsa_as_ed25519, &slh_dsa_sig),
        ] {
            assert!(matches!(
                pk.verify(b"test", sig, true),
                Err(Error::UnexpectedAlgorithm)
            ));
            assert!(matches!(
                pk.verify_stream(sig),
                Err(Error::UnexpectedAlgorithm)
            ));
        }
    }

    #[test]
    fn unknown_algorithms_are_rejected() {
        let mut bin = Base64::decode_to_vec(ED25519_PK).unwrap();
        bin[..2].copy_from_slice(b"XX");
        assert!(matches!(
            PublicKey::from_base64(&b64(&bin)),
            Err(Error::UnsupportedAlgorithm)
        ));

        for file in [ED25519_PREHASHED_SIG, SLHDSA_SIG] {
            let mut lines: Vec<&str> = file.lines().collect();
            let mut bin = Base64::decode_to_vec(lines[1]).unwrap();
            assert_eq!(b64(&bin), lines[1]);
            bin[..2].copy_from_slice(b"XX");
            let line2 = b64(&bin);
            lines[1] = &line2;
            assert!(matches!(
                Signature::decode(&lines.join("\n")),
                Err(Error::UnsupportedAlgorithm)
            ));
        }
    }

    #[test]
    fn malformed_signatures_are_rejected() {
        let ed25519: Vec<&str> = ED25519_PREHASHED_SIG.lines().collect();
        let slh_dsa: Vec<&str> = SLHDSA_SIG.lines().collect();
        let ed25519_bin = Base64::decode_to_vec(ed25519[1]).unwrap();
        let slh_dsa_bin = Base64::decode_to_vec(slh_dsa[1]).unwrap();
        let missing_key_id = b64(&ed25519_bin[..9]);
        let ed25519_too_short = b64(&ed25519_bin[..ed25519_bin.len() - 1]);
        let ed25519_too_long = b64(&[&ed25519_bin[..], &[0]].concat());
        let slh_dsa_too_short = b64(&slh_dsa_bin[..slh_dsa_bin.len() - 1]);
        let slh_dsa_too_long = b64(&[&slh_dsa_bin[..], &[0]].concat());
        let short_global_signature = b64(&[0; 63]);
        let long_global_signature = b64(&[0; 65]);
        for lines in [
            &[ed25519[0], &missing_key_id, ed25519[2], ed25519[3]][..],
            &[ed25519[0], &ed25519_too_short, ed25519[2], ed25519[3]],
            &[ed25519[0], &ed25519_too_long, ed25519[2], ed25519[3]],
            &[slh_dsa[0], &slh_dsa_too_short, slh_dsa[2]],
            &[slh_dsa[0], &slh_dsa_too_long, slh_dsa[2]],
            &ed25519[..3],
            &[ed25519[0], ed25519[1], ed25519[2], &short_global_signature],
            &[ed25519[0], ed25519[1], ed25519[2], &long_global_signature],
            &slh_dsa[..2],
            &[slh_dsa[0], slh_dsa[1], "timestamp:1770197043"],
        ] {
            assert!(matches!(
                Signature::decode(&lines.join("\n")),
                Err(Error::InvalidEncoding)
            ));
        }
    }

    #[test]
    fn trusted_comments_are_kept_verbatim() {
        let lines: Vec<&str> = SLHDSA_SIG.lines().collect();
        for (line3, trusted_comment) in [
            ("trusted comment: ", ""),
            (
                "trusted comment:  \tspaces and tabs\t ",
                " \tspaces and tabs\t ",
            ),
        ] {
            let signature = Signature::decode(&[lines[0], lines[1], line3].join("\n"))
                .expect("Unable to decode the signature");
            assert_eq!(signature.trusted_comment(), trusted_comment);
        }
    }
}
