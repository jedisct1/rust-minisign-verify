# minisign-verify

A small, zero-dependencies Rust crate to verify [Minisign](https://jedisct1.github.io/minisign/) signatures.

It supports the post-quantum SLH-DSA-SHA2-128s signatures introduced in Minisign 2, as well as classic Ed25519 signatures.
The API is the same for both: existing code only needs to be given an SLH-DSA public key to verify SLH-DSA signatures.

[API documentation](https://docs.rs/minisign-verify)

## Features

* Verify post-quantum SLH-DSA-SHA2-128s signatures (Minisign 2)
* Verify Ed25519 signatures for both standard and pre-hashed modes
* Streaming verification for large files
* No external dependencies
* Simple, auditable code
* Comprehensive error reporting

## Basic Example

```rust
let public_key =
    PublicKey::from_base64("RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3")
        .expect("Unable to decode the public key");

let signature = Signature::decode(
    "untrusted comment: signature from minisign secret key
RUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=
trusted comment: timestamp:1633700835\tfile:test\tprehashed
wLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==",
    ).expect("Unable to decode the signature");

let bin = b"test";
public_key.verify(&bin[..], &signature, false).expect("Signature didn't verify");
```

## Loading from Files

```rust
use minisign_verify::{PublicKey, Signature};
use std::path::Path;

// Load a public key from a file
let public_key = PublicKey::from_file(Path::new("minisign.pub"))
    .expect("Unable to load the public key");

// Load a signature from a file
let signature = Signature::from_file(Path::new("file.sig"))
    .expect("Unable to load the signature");

// Load the file content to verify
let content = std::fs::read("file").expect("Unable to read the file");

// Verify the signature
public_key
    .verify(&content, &signature, false)
    .expect("Signature didn't verify");
```

## Streaming Verification (for Large Files)

```rust
use minisign_verify::{PublicKey, Signature};
use std::fs::File;
use std::io::Read;
use std::path::Path;

// Load a public key and signature
let public_key = PublicKey::from_file(Path::new("minisign.pub"))
    .expect("Unable to load the public key");

let signature = Signature::from_file(Path::new("large_file.sig"))
    .expect("Unable to load the signature");

// Create a stream verifier
let mut verifier = public_key.verify_stream(&signature)
    .expect("Unable to create stream verifier");

// Process the file in chunks
let mut file = File::open("large_file").expect("Unable to open file");
let mut buffer = [0u8; 8192]; // 8KB buffer

loop {
    let bytes_read = file.read(&mut buffer).expect("Error reading file");
    if bytes_read == 0 {
        break; // End of file
    }

    verifier.update(&buffer[..bytes_read]);
}

// Verify the signature
verifier.finalize().expect("Signature verification failed");
```

Note that the streaming verification mode works with SLH-DSA signatures and pre-hashed Ed25519 signatures (the default Ed25519 mode in newer versions of Minisign), but not with legacy Ed25519 signatures.

If the signature comes after the data, hash the data as you receive it, then check the signature at the end:

```rust
let mut prehasher = public_key.prehasher();
for chunk in chunks {
    prehasher.update(&chunk);
}
let signature = Signature::decode(signature)?;
public_key.verify_prehashed(prehasher, &signature)?;
```

Don't trust the data until `verify_prehashed()` succeeds.

## Running Benchmarks

To run the benchmarks:

```bash
cargo +nightly bench
```

## License

MIT
