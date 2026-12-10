//! A small crate to verify [Minisign](https://jedisct1.github.io/minisign/) signatures.
//!
//! This library provides zero-dependency verification of Minisign signatures. Minisign is a
//! dead simple tool to sign files and verify signatures, developed by Frank Denis
//! (author of libsodium).
//!
//! ## Features
//!
//! * Verify signatures for both standard and pre-hashed modes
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
//! Note that the streaming verification mode only works with pre-hashed signatures
//! (the default in newer versions of Minisign).

mod base64;
mod crypto;

use std::path::Path;
use std::{fmt, fs, io};

use base64::{Base64, Decoder};

use crate::crypto::blake2b::{Blake2b, BLAKE2B_OUTBYTES};
use crate::crypto::ed25519;
use crate::crypto::sha256;
use crate::crypto::slh_dsa_sha2_128s;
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
/// The public key contains an Ed25519 or SLH-DSA-SHA2-128s key, a key ID for signature matching,
/// and optionally an untrusted comment.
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
/// Note that this mode only works with pre-hashed signatures (not legacy mode).
#[derive(Clone)]
pub struct StreamVerifier<'a> {
    public_key: &'a PublicKey,
    signature: &'a Signature,
    ed25519_hasher: Blake2b,
    slh_dsa_sha2_128s_hasher: sha256::Hash,
    is_slh_dsa_sha2_128s: bool
}

/// A Minisign signature
///
/// This struct represents a Minisign signature, which contains:
/// - An untrusted comment (usually identifies the key that created the signature)
/// - The signature itself (Ed25519 or SLH-DSA-SHA2-128s signature of the message or its hash)
/// - A trusted comment (usually contains timestamp and filename)
/// - A global signature (Ed25519 signature of the signature and trusted comment, not present for SLH-DSA-SHA2-128s signatures)
/// - A flag indicating if the signature was created in pre-hashed mode
/// - A flag indicating if the signature algorithm is SLH-DSA-SHA2-128s
///
/// Pre-hashed mode is the default in newer versions of Minisign.
#[derive(Clone)]
pub struct Signature {
    untrusted_comment: String,
    key_id: [u8; 8],
    signature: [u8; 7856],
    trusted_comment: String,
    global_signature: Option<[u8; 64]>,
    is_prehashed: bool,
    is_slh_dsa_sha2_128s: bool
}

impl Signature {
    /// Create a Minisign signature from a string
    pub fn decode(lines_str: &str) -> Result<Self, Error> {
        let mut lines = lines_str.lines();
        let untrusted_comment = lines.next().ok_or(Error::InvalidEncoding)?.to_string();
        let bin1 = Base64::decode_to_vec(lines.next().ok_or(Error::InvalidEncoding)?)?;
        if bin1[0..2] == [0x53, 0x4C] {
            if bin1.len() != 7866 {
                return Err(Error::InvalidEncoding);
            }
            let trusted_comment = lines.next().ok_or(Error::InvalidEncoding)?.to_string();
            if !trusted_comment.starts_with("trusted comment: ") {
                return Err(Error::InvalidEncoding);
            }
            let mut signature_algorithm = [0u8; 2];
            signature_algorithm.copy_from_slice(&bin1[0..2]);
            let mut key_id = [0u8; 8];
            key_id.copy_from_slice(&bin1[2..10]);
            let mut signature = [0u8; 7856];
            signature.copy_from_slice(&bin1[10..7866]);
            let global_signature = None;
            let is_prehashed = true;
            let is_slh_dsa_sha2_128s = true;
            Ok(Signature {
                untrusted_comment,
                key_id,
                signature,
                trusted_comment,
                global_signature,
                is_prehashed,
                is_slh_dsa_sha2_128s
            })
        } else {
            if bin1.len() != 74 {
                return Err(Error::InvalidEncoding);
            }
            let trusted_comment = lines.next().ok_or(Error::InvalidEncoding)?.to_string();
            let bin2 = Base64::decode_to_vec(lines.next().ok_or(Error::InvalidEncoding)?)?;
            if bin2.len() != 64 {
                return Err(Error::InvalidEncoding);
            }
            if !trusted_comment.starts_with("trusted comment: ") {
                return Err(Error::InvalidEncoding);
            }
            let mut signature_algorithm = [0u8; 2];
            signature_algorithm.copy_from_slice(&bin1[0..2]);
            let mut key_id = [0u8; 8];
            key_id.copy_from_slice(&bin1[2..10]);
            let mut signature = [0u8; 7856];
            signature[..64].copy_from_slice(&bin1[10..74]);
            let mut global_signature = Some([0u8; 64]);
            global_signature.as_mut().unwrap().copy_from_slice(&bin2);
            let is_prehashed = match (signature_algorithm[0], signature_algorithm[1]) {
                (0x45, 0x64) => false,
                (0x45, 0x44) => true,
                _ => return Err(Error::UnsupportedAlgorithm),
            };
            let is_slh_dsa_sha2_128s = false;
            Ok(Signature {
                untrusted_comment,
                key_id,
                signature,
                trusted_comment,
                global_signature,
                is_prehashed,
                is_slh_dsa_sha2_128s
            })   
        }
    }

    /// Load a Minisign signature from a `.sig` file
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
        match (signature_algorithm[0], signature_algorithm[1]) {
            (0x45, 0x64) | (0x45, 0x44) | (0x53, 0x4C) => {}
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

    fn verify_ed25519(&self, bin: &[u8], signature: &Signature) -> Result<(), Error> {
        let ed25519_sig = &signature.signature[..64];
        if !ed25519::verify(bin, &self.key, ed25519_sig) {
            return Err(Error::InvalidSignature);
        }
        let trusted_comment_bin = signature.trusted_comment().as_bytes();
        let mut global = Vec::with_capacity(ed25519_sig.len() + trusted_comment_bin.len());
        global.extend_from_slice(ed25519_sig);
        global.extend_from_slice(trusted_comment_bin);
        if !ed25519::verify(&global, &self.key, &signature.global_signature.unwrap()) {
            return Err(Error::InvalidSignature);
        }
        Ok(())
    }
    
    fn verify_slh_dsa_sha2_128s(&self, bin: &[u8], signature: &Signature) -> Result<(), Error> {
        let mut data = vec![0u8; bin.len() + signature.trusted_comment().len()];
        data[..bin.len()].copy_from_slice(bin);
        data[bin.len()..].copy_from_slice(signature.trusted_comment().as_bytes());
        if !slh_dsa_sha2_128s::verify(data.as_slice(), "minisign".as_bytes(), &self.key, &signature.signature) {
            return Err(Error::InvalidSignature);
        }
        Ok(())
    }

    /// Verify that `signature` is a valid signature for `bin` using this public
    /// key `allow_legacy` should only be set to `true` in order to support
    /// signatures made by older versions of Minisign.
    pub fn verify(
        &self,
        bin: &[u8],
        signature: &Signature,
        allow_legacy: bool,
    ) -> Result<(), Error> {
        if self.key_id != signature.key_id {
            return Err(Error::UnexpectedKeyId);
        }
        if signature.is_slh_dsa_sha2_128s {
            if (self.signature_algorithm[0], self.signature_algorithm[1]) != (0x53, 0x4C) {
                return Err(Error::InvalidSignature);
            }
            let mut h = sha256::Hash::new();
            h.update(bin);
            self.verify_slh_dsa_sha2_128s(&h.finalize(), signature)
        } else {
            if (self.signature_algorithm[0], self.signature_algorithm[1]) != (0x45, 0x64) &&
                (self.signature_algorithm[0], self.signature_algorithm[1]) != (0x45, 0x44) {
                return Err(Error::InvalidSignature);
            }
            let mut h;
            let bin = if signature.is_prehashed {
                h = vec![0u8; BLAKE2B_OUTBYTES];
                Blake2b::blake2b(&mut h, bin);
                &h
            } else if !allow_legacy {
                return Err(Error::UnexpectedAlgorithm);
            } else {
                bin
            };
            self.verify_ed25519(bin, signature)
        }
    }

    /// Sets up a stream verifier that can be use iteratively.
    pub fn verify_stream<'a>(
        &'a self,
        signature: &'a Signature,
    ) -> Result<StreamVerifier<'a>, Error> {
        if self.key_id != signature.key_id {
            return Err(Error::UnexpectedKeyId);
        }
        if !signature.is_prehashed {
            return Err(Error::UnsupportedLegacyMode);
        }
        let ed25519_hasher = Blake2b::new(BLAKE2B_OUTBYTES);
        let slh_dsa_sha2_128s_hasher = sha256::Hash::new();
        let is_slh_dsa_sha2_128s = (self.signature_algorithm[0], self.signature_algorithm[1]) == (0x53, 0x4C);
        Ok(StreamVerifier {
            public_key: self,
            signature,
            ed25519_hasher,
            slh_dsa_sha2_128s_hasher,
            is_slh_dsa_sha2_128s
        })
    }
}

impl StreamVerifier<'_> {
    /// Update the verifier with a chunk of data
    ///
    /// This method can be called multiple times with different chunks of the file
    /// to be verified. The chunks will be hashed incrementally.
    pub fn update(&mut self, buf: &[u8]) {
        if self.is_slh_dsa_sha2_128s {
            self.slh_dsa_sha2_128s_hasher.update(buf);
        } else {
            self.ed25519_hasher.update(buf);
        }
    }

    /// Finalize the verification process
    ///
    /// This method must be called after all data has been processed with `update()`.
    /// It computes the final hash and verifies the signature.
    ///
    /// Returns `Ok(())` if the signature is valid, or an error otherwise.
    pub fn finalize(&mut self) -> Result<(), Error> {
        if self.is_slh_dsa_sha2_128s {
            let mut bin = self.slh_dsa_sha2_128s_hasher.finalize();
            self.public_key.verify_slh_dsa_sha2_128s(&bin, self.signature)
        } else {
            let mut bin = vec![0u8; BLAKE2B_OUTBYTES];
            self.ed25519_hasher.finalize(&mut bin);
            self.public_key.verify_ed25519(&bin, self.signature)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verify_ed25519() {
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
    fn verify_slh_dsa_sha2_128s() {
        let public_key =
            PublicKey::from_base64("U0yQi6X60+aEE+2v4mjbLsxuQlHg5ofzn2b7iLuigCxVFNNOQVZ4lpxK")
                .expect("Unable to decode the public key");
        assert_eq!(public_key.untrusted_comment(), None);
        let signature = Signature::decode(
        "untrusted comment: signature from minisign2 secret key
U0yQi6X60+aEE9g23fMTez1AnnjS0xAgXgAU9AEezyf7hwkiR8cicDx3tHSY8WPZozsRMWReUD9ObW5/71lSd2AaOJd2UJ+SvKEFb6lhMC1LyFSBhjxiX53maosL67wfSgh/sajY0ooRZrGw7GY6eW6186NTibMVkfCSYn8T/MCo60mTfTLH9YC9YdOcd6+FVRqCQk/uyNOmiydjTrejcChHVL5tgszuQexZ6UDDH+JYwJlrnCTA9f+S2fGLf17jzaLOT6xPzz7P6Q0s1Pn7Ign7mStV6WyGR8PNMNeshBXt6Tnnu68rHnWFyMJRb1wbdfftUHQPtVqHkfh9/YKvq/rRsfb6fRvBBTem1L/viR+5eisqgpE55EcQadaR9Qa2aB7awZENIRTNbsSFAUjVw5lLzSgiuaK6143wZVS8+EV5qNmvkznumAUpDZSnGDt4pJQWIp+BrK5P6E7vPGJ8kWxZf3RHTBDOh/HZs+UuWomvCQjxr5L+yJoa4VvG0OAEP6pQvA1LJDcKGQ3g+1Et3oo+Pj84c7vaqMJVvLAdYb0in53eMf/k3Z3riDcHQkU+iM9lHYsocQ658q3VpmhA+K9A/Ri5j8TdPmMJPIz+SBVxqHDVl1j2xMu5q/l1vQX3iwn4Dd53tX+ylyj9/oiC6N2HKTmXvcs0CQUkH2R3Ys/eqGushXuzspnKE8NHSR0Ua9DiTrQvHSPCzyfICq2ZPMWXI9tIKPzhPdza1gNissrSWdr0QySMMNdOv8N8dEXnrYFKQUzuWjfPv0/FCLK6Z50slnyZjbVvl8Wo7sz5GvNsNNGb4sOHWAff4OD11AViFpcBGOKd+xLomZzmJOr8HOC9dMaegTto5MHZFFFUW+Nd7Bq/CWVvaGjOjg7UtDirHvqQC6pnJjD2QomPWjo95AlGhoaM+NsVvGxV6p+87+MV6cuWMXEKF0TdOVj1LA4oP/oMI5/egUqGxPjiQVcoQ1u0FCe/GWRVFMntxEzYPIlafGf5uSYD9KylspH2Jk3V5C4Xec7+EItoylpqw6kJD9TDaGCSuwjChJkYSm32DCbKZumyhxXQuvGtkR6VErFTlhBwWQd69zArka3xnYelBTbL4SCNDAA9aJKmj5N2wwmyd/W/8feUGYLnrgUxykBLcvRipy9yXqcfFTzZxAcJosKa1i4bwudS5Fmlp49vGQ7s6J9r0HOdMR4WaC4OPFIRa0uEh2s0XUF8slVJcZpecZi4qrm98k63OCJIdkWjp9k1nVLP6dvHTreHAMp9fOwXg9Iy+kVTAYMiA9QUCEawtd7wXCKvEMGubSKko12ITNTD/iZXZ+blg4CcaCl46/cMUSshxuNEtpocf2Y+KqGwpMrrDbW3PkxOEp5YrYCCBA/zKrbvtGM9ZVZAYaabgVt5I6jMIA2lOCnSYsBbLFtPgf9aLT63ERCAS6Kp++Uv8HmeMYz8s3wHj9RXHmiaQGAt8U8QUa3NrUr1foygFsOOzOGtUezkL7xIMI9jfxrPc1fUOgsYnA61Z05b0EpkQgsRYEQPs7FzD8ABUtD3q0f4an8vNlMurMfJuHbJR740ADzXTJaxyZAGx3F7ymqooO86XtIIl6poVb8KsIgV8s9GEihOtOVWRHy8xRSry1Bjp0OUiAvBQVym/owVLrr2I4IWnBOXqaZGnRCepJwWb5lupPPqvQtD3qp0Yt3PtfnQPYlNHqM0L9y+jL4sUYlA6e2EQbHkzF//Ug/Oas+4IEVrfXSPmsiLayKQB/GIh/DLFuoeP7GcHf79AOx6xRFfOtu7ZPDI/wHrFfAPBJUR1dyCmWKofVOse3Db1pkWMlbyM35OVvrsCxoJCdy2MDFisnHJNA0a0P0b6eiXBjsB0XyWneAznz1dCpN9vh+ax5jim96ZjOEQaavAL39yVzt2rCJFfzaE0YqJ14isMfuTt01YvThTf0agpI2MGQvvbs5S3/vd5jtZabSe7ror6rC7gFhAYfSs/UEcRT7/Fd6syBmEpaH1xOBQbYC6lo0d7SanUH+QIYtNaI1x4nezW3DbEocdM7JJVbgynBAio4AC2a2W0AYKfx2QG+8DvcdXhwT8pgGON1RXiBXvlIiYEqupomVwGmcWfnziqlvnBCDt7CNRjui/sD72CRPTZcoK0+vw0BnnaSR9Wrig5DwAXq/WsGI7Wee8e3E+KKgfnZ0ADlX8t2FaPcTCSVy913NbvDLgQRpDB8ebjpke+0pEWqcJvxumZKO+ZCp+41NlfiVhVj2//3Um23cZ4eN2w0D0Am6mfFJ+cc4E+6zFqLM2BwFarDgZa3LKmRI/lZt0eLjqI7eC+tjQQPcR7fuZ7sPmJNS9EpimMGs7xTT1yFxpiIwkQ5c6A0bETjxhsScv1JjZk9JYkQsUSA4G+lDKr+mPnBZYGQHxMJV5jE64URNYHzOmnM3c6BdCsXJH/wWNjiOEDow1TkY4vF1YwjBex1lH44ZVnxjhxgMHS+1WQrzm8H8sWdjekdxNiYxhPH1eKmxfevnPcQiFd66fGM9mrD9S3AVA2FPWLpqBi5mXjMUKgASIMxypD0fNv8J8+6fJ8jy1ioURac4hCIP65mXBOvWE+U7SgF/BWF1aIJcpLu/+OFSLncTP1RCkQjmtyGqxLVeJ9eildYTEsOT80E/2XV3AmNGNhcF8Og9wOhUngQxq0Z5U3CX30P0ijKsoRXfO+2jMJ+aU/q73yRBBJkJJJgRxs/b2anKqLqRMFgBk9okHlnHD5hEeV2zDb7coaVjwK6evUH5eyqqc7skTiTVSRmBHM/sAt3tTrvdSPpV7SfsLIhjvcSj55cW9leXZ2VijL+yG9CNCfGFhZbWSBGIv+kJNApr0a5kfNQDvGWGSSjCeyHf7fsH5omkJBaWYn5IkjQDXwXqY3xHotaSy4qfdDVzCvsTeTILGsfgSa/Y6+dTiROY93W4AcTgUACanRVquto/DgvVAy4uRgpYjCy/NS5pRpwFsibtZt7Ly4oh+giANiKYAZQDyEFMJ+oE18+T+6R06aoDcLvucPApmZlKsM7Xr8ZXCbLSQ6cpcgJW9oRb3qSU9WW4NBiOt20+mJaGBud1UgLiK/SI9b42Ovz76fTFVyPUbh30uuX8hapdsK3FfKGV6ATg/FEVEKCBC0Qg//bY913YKX1r/BQRBV51DpuuQ/GaKvd3Fs9zJ2ZcLT2KyoZkNU2Vm1CKpzcrwvfK1yFHJ07QCW77+q0EA1wm62UUZ1BZ0Sad9jdyp2QzykkaCE5+qqHafoKW4/Vcx3WEttqagaSvY6l8S3cRAwZApBbVUajLWOb1SnK8I3hsyJE5Qg9tlvIuLrGrEaA8eF7Kd05H4GBZ7SMx3eOq07i7PG8Bz61glaSiWEe1gUsFGWwQVHmR+3ZqTRhyexlKhXXXzjoQvZN/k0DzgAYjB0oUyaGVfdAIgt210yJjMfXXGhb52pULExwodfj8wKW/5jQpRzkU8IzvWx9FNgMQA8Fukx8CtxuL+8iBexvxQn/WGqKoO0DFURfoqLu7Lwhjh81drWUUG4MkL+f7mzHgYKJlCCQpJZ1cuN0WXHOOBUnQUkQOdbGIak6DCLlRb+KdBFPf2UAwsuz4IM4HZobGUBqGPSMQCTRPrdBy+nGxdC5Hxdgw5tnRQlSsOBvNyMN28/hDRoBocpfvgUgiNF3bZMVNUB3uVM7qFUjCSHCsOnUmXDUyrDGct3UkLJ1wwR4gZZ4UobLLpTRHAMqPb130aAv/8CN7YDAhaKLl7oqSb3D5Q3Mp4847+oSsPxXQPuabNNWSLLWso9lv9ez3ltlKaLko3KkmknUyzYk9RMTp+b5U4p3ygfNpliQ/taZhxOnGEcOdmyKYWCdtbRNIvnhGonAFsavC7nAXJjgQrAMkN73cLB8JQFEBU5Msavmhb+m3EVQEgfF5XQq0EYGD3TKwPLySnq6zY0fDV9wImzSYDd6HTKl9dDjBw27QmH5rg8r2H9sxvSFo10BV/RgaQFzKZysTqbzmoq6sU883fpJoMPUVVFIssQfTI31PbTeQudTXdbB4NV/O6VezQpwYiobY8LMbPGLh3+pAnnFMSwo+i/khP2dDkcl6sdWpIou8PW2TdJo54ZngzayLEwlR3RNbgqdCMLHUedWbUt0anmSGMYf/yUiy6xICZQZocUn7tOHAS7axHjd9k7fmq08JpEV+BIa4/Co/MRt3xazUfBEe1483/wz5JRd88DtqsK5jCbioLwZ+/mK7SizW/Zjksh2lYFpVL+INwYH8EHTf3LLmz3swLnYOCLxKgazRo60CrDE1tKG++JhaHIUW+2gvsJCRo+GFD+GYZlQ6bAU1w7T9tUWLrC1EKaAvFOHjdLzpAW7qPkVFkNhrjj/SPjYCzaEX3ukmbl1vWYlspXwLCncQ5+DRp1uyXI2Zn8zTd5U6OG+zCgYnYfTJ/F6MjYRunlkPQVY6ec4s5UbZRPyhsiDK7w56H2l9sC2Qz7O6xD9wqb5CoIh3W4RPYE0AfF0EgpsL4Mw6sp6rVldwiB5a0PW9NSZDIS/CvkVhBK5rQKIayoNoyXEngyI+Igh7CnE5YqHpvzqpXYehEgoaKDfowKTArFNlN2Iua6InIb6ihms4ss7j1RdKQNnQf2KAjgaw596MX+TklTYTV7StHvH0gld3aMRFZgvixxzdXrS/ED95g3cMycP34uPTxLe9I4CWHdoNp0bOmkNJehXVLhdmAGQzO7xtxn79S0rhVqS0aihnV9LGeKpKId26idYWTdlF4F55sFgKcYbknTE+BN8IdUS9nJnwDCw3acBdllq2kDh8GqwwVssZ5GLUCdJXtEsCwHvYgyyJEqShK1Zn2Ke6+pCR0GzvTYbsfHbMwF3Hq2io6MuINZWSHQjIH6RZO5z/ykpOB837AuHSUucr2qaAvHsBvWMdK+AlM0+/bYkNBlIA6sGfotC309G59su3Mk2TICkmVO1BsJMrhHD2StuEtsvTMfjGvhLTZtdAxm1OT1ZQq33jZXh0bEqjYwJ5Eyw2XLqKfeXW3tJ+V47hyQdVJ2L5p2fCmap/SCG8yKvUcbTQWeWKjequzEbwBjJAYoIH5Gszh80vDgelhYGeyIz0H7wTzJ9FDCl10X5HlqMLV8MGKMghaTMEOTXZjmbOiCfq8jbnsmac3Xna7x8OfMNsWpuDHsRPDrcTbZ5ORsTq8izddisb8WpA9EdwBHs+NhbjYkz18Jo/GKZVpes/3uVp0OsWuKFl/WlBMnfjCtzn8RgtLhHqgZs44oVQ32yWTSwF/y1daSFgeYdU8yD6MnL52OTMohjYZbqRY6v/TsLMv8EJ5n4kgEGY55Np3y//ojG1JL6nj1KUA9iTPbQB0ASatTXVii2QjqFFiO0eS2A7kJGL4YAB3Tbq5tkyTp0N6o0FOlOYrfizc+X3MbP+ArfftwP+Eq0Se10DWSppzPIPe6LV1iGjIFK1OLeiHImUesYLQW4i2RPWn+An8KKjlfQGpAKdtPukkWElZTGQEevYcm26/71k+JLpaBtJaDTn1CCzkFa3ysmsiMq+/BG9OXvrOdkvl7rfJqKW0UHxwdwj8wscmlHrtPXmEcV5RKY3nnHUwkbKgNWciYMvUmwdL9qURV1Zkwqtu61+gm8riWTKMKF2eALZ/Q0bN7o5Q3QqbxuGr1+kUq7O/VVI29TNGfKTqnA8pLANgV5oH8XiMnZ9YsWTSuwaAv33fm9hIilfNqH8x+TRh499q/SvFjSBWJRjS7+YmQVR+V/PqpKJCzwFgaS2SJzqk92C1AI/Obf89SiSrqSW/hIPWL1Yez7D3w7iGs7TpZ9axAik4jD3ipo+Ys1ql4luH4yfy/47c5q3vd8aWOQa1VyD42ayoMbAViI87K+pEv18PYXkfmxqOfv2BEE8PgdKcQFrVIktN39NcvZzJyIRX2VTn6IUGtmPYFVl4jfRW8sxbME1WOKw1Lt3LTIsfuWqZNsn10fzqAgLpuSTmKY3W5b5ZIgIf1w4rcNq0HdPLmicfvHV+MeeDR+KkC8BGyYQ3hsYcLRgrfGZojQHlAU7s//4RvxKjhST3vUC+StOpTjEbfhdX8Z2Bwh+PFl0YNAMOLIyyKTEMSFF8ZLShoxHZ58wz1Hek4HIhkZnumP8em/lWeUQfBfEmIyKeI4hfHCir5u6BnGvYiHNuxMyMY3i9jGN7J/YoQqsGTWr67yr+uXSSlLI0oLlJqFo153XLiEi0dUdllwq+GBxbm5Vb5NVQU9dNXSh7TrqRii95ZNPNLbTBXvBHGVb7i04E5HtgAorBgHOFs4YNzYCZj4bsyTQ0M2oYGgfOgt+1iZ9FTIFL/LlNLNHUmXL5J4NI6a+6Ni3pMcTOCLFxiNmyDsP/pZB2cOFZwpcy9gXs2QdvFGCti0bPjsX+1pjgyV1/TrVt095oW5SnsnqKuzxEMpJKYemYlbY9zNBCqiqXjLJg6t8fqdinYGhrcfsyjOyehHVJoR1lJtnrE9vNIQS9dCUKb9pbwvfiSL78Wnmh2MypSRhJe7lCHB/QdpgcR2dvQL9NAmupGAnxPO4FpUbta1IZC569hIolRyQTxyn6e5nVmrZk++Gj+AByUtx0eN963T3Z6fPUFnzQei4XqC+NOz3RUpL4OXpB1zNYkbPXCWYqZM52F7YBHtIJmY22BM1roZ7Ysog7MUEaSs7cIiSllCFE6FpKFpd4TEvUP5Grb/PfG61QdAW9VQcews4Y9plv2DHxpfooR/q5PgMDWiWfj61Sg85kUU9UaW+P2qKLdhSaWc8bS45sozbqtweMfa/8nf47zdKwZmY1V1NQr4I5WL09R1c44jVNf1bx3X4y0lR6RSNpPS2MF9LUKkAggC5+m0z5aKX4wSSF08Y1n6glZcTsAhM6GTbJ4XyVY9dsdcRTQB0iCA39GnfgSpvfT8PoQayZtjGXT6t0+J9wzNY+syGJXi5+rwq5zMDzY6Kyta6XG2NGwA+QKu7taBnMTw4kCJpvfRwuUGJzLIi6U8ZQuRkFpIg7H2WRDjiuLjQAjUkT2gpdx1y2xYsP6ReiywaOW0642LaOJf8hRZyuHSZVMhgE2WwpqcMoifGMM8T0HbnSCx/Aij5zQQ5j8Skt/fX0T94bw9OuvUTdW0LBmIO7hhTqvOK79tR0O+pO3V5LE30kJjs/csXq5BJyR+IPnPfoBtgvyS5tI7EKwm9to/7C9/h+3rSq6gaTnJQS0P5gQi3mu9hxSfaWsLirReopr9sADrOlkA+4a830QM5NjpOTjt6y7MTSxI3TvnZROB+E8MtvvTbPMMXE5SLGRgUgSh7BYsZWGlcRXlnm1x8Ps6C6w74QCFa21dB9MKeFMSURxeAMcx3faCvbl4IOZhcQjPkpsbjkkpU/zB7MpFGozZZH16wY1g5MJrLJtRN7thwgJCzy3bAZqNcOCkkl94n5SFY5Wpv+JHI5iISRlqlhMqWUK0tCb96HfbXxGnwPfXeaM3YjFYW7Jue5WYhTearI80N7mDd2E6wPZ5pVKMnSqPXJWCpFpt4+nbsm2tia6k+FNwvObvpy9fIWY0+qk7ltE8SO3V+xcvc6a8fz7SMX8hgq8wlgmHGhYC2S7Jgfxcb6be7PkiJln0R/BbWGrKzFcVodlp4elJGBnjlYGU3iZxiSgli8o+ftn5qP2tBNleSOd11bPtNOIovfOoxKpg/QowvgkdmScOsX7t81lYjJL8wUBQ0FZtsru+lN+rXQisVU9XbVfRnP3RPN9jpBZIQN7KEuP//KAW0rBBHb1zBQzVFgz5pkKQO/OUvUpIbNp81DWYudwWBpDEG7zKwLRODSJx9nkc8tCqOZWHiTNRcdoRFg7zvesNS3qG0z93jSKGOU/iWojuMGikNIXqq/LY8FhhdzVBH9d/9e109V5ViaJyku6FDzIZ/+kywX+lQcc/9Y+rQUjWyftpampMoDKfwJkXL2oqZ5fhL9ZAdGIBsz1cRMyu70qk+jTGba3t7rjCKduMgOSBZXJHzD9VwB2cZCjZ8zpMz8sZi5HiISJ+e4i18mQR9YfxHEafe0cXT5+p5fNNuafur/jNXRcLWK/LU/xjHE2OwH9MJJ1qk9H25tgEkzyNcDx+yt1RywR5SC9duU2SVRxE3X8AziJjvC0ZkDjdyaELj2wLFFD+lmxta3PjRlHeBzDdO/mPNtFeC7Q5a/ZlVu9LHZoXvxDtfAnxcghb60KkpmE7BPvE664TJRZdkf7bbm7QGWRwxgGZ4NhSwzzFw1t41QBaFE14nzBGWwOXpCWgVtgyBkWgHiQVfG96ryofxe5irRZTYDGlgy/vVbtoY8+bgAPrsg0I9b74AOywbWKhYiB7gbL9dLZKxKW8kAaqGrnPuxcECC7HHaJhy5EY6geTFEKaD0rLgAtW4zJV3oKbc3Hdq0gDdzOJE18YmI/rsyrrxoNXbPLqEZ1tjpAYyxk72h2C/SlrpJtbAl8zzOXQ6/UBT0ao2K1CPhlPKQAiaprcp0xkZe8XXaL6IVHsqV1Wa1kxkDjVMEEWd5prANlLgSPuG0+b7/Dl5WIv1OOkFjOY1IkKQPTT/Gk9pVqpcSDewjrllo6zuWcEvbmuX/L4zVIOqBdWtSewWVYNe01Inyba+t1zrZ92R0d6bGEL4IE1kXFEmV9+t4tcTeNzyX92MvXPGfO8DejNSAsRovZpoufUdsqeIpTpzNmg3gXEUCSVxSKqk+M5oys43OJ1nixfZYzd6CRDVzMrLGcmdmi/5Pj0WRoH638o9O541f9hL5Sr9x7k7J0MbvBhMjl4LtAAQ6jYyfrSGl3qFnPcVUUi4e72SmfD+rb9fxwcQ1nrURsOIxfHqdtk9BScXOPSf9sxm1L/bOnaURtnASuFqMtuv8lgdGjqa0hRbI6+7r/y6JlIvl2S93eI2NRE6TRjfCZOtMjCHgPpabz0D8mF6coAJ1iaOORxWgT9xdT/QEPpAJmh5Rta1X4YSFvnY5uCJQwWzM+FHpHmDcz9GGf4/iYTJHH2u0LiXMowzzH+9DsQdRGedB6+PjfM0EXv+jFvmN5/yAiI5W5epvDfrPy7bhA0xHYdQy9k7Uj6+6gGTPXIyHWLCYjUXxfN+YJWdiRjkZNt5n+PsBW8iy8zRK0FnJ6hEM9PgNCY+wlzUtQS90K6aeRx/Gpve8KU/7RiSUKGJ2K0v+hzrm9dVu2PPJgnvU1I768ERUz4DgdFzgVSFcEpAPhoMntUB7qycfiYt5JbJALxPvZu41b5sbnIX5OIG86u3+UIdPEG5F3/KCqYVb9DHe3LLHhFe7MXYTQHBEH4DQMKBAw2/gm8POgi67ND+Av34opO6z/UEiKfi1tgJFs2TTLuP5RfHmnIxNYzKQQIR3wriVGgMsfKmQFpjYc3Cf2DyiS14bwaDDNSF+GjpNCTwrb40UosT/XEzmBmzbEGBA7GAduhIXTTbcTl7F8MZhttbeI/hPMQXgrmfRx5rl8QsRNDZq5MeCCp8VH23foUuX2ihnQ6HIHu9p5SGqqViH21D9YlOL+Z9P8Dxt11ARX/IAIlscFZCTo7dwnxBSJxgGCuubteYNzjAaWAClE3VtHlOLZzdispqxJKEqoOz+nXUZfPf7q3Xz/RQFWW23aYNBv73uwaKsXbwHCpcetRwJpsXGB3fHRTPN8Qehc1wmW3IkNQmRW0SI0vbfDPqqQvlXwmUxqpMPWhjnD8VMtaMNdOVgW2DpuV5hQyBS22uuXhCp7sQ+WY7EqBiADsKxP/p0ACBFm0K1tR/isWfRs2FnlDJTo5pRR82GAShfB5c4mdYiqPh9u/yv4hQT8V/VYd5gog8JJ4ohq4btsO4OgTU2A8J1FThFNTUDejpNCdjmLR5stjcSYYWcArLKBhg9ZN02w04hcN/OYpmGjAtDz08nCt4F+l0PLwwaiFeqJdUEQ1bSSdrbhAJ347hyk0u93+uNTy6AZKwkpA06Fq5bx7Ply0NB6no8fkOGJa4YQBxP9LXPUToXS5Ux8uIVgFbPnPqbIMT1XAtSmz98Iwp+WubcbKwoKxyHKsGrutOsRCM4hb04LKR4lHtFKBu5UjxNYgB7R1FNs0J6G1zYdIhBAZ1z9sm5M9V/3lnyodsf965mGOd6kCaDfFc3/fb6GKpJn3PaGDrTzFif8lP6hXJK4/Q6g5j+snQGwCMPj16ZKlOW94BYLxfN5vDOrSfrhMU4a18QpjVTbsXUT4VQOXfxw1DqXqxgvieoRSkD7CG1D241QQGqjIcUBVssB4WptSbEFfQlmQGLsfxyTHDk0eqBr9jFZp2n9BOt9EU5KO1jp8L80DCXePMVTbfEpA98/1ntTP4VZK3mElClW7qMrBA2ZesN7TAgfiYr23rdxCMPHfRUgVp/SZ7fqvY8U5wHXDERdpPS9JyTJfi7a5Wt2PFzkE8c3pEhmVzY2IfTTOfEunSprzdUy3f32ScrOtprgH4vMyfjXbcW6bHyAAaKCidr5lQ2mDAWvDX1C/rcLJ0Oi3NVo5yJxz555I86PUd8
trusted comment: timestamp:1796856030\tfile:test\thashed",
        )
        .expect("Unable to decode the signature");
        assert_eq!(
            signature.untrusted_comment(),
            "untrusted comment: signature from minisign2 secret key"
        );
        assert_eq!(
            signature.trusted_comment(),
            "timestamp:1796856030\tfile:test\thashed"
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
            "untrusted comment: minisign2 public key 1384E6D3FAA58B90
U0yQi6X60+aEE+2v4mjbLsxuQlHg5ofzn2b7iLuigCxVFNNOQVZ4lpxK",
        )
        .expect("Unable to decode the public key");
        assert_eq!(
            public_key2.untrusted_comment(),
            Some("untrusted comment: minisign2 public key 1384E6D3FAA58B90")
        );
        match public_key2.verify(&bin[..], &signature, true) {
            Err(Error::InvalidSignature) => {}
            _ => panic!("Invalid signature verified"),
        };
    }

    #[test]
    fn verify_ed25519_prehashed() {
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
    fn verify_ed25519_stream() {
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
    
    #[test]
    fn verify_slh_dsa_sha2_128s_stream() {
        let public_key =
            PublicKey::from_base64("U0yQi6X60+aEE+2v4mjbLsxuQlHg5ofzn2b7iLuigCxVFNNOQVZ4lpxK")
                .expect("Unable to decode the public key");
        assert_eq!(public_key.untrusted_comment(), None);
        let signature = Signature::decode(
        "untrusted comment: signature from minisign2 secret key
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
trusted comment: timestamp:1796856030\tfile:test\thashed",
        )
        .expect("Unable to decode the signature");
        assert_eq!(
            signature.untrusted_comment(),
            "untrusted comment: signature from minisign2 secret key"
        );
        assert_eq!(
            signature.trusted_comment(),
            "timestamp:1796856030\tfile:test\thashed"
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
}
