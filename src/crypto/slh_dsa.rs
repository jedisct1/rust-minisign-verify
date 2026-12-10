use super::sha256::compress256;
use super::sha256::Hash as Sha256;

const N: usize = 16;
const LAYERS: usize = 7;
const XMSS_HEIGHT: u32 = 9;
const FORS_TREES: usize = 14;
const FORS_HEIGHT: u32 = 12;
const WOTS_CHAINS: usize = 35;
const WOTS_MAX: u32 = 15;
const CONTEXT_MAX_BYTES: usize = 255;

const FORS_SIG_BYTES: usize = (1 + FORS_HEIGHT as usize) * N;
const XMSS_SIG_BYTES: usize = (WOTS_CHAINS + XMSS_HEIGHT as usize) * N;
const HT_SIG_OFFSET: usize = N + FORS_TREES * FORS_SIG_BYTES;
const XMSS_LEAF_MASK: u64 = (1 << XMSS_HEIGHT) - 1;
const TREE_MASK: u64 = (1 << ((LAYERS - 1) * XMSS_HEIGHT as usize)) - 1;

const PUBLICKEY_BYTES: usize = 2 * N;
pub(crate) const SIGNATURE_BYTES: usize = HT_SIG_OFFSET + LAYERS * XMSS_SIG_BYTES;

const ADRS_WOTS_HASH: u8 = 0;
const ADRS_WOTS_PK: u8 = 1;
const ADRS_TREE: u8 = 2;
const ADRS_FORS_TREE: u8 = 3;
const ADRS_FORS_ROOTS: u8 = 4;

const SHA256_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

#[derive(Clone, Copy)]
struct Address([u8; 14]); // ADRS without its last two fields, which thash() takes separately.

impl Address {
    fn new(layer: usize, tree: u64) -> Self {
        let mut adrs = [0u8; 14];
        adrs[0] = layer as u8;
        adrs[1..9].copy_from_slice(&tree.to_be_bytes());
        Address(adrs)
    }

    fn with_type(&self, kind: u8, key_pair: u32) -> Self {
        let mut adrs = self.0;
        adrs[9] = kind;
        adrs[10..14].copy_from_slice(&key_pair.to_be_bytes());
        Address(adrs)
    }
}

struct Hasher {
    seeded: [u32; 8],
    blocks: [[u8; 64]; 10],
}

impl Hasher {
    // Every thash() call starts with the same PK.seed block, so it's compressed only once.
    fn new(pk_seed: &[u8]) -> Self {
        let mut blocks = [[0u8; 64]; 10];
        blocks[0][..N].copy_from_slice(pk_seed);
        let mut seeded = SHA256_IV;
        compress256(&mut seeded, &blocks[..1]);
        Hasher { seeded, blocks }
    }

    fn thash(&mut self, adrs: &Address, word1: u32, word2: u32, input: &[&[u8]]) -> [u8; N] {
        let buf = self.blocks.as_flattened_mut();
        buf[..14].copy_from_slice(&adrs.0);
        buf[14..18].copy_from_slice(&word1.to_be_bytes());
        buf[18..22].copy_from_slice(&word2.to_be_bytes());
        let mut len = 22;
        for part in input {
            buf[len..len + part.len()].copy_from_slice(part);
            len += part.len();
        }
        let end = (len + 9).div_ceil(64) * 64;
        buf[len] = 0x80;
        buf[len + 1..end - 8].fill(0);
        buf[end - 8..end].copy_from_slice(&((64 + len as u64) * 8).to_be_bytes());
        let mut state = self.seeded;
        compress256(&mut state, &self.blocks[..end / 64]);
        let mut out = [0u8; N];
        for i in 0..N / 4 {
            out[4 * i..4 * i + 4].copy_from_slice(&state[i].to_be_bytes());
        }
        out
    }
}

struct State {
    hasher: Hasher,
    chains: [[u8; N]; WOTS_CHAINS],
    roots: [[u8; N]; FORS_TREES],
}

impl State {
    fn new(pk_seed: &[u8]) -> Self {
        State {
            hasher: Hasher::new(pk_seed),
            chains: [[0; N]; WOTS_CHAINS],
            roots: [[0; N]; FORS_TREES],
        }
    }

    // `self.chains` must already hold each chain's value at its `start` step.
    fn wots_public_key(
        &mut self,
        base: &Address,
        key_pair: u32,
        start: &[u32; WOTS_CHAINS],
    ) -> [u8; N] {
        let adrs = base.with_type(ADRS_WOTS_HASH, key_pair);
        // Stepping all chains together lets the CPU overlap independent hashes.
        for step in 0..WOTS_MAX {
            for (i, node) in self.chains.iter_mut().enumerate() {
                if step >= start[i] {
                    *node = self.hasher.thash(&adrs, i as u32, step, &[&node[..]]);
                }
            }
        }
        let adrs = base.with_type(ADRS_WOTS_PK, key_pair);
        self.hasher
            .thash(&adrs, 0, 0, &[self.chains.as_flattened()])
    }
}

fn root_from_path(
    hasher: &mut Hasher,
    mut node: [u8; N],
    adrs: &Address,
    mut index: u32,
    auth: &[u8],
) -> [u8; N] {
    for z in 0..auth.len() / N {
        let sibling = &auth[z * N..(z + 1) * N];
        let (left, right): (&[u8], &[u8]) = if index & 1 == 1 {
            (sibling, &node)
        } else {
            (&node, sibling)
        };
        index >>= 1;
        node = hasher.thash(adrs, z as u32 + 1, index, &[left, right]);
    }
    node
}

fn wots_digits(node: &[u8; N]) -> [u32; WOTS_CHAINS] {
    let mut digits = [0u32; WOTS_CHAINS];
    let mut checksum = 0u32;
    for (i, &b) in node.iter().enumerate() {
        digits[2 * i] = (b >> 4) as u32;
        digits[2 * i + 1] = (b & 0x0f) as u32;
        checksum += 2 * WOTS_MAX - digits[2 * i] - digits[2 * i + 1];
    }
    digits[2 * N] = (checksum >> 8) & 0x0f;
    digits[2 * N + 1] = (checksum >> 4) & 0x0f;
    digits[2 * N + 2] = checksum & 0x0f;
    digits
}

fn with_message(h: Sha256, ctx: &[u8], msg: &[u8]) -> Sha256 {
    h.chain_update([0, ctx.len() as u8])
        .chain_update(ctx)
        .chain_update(msg)
}

// H_msg ends with MGF1, but a single block covers the 30 bytes we need.
fn select_keys(r: &[u8], pk: &[u8], ctx: &[u8], msg: &[u8]) -> ([u32; FORS_TREES], u64, u32) {
    let inner = with_message(Sha256::new().chain_update(r).chain_update(pk), ctx, msg).finalize();
    let digest = Sha256::new()
        .chain_update(r)
        .chain_update(&pk[..N])
        .chain_update(inner)
        .chain_update([0u8; 4])
        .finalize();
    let mut fors_leaves = [0u32; FORS_TREES];
    for i in (0..FORS_TREES).step_by(2) {
        let b = &digest[i / 2 * 3..];
        fors_leaves[i] = (i as u32) << FORS_HEIGHT | (b[0] as u32) << 4 | (b[1] as u32) >> 4;
        fors_leaves[i + 1] =
            (i as u32 + 1) << FORS_HEIGHT | ((b[1] & 0x0f) as u32) << 8 | b[2] as u32;
    }
    let mut tree = [0u8; 8];
    tree.copy_from_slice(&digest[20..28]);
    let tree = u64::from_be_bytes(tree) & TREE_MASK;
    let key_pair = (u16::from_be_bytes([digest[28], digest[29]]) as u64 & XMSS_LEAF_MASK) as u32;
    (fors_leaves, tree, key_pair)
}

pub fn verify(pk: &[u8; PUBLICKEY_BYTES], msg: &[u8], ctx: &[u8], sig: &[u8]) -> bool {
    if sig.len() != SIGNATURE_BYTES || ctx.len() > CONTEXT_MAX_BYTES {
        return false;
    }
    let mut s = State::new(&pk[..N]);
    let (fors_leaves, mut tree, mut key_pair) = select_keys(&sig[..N], pk, ctx, msg);

    let adrs = Address::new(0, tree);
    let tree_adrs = adrs.with_type(ADRS_FORS_TREE, key_pair);
    for (i, &leaf) in fors_leaves.iter().enumerate() {
        let tree_sig = &sig[N + i * FORS_SIG_BYTES..N + (i + 1) * FORS_SIG_BYTES];
        let leaf_node = s.hasher.thash(&tree_adrs, 0, leaf, &[&tree_sig[..N]]);
        s.roots[i] = root_from_path(&mut s.hasher, leaf_node, &tree_adrs, leaf, &tree_sig[N..]);
    }
    let roots_adrs = adrs.with_type(ADRS_FORS_ROOTS, key_pair);
    let mut node = s.hasher.thash(&roots_adrs, 0, 0, &[s.roots.as_flattened()]);

    for layer in 0..LAYERS {
        let layer_sig = &sig[HT_SIG_OFFSET + layer * XMSS_SIG_BYTES..][..XMSS_SIG_BYTES];
        let adrs = Address::new(layer, tree);
        let digits = wots_digits(&node);
        s.chains
            .as_flattened_mut()
            .copy_from_slice(&layer_sig[..WOTS_CHAINS * N]);
        node = s.wots_public_key(&adrs, key_pair, &digits);
        let tree_adrs = adrs.with_type(ADRS_TREE, 0);
        node = root_from_path(
            &mut s.hasher,
            node,
            &tree_adrs,
            key_pair,
            &layer_sig[WOTS_CHAINS * N..],
        );
        key_pair = (tree & XMSS_LEAF_MASK) as u32;
        tree >>= XMSS_HEIGHT;
    }
    node[..] == pk[N..] // All public data, so no need for a constant-time comparison
}

#[cfg(test)]
mod tests {
    use std::convert::TryInto;

    use super::*;

    struct Case {
        id: String,
        valid: bool,
        pk: [u8; PUBLICKEY_BYTES],
        msg: Vec<u8>,
        ctx: Vec<u8>,
        sig: Vec<u8>,
    }

    fn acvp_cases() -> Vec<Case> {
        include_str!("../testvectors/acvp-sigver.txt")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .map(|line| {
                let fields: Vec<&str> = line.split(' ').collect();
                let field = |i: usize| -> Vec<u8> {
                    let hex = if fields[i] == "-" { "" } else { fields[i] };
                    (0..hex.len())
                        .step_by(2)
                        .map(|j| u8::from_str_radix(&hex[j..j + 2], 16).unwrap())
                        .collect()
                };
                Case {
                    id: fields[0].to_string(),
                    valid: fields[1] == "1",
                    pk: field(2)[..].try_into().unwrap(),
                    msg: field(3),
                    ctx: field(4),
                    sig: field(5),
                }
            })
            .collect()
    }

    #[test]
    fn acvp_sigver() {
        let cases = acvp_cases();
        assert_eq!(cases.len(), 3);
        for c in cases {
            assert_eq!(
                verify(&c.pk, &c.msg, &c.ctx, &c.sig),
                c.valid,
                "tcId {}",
                c.id
            );
        }
    }

    #[test]
    fn tampered_inputs_are_rejected() {
        let c = acvp_cases().into_iter().find(|c| c.id == "258").unwrap();

        let mut msg = c.msg.clone();
        msg[0] ^= 1;
        assert!(!verify(&c.pk, &msg, &c.ctx, &c.sig));
        assert!(!verify(&c.pk, &c.msg, &[], &c.sig));

        // The context length is stored in a single byte.
        // Without the length check, this 472-byte context would pass for the original 216-byte one.
        let long_ctx = [&c.ctx[..], &c.msg[..256]].concat();
        assert!(!verify(&c.pk, &c.msg[256..], &long_ctx, &c.sig));

        let mut pk = c.pk;
        pk[PUBLICKEY_BYTES - 1] ^= 1;
        assert!(!verify(&pk, &c.msg, &c.ctx, &c.sig));

        assert!(!verify(&c.pk, &c.msg, &c.ctx, &c.sig[1..]));
        assert!(!verify(&c.pk, &c.msg, &c.ctx, &[&c.sig[..], &[0]].concat()));

        for i in [0, N, 2 * N, HT_SIG_OFFSET, SIGNATURE_BYTES - 1] {
            let mut sig = c.sig.clone();
            sig[i] ^= 1;
            assert!(!verify(&c.pk, &c.msg, &c.ctx, &sig), "offset {}", i);
        }
    }
}
