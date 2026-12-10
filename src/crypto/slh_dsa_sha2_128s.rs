//! A small, self-contained verification-only SLH-DSA-SHA2-128s implementation
//! (C) Eli Schwartz <eli [dot] jonathan [dot] schwartz [at] gmail [dot] com>, public domain

#![allow(
    non_snake_case,
    non_upper_case_globals
)]

use super::sha256;
use std::convert::TryInto;

const WOTS_HASH:  u8 = 0;
const WOTS_PK:    u8 = 1;
const TREE:       u8 = 2;
const FORS_TREE:  u8 = 3;
const FORS_ROOTS: u8 = 4;

#[derive(Copy, Clone)]
struct ADRSc([u8; 22]);

impl ADRSc {
    #[inline(always)]
    pub fn new() -> Self {
        ADRSc([0u8; 22])
    }

    #[inline(always)]
    pub fn from(other: &Self) -> Self {
        let mut out = ADRSc([0u8; 22]);
        out.0.copy_from_slice(&other.0);
        out
    }
    
    #[inline(always)]
    pub fn setLayerAddress(&mut self, l: u8) {
        self.0[0] = l as u8;
    }

    #[inline(always)]
    pub fn setTreeAddress(&mut self, t: u64) {
        self.0[8] = t as u8;
        self.0[7] = (t >> 8) as u8;
        self.0[6] = (t >> 16) as u8;
        self.0[5] = (t >> 24) as u8;
        self.0[4] = (t >> 32) as u8;
        self.0[3] = (t >> 40) as u8;
        self.0[2] = (t >> 48) as u8;
        self.0[1] = (t >> 56) as u8;
    }

    #[inline(always)]
    pub fn setTypeAndClear(&mut self, Y: u8) {
        self.0[9] = Y;
        self.0[10..].copy_from_slice(&[0u8; 12]);
    }

    #[inline(always)]
    fn store_be(&mut self, offset: usize, x: u32) {
        let addr = &mut self.0[offset..];
        addr[3] = x as u8;
        addr[2] = (x >> 8) as u8;
        addr[1] = (x >> 16) as u8;
        addr[0] = (x >> 24) as u8;
    }

    #[inline(always)]
    fn setKeyPairAddress(&mut self, i: u32) {
        self.store_be(10, i);
    }
    
    #[inline(always)]
    fn setChainAddress(&mut self, i: u32) {
        self.store_be(14, i);
    }
    
    #[inline(always)]
    fn setTreeHeight(&mut self, i: u32) {
        self.store_be(14, i);
    }

    #[inline(always)]
    fn setHashAddress(&mut self, i: u32) {
        self.store_be(18, i);
    }

    #[inline(always)]
    fn setTreeIndex(&mut self, i: u32) {
        self.store_be(18, i);
    }
    
    #[inline(always)]
    fn load_be(&self, offset: usize) -> u32 {
        let addr = &self.0[offset..];
        (addr[3] as u32)
            | (addr[2] as u32) << 8
            | (addr[1] as u32) << 16
            | (addr[0] as u32) << 24
    }

    #[inline(always)]
    fn getKeyPairAddress(&self) -> u32 {
        self.load_be(10)
    }
    
    #[inline(always)]
    fn getTreeIndex(&self) -> u32 {
        self.load_be(18)
    }

    #[inline(always)]
    fn get(&self) -> &[u8; 22] {
        &self.0
    }
}

const n: usize = 16;
const h: usize = 63;
const d: usize = 7;
const h_prime: usize = 9;
const a: usize = 12;
const k: usize = 14;
const lg_w: usize = 4;
const w: usize = 1<<lg_w;
const m: usize = 30;
const sig_len: usize = 7_856;
const len_1: usize = 2*n;
const len_2: usize = 3;
const len: usize = len_1 +  len_2;
const md_len: usize = (k*a+7)/8;
const tmp_idx_tree_len: usize = (h-h_prime+7)/8;
const tmp_idx_leaf_len: usize = (h_prime+7)/8;

fn F(pk_seed: &[u8; n], adrs: &ADRSc, M_1: &[u8; n]) -> [u8; n] {
    let mut hash = sha256::Hash::new();
    hash.update(pk_seed);
    hash.update([0u8; 64-n]);
    hash.update(adrs.get());
    hash.update(M_1);
    hash.finalize()[..n].try_into().unwrap()
}

fn H(pk_seed: &[u8; n], adrs: &ADRSc, M_2: &[u8; n*2]) -> [u8; n] {
    let mut hash = sha256::Hash::new();
    hash.update(pk_seed);
    hash.update([0u8; 64-n]);
    hash.update(adrs.get());
    hash.update(M_2);
    hash.finalize()[..n].try_into().unwrap()
}

fn T_l(pk_seed: &[u8; n], adrs: &ADRSc, M_l: &[u8]) -> [u8; n] {
    let mut hash = sha256::Hash::new();
    hash.update(pk_seed);
    hash.update([0u8; 64-n]);
    hash.update(adrs.get());
    hash.update(M_l);
    hash.finalize()[..n].try_into().unwrap()
}

fn H_msg(R: &[u8; n], pk_seed: &[u8; n], pk_root: &[u8; n], M: &[u8], ctx: &[u8]) -> [u8; m] {
    let mut hash1 = sha256::Hash::new();
    hash1.update(R);
    hash1.update(pk_seed);
    hash1.update(pk_root);
    hash1.update([0u8]);
    hash1.update([ctx.len() as u8]);
    hash1.update(ctx);
    hash1.update(M);

    let mut hash2 = sha256::Hash::new();
    hash2.update(R);
    hash2.update(pk_seed);
    hash2.update(hash1.finalize());
    hash2.update([0; 4]);
    hash2.finalize()[..m].try_into().unwrap()
}

// Algorithms 1, 2, and 3 are not needed by this implementation.

// Algorithm 4:
fn base_2b<const out_len: usize>(X: &[u8], b: usize) -> [usize; out_len] {
    let mut in_ = 0;
    let mut bits = 0;
    let mut total = 0;
    let mut baseb = [0; out_len];
    
    for out in 0..out_len {
        while bits < b {
            total = (total << 8) + (X[in_] as usize);
            in_ += 1;
            bits += 8;
        }
        bits -= b;
        baseb[out] = (total >> bits) & ((1 << b) - 1);
    }
    
    baseb
}

// Algorithm 5
fn chain(X: &[u8; n], i: usize, s: usize, pk_seed: &[u8; n], mut adrs: ADRSc) -> [u8; n] {
    let mut tmp = *X;
    for j in i..i+s {
        adrs.setHashAddress(j as u32);
        tmp = F(&pk_seed, &adrs, &tmp);
    }
    tmp
}

// Algorithms 6 and 7 are not needed for verification.

// Algorithm 8
fn wots_pkFromSig(sig: &[u8; len*n], M: &[u8; n], pk_seed: &[u8; n], mut adrs: ADRSc) -> [u8; n] {
    let mut csum = 0;
    let msg_tmp = base_2b::<len_1>(M, lg_w);
    for i in 0..len_1 {
        csum += w - 1 - msg_tmp[i];
    }
    let mut msg = [0usize; len];
    msg[..len_1].copy_from_slice(&msg_tmp);
    msg[len_1..].copy_from_slice(&base_2b::<len_2>(&[(csum >> 4) as u8, (csum << 4) as u8], lg_w));

    let mut tmp = [0u8; len*n];
    for i in 0..len {
        adrs.setChainAddress(i as u32);
        tmp[i*n..(i+1)*n].copy_from_slice(&chain(sig[i*n..(i+1)*n].try_into().unwrap(), msg[i], w-1-msg[i], pk_seed, adrs));
    }

    let mut wotspk_adrs = ADRSc::from(&adrs);
    wotspk_adrs.setTypeAndClear(WOTS_PK);
    wotspk_adrs.setKeyPairAddress(adrs.getKeyPairAddress());
    T_l(pk_seed, &wotspk_adrs, &tmp)
}

// Algorithms 9 and 10 are not needed for verification.

// Algorithm 11
fn xmss_pkFromSig(idx: u64, SIG_XMSS: &[u8; (len+h_prime)*n], M: &[u8; n], pk_seed: &[u8; n], mut adrs: ADRSc) -> [u8; n] {
    adrs.setTypeAndClear(WOTS_HASH);
    adrs.setKeyPairAddress(idx as u32);
    let sig = &SIG_XMSS[..len*n];
    let AUTH = &SIG_XMSS[len*n..];
    let mut node = wots_pkFromSig(sig.try_into().unwrap(), M, pk_seed, adrs);

    adrs.setTypeAndClear(TREE);
    adrs.setTreeIndex(idx as u32);
    for k_ in 0..h_prime {
        adrs.setTreeHeight((k_+1) as u32);
        adrs.setTreeIndex(adrs.getTreeIndex()>>1);
        let mut input = [0; n*2];
        if (idx >> k_) & 1 == 0 {
            input[..n].copy_from_slice(&node);
            input[n..].copy_from_slice(AUTH[k_*n..(k_+1)*n].try_into().unwrap());
        } else {
            input[n..].copy_from_slice(&node);
            input[..n].copy_from_slice(AUTH[k_*n..(k_+1)*n].try_into().unwrap());
        }
        node =  H(pk_seed, &adrs, &input);
    }
    node
}

// Algorithm 12 is not needed for verification.

// Algorithm 13
fn ht_verify(M: &[u8; n], SIG_HT: &[u8; (h+d*len)*n], pk_seed: &[u8; n], mut idx_tree: u64, mut idx_leaf: u64, pk_root: &[u8; n]) -> bool {
    let mut adrs = ADRSc::new();
    adrs.setTreeAddress(idx_tree);
    let SIG_tmp = &SIG_HT[..(h_prime+len)*n];
    let mut node = xmss_pkFromSig(idx_leaf, SIG_tmp.try_into().unwrap(), M, pk_seed, adrs);

    for j in 1..d {
        idx_leaf = idx_tree & ((1 << h_prime) - 1);
        idx_tree = idx_tree >> h_prime;
        adrs.setLayerAddress(j as u8);
        adrs.setTreeAddress(idx_tree);
        let SIG_tmp = &SIG_HT[j*(h_prime+len)*n..(j+1)*(h_prime+len)*n];
        node = xmss_pkFromSig(idx_leaf, SIG_tmp.try_into().unwrap(), &node, pk_seed, adrs);
    }

    node == *pk_root
}

// Algorithms 14, 15, and 16 are not needed for verification.

// Algorithm 17
fn fors_pkFromSig(SIG_FORS: &[u8; k*(a+1)*n], md: &[u8; md_len], pk_seed: &[u8; n], mut adrs: ADRSc) -> [u8; 16] {
    let indices = base_2b::<k>(md, a);
    let mut root = [0; k*n];
    for i in 0..k {
        let sk = &SIG_FORS[i*(a+1)*n..(i*(a+1)+1)*n];
        adrs.setTreeHeight(0);
        adrs.setTreeIndex(((i<<a) + indices[i]) as u32);
        let mut node = F(pk_seed, &adrs, sk.try_into().unwrap());

        let auth = &SIG_FORS[(i*(a+1)+1)*n..(i+1)*(a+1)*n];
        for j in 0..a {
            adrs.setTreeHeight((j+1) as u32);
            adrs.setTreeIndex(adrs.getTreeIndex()>>1);
            let mut input = [0; n*2];
            if (indices[i] >> j) & 1 == 0 {
                input[..n].copy_from_slice(&node);
                input[n..].copy_from_slice(auth[j*n..(j+1)*n].try_into().unwrap());
            } else {
                input[n..].copy_from_slice(&node);
                input[..n].copy_from_slice(auth[j*n..(j+1)*n].try_into().unwrap());
            }
            node = H(pk_seed, &adrs, &input);
        }

        root[i*n..(i+1)*n].copy_from_slice(&node);
    }
    let mut forspk_adrs = ADRSc::from(&adrs);
    forspk_adrs.setTypeAndClear(FORS_ROOTS);
    forspk_adrs.setKeyPairAddress(adrs.getKeyPairAddress());
    T_l(pk_seed, &forspk_adrs, &root)
}

// Algorithms 18, 19, 21, 22, and 23 are not needed for verification.
// Algorithm 25 is not needed for non-prehash verification.

// Combination of algorithms 20 and 24.
pub fn verify(message: &[u8], context: &[u8], public_key: &[u8], signature: &[u8]) -> bool {
    if context.len() > 255 {
        return false;
    }
    if signature.len() != sig_len || public_key.len() != n*2 {
        return false;
    }
    let mut adrs = ADRSc::new();
    let R = &signature[..n];
    let SIG_FORS = &signature[n..(1+k*(1+a))*n];
    let SIG_HT = &signature[(1+k*(1+a))*n..];
    let pk_seed = &public_key[..n];
    let pk_root = &public_key[n..];

    let digest = H_msg(R.try_into().unwrap(), pk_seed.try_into().unwrap(), pk_root.try_into().unwrap(), message, context);
    let md = &digest[..md_len];
    let mut idx_tree = 0;
    for i in 0..tmp_idx_tree_len {
        idx_tree |= (digest[md_len+i] as u64) << (8*(tmp_idx_tree_len-1-i));
    }
    idx_tree &= (1 << (h-h_prime)) - 1;
    let mut idx_leaf = 0;
    for i in 0..tmp_idx_leaf_len {
        idx_leaf |= (digest[md_len+tmp_idx_tree_len+i] as u64) << (8*(tmp_idx_leaf_len-1-i));
    }
    idx_leaf &= (1 << h_prime) - 1;

    adrs.setTreeAddress(idx_tree);
    adrs.setTypeAndClear(FORS_TREE);
    adrs.setKeyPairAddress(idx_leaf as u32);
    let PK_FORS = fors_pkFromSig(SIG_FORS.try_into().unwrap(), md.try_into().unwrap(), pk_seed.try_into().unwrap(), adrs);
    ht_verify(&PK_FORS, SIG_HT.try_into().unwrap(), pk_seed.try_into().unwrap(), idx_tree, idx_leaf, pk_root.try_into().unwrap())
}
