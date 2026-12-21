//! Post-Quantum LMS-Ascon Hash-Based Signature Verification & Inode Capability Sealing.
//!
//! Reuses `crypto::ascon::{AsconHash256, AsconHash256Hasher, Ascon128}` exclusively
//! (`0 B` new crypto primitives, `#![no_std]`, zero heap allocation):
//! - **Install-Time Tier (Asymmetric Post-Quantum):** `verify_lms_ascon` verifies
//!   `LMS-Ascon (N=16, W=4, P=35, H=1..12)` Winternitz OTS + Merkle signatures —
//!   byte-for-byte compatible with `tools/xfw.py` (`TLV_AUTH_LMS_ASCON = 0x0102`)
//!   and `.pkg` install-time signing.
//! - **Launch-Time Tier (`< 0.3 ms` Symmetric Hardware-Rooted):** `compute_inode_cap_seal`
//!   and `verify_inode_cap_seal` bind granted capabilities and payload digest to
//!   `(MCU_UID || device_key || inode_gen)` via 16-byte `Ascon-128-MAC`.

use crate::ascon::{Ascon128, AsconHash256, AsconHash256Hasher, HASH_SIZE, KEY_SIZE, TAG_SIZE};

/// LMS-Ascon Winternitz parameters (exact match with `tools/xfw.py` §3).
pub const LMS_N: usize = 16;
pub const LMS_W: usize = 4;
pub const LMS_LEN1: usize = 32;
pub const LMS_LEN2: usize = 3;
pub const LMS_P: usize = LMS_LEN1 + LMS_LEN2; // 35 Winternitz chains
pub const LMS_MIN_HEIGHT: u8 = 1;
pub const LMS_MAX_HEIGHT: u8 = 12;
pub const LMS_HDR_LEN: usize = 48;

/// 32-byte post-quantum LMS-Ascon public key (`tree_i[16] || root[16]`, fits in ROM `.rodata`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct LmsPublicKey {
    pub tree_i: [u8; LMS_N],
    pub root: [u8; LMS_N],
}

impl LmsPublicKey {
    pub const fn from_bytes(raw: &[u8; 32]) -> Self {
        let mut tree_i = [0u8; LMS_N];
        let mut root = [0u8; LMS_N];
        let mut i = 0;
        while i < LMS_N {
            tree_i[i] = raw[i];
            root[i] = raw[LMS_N + i];
            i += 1;
        }
        Self { tree_i, root }
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        out[..LMS_N].copy_from_slice(&self.tree_i);
        out[LMS_N..].copy_from_slice(&self.root);
        out
    }

    /// 4-byte key identifier `AsconHash256(tree_i || root)[..4]`.
    pub fn key_id(&self) -> [u8; 4] {
        let d = AsconHash256::hash16(&self.to_bytes());
        [d[0], d[1], d[2], d[3]]
    }
}

/// Verified LMS-Ascon signature metadata returned on success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LmsVerified {
    pub signer: [u8; 4],
    pub leaf_index: u32,
    pub height: u8,
}

#[inline]
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Advance a single WOTS+ chain (`w=4`, `0..=15`) from `start` for `steps` iterations:
/// `cur = AsconHash256("XFW-WOTS" || tree_i || q_le32 || chain_idx_le16 || j_u8 || cur)[..16]`.
pub fn wots_chain(
    tree_i: &[u8; LMS_N],
    q: u32,
    chain_idx: u16,
    start: u8,
    steps: u8,
    val: &[u8; LMS_N],
) -> [u8; LMS_N] {
    let mut cur = *val;
    let mut buf = [0u8; 8 + LMS_N + 4 + 2 + 1 + LMS_N];
    buf[0..8].copy_from_slice(b"XFW-WOTS");
    buf[8..24].copy_from_slice(tree_i);
    buf[24..28].copy_from_slice(&q.to_le_bytes());
    buf[28..30].copy_from_slice(&chain_idx.to_le_bytes());
    let mut j = start;
    let end = start.saturating_add(steps);
    while j < end {
        buf[30] = j;
        buf[31..47].copy_from_slice(&cur);
        cur = AsconHash256::hash16(&buf);
        j += 1;
    }
    cur
}

/// Expand a 16-byte message digest into 32 data nibbles + 3 big-endian checksum nibbles.
fn wots_nibbles(msg16: &[u8; LMS_N]) -> [u8; LMS_P] {
    let mut nibs = [0u8; LMS_P];
    let mut csum: u16 = 0;
    for i in 0..LMS_N {
        let b = msg16[i];
        let hi = (b >> 4) & 0xF;
        let lo = b & 0xF;
        nibs[i * 2] = hi;
        nibs[i * 2 + 1] = lo;
        csum += (15 - hi as u16) + (15 - lo as u16);
    }
    nibs[32] = ((csum >> 8) & 0xF) as u8;
    nibs[33] = ((csum >> 4) & 0xF) as u8;
    nibs[34] = (csum & 0xF) as u8;
    nibs
}

/// Verify a complete post-quantum `LMS-Ascon (N=16, W=4, P=35, H=1..12)` signature payload
/// against a 32-byte `root_digest` and pinned 32-byte `LmsPublicKey` in constant time.
///
/// Wire format (identical to `tools/xfw.py::lms_sign` / `TLV_AUTH_LMS_ASCON`):
/// `[0..4] key_id | [4..8] signer | [8..12] q_le32 | [12] height | [13..16] pad(0)`
/// `| [16..32] tree_i | [32..48] pub_root | [48..48+35*16] sig_chains | [..+H*16] auth_path`
pub fn verify_lms_ascon(
    payload: &[u8],
    root_digest: &[u8; HASH_SIZE],
    pinned_pk: &LmsPublicKey,
) -> Option<LmsVerified> {
    if payload.len() < LMS_HDR_LEN {
        return None;
    }
    let key_id = &payload[0..4];
    let signer = [payload[4], payload[5], payload[6], payload[7]];
    let q = u32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]);
    let height = payload[12];
    if !(LMS_MIN_HEIGHT..=LMS_MAX_HEIGHT).contains(&height) {
        return None;
    }
    let leaves = 1u32 << height;
    if q >= leaves {
        return None;
    }
    let expected_len = LMS_HDR_LEN + LMS_P * LMS_N + (height as usize) * LMS_N;
    if payload.len() != expected_len {
        return None;
    }

    // Constant-time check against pinned ROM/trust-store public key & key_id.
    let embedded_pk = &payload[16..48];
    let pinned_bytes = pinned_pk.to_bytes();
    if !ct_eq(embedded_pk, &pinned_bytes) || !ct_eq(key_id, &pinned_pk.key_id()) {
        return None;
    }

    // Domain-separated message hash:
    // msg16 = H16("XFW-LMS-V1\0" || tree_i || q_le32 || height_u8 || root_digest)
    let mut mh = AsconHash256Hasher::new();
    mh.update(b"XFW-LMS-V1\0");
    mh.update(&pinned_pk.tree_i);
    mh.update(&q.to_le_bytes());
    mh.update(&[height]);
    mh.update(root_digest);
    let msg16 = mh.finalize_16();
    let nibs = wots_nibbles(&msg16);

    // Reconstruct WOTS+ leaf public key by streaming all 35 completed chains into AsconHash256.
    let mut lh = AsconHash256Hasher::new();
    lh.update(b"XFW-LEAF");
    lh.update(&pinned_pk.tree_i);
    lh.update(&q.to_le_bytes());
    let mut off = LMS_HDR_LEN;
    for i in 0..LMS_P {
        let mut sig_i = [0u8; LMS_N];
        sig_i.copy_from_slice(&payload[off..off + LMS_N]);
        off += LMS_N;
        let a = nibs[i];
        let pk_i = wots_chain(&pinned_pk.tree_i, q, i as u16, a, 15 - a, &sig_i);
        lh.update(&pk_i);
    }
    let mut cur = lh.finalize_16();

    // Climb the Merkle authentication path to the root.
    let mut node = leaves + q;
    let mut node_buf = [0u8; 8 + LMS_N + 4 + LMS_N * 2];
    node_buf[0..8].copy_from_slice(b"XFW-NODE");
    node_buf[8..24].copy_from_slice(&pinned_pk.tree_i);
    for _ in 0..height {
        let sib = &payload[off..off + LMS_N];
        off += LMS_N;
        let parent = node >> 1;
        node_buf[24..28].copy_from_slice(&parent.to_le_bytes());
        if (node & 1) != 0 {
            node_buf[28..44].copy_from_slice(sib);
            node_buf[44..60].copy_from_slice(&cur);
        } else {
            node_buf[28..44].copy_from_slice(&cur);
            node_buf[44..60].copy_from_slice(sib);
        }
        cur = AsconHash256::hash16(&node_buf);
        node = parent;
    }

    if ct_eq(&cur, &pinned_pk.root) {
        Some(LmsVerified {
            signer,
            leaf_index: q,
            height,
        })
    } else {
        None
    }
}

/// Compute the 16-byte `Ascon-128-MAC` capability seal stored with a KernFS `Inode`
/// for `< 0.3 ms` launch-time verification without re-running full LMS-Ascon.
pub fn compute_inode_cap_seal(
    mcu_uid: &[u8; 12],
    device_key: &[u8; KEY_SIZE],
    inode_gen: u32,
    caps_mask: u32,
    code_hash: &[u8; HASH_SIZE],
) -> [u8; TAG_SIZE] {
    let mut nonce = [0u8; 16];
    nonce[..12].copy_from_slice(mcu_uid);
    nonce[12..16].copy_from_slice(&inode_gen.to_le_bytes());

    let mut aad = [0u8; 4 + HASH_SIZE];
    aad[..4].copy_from_slice(&caps_mask.to_le_bytes());
    aad[4..].copy_from_slice(code_hash);

    Ascon128::new(*device_key).compute_mac(&nonce, &aad, &[])
}

/// Constant-time verification of a 16-byte `Inode` capability seal.
pub fn verify_inode_cap_seal(
    mcu_uid: &[u8; 12],
    device_key: &[u8; KEY_SIZE],
    inode_gen: u32,
    caps_mask: u32,
    code_hash: &[u8; HASH_SIZE],
    expected_tag: &[u8; TAG_SIZE],
) -> bool {
    let mut nonce = [0u8; 16];
    nonce[..12].copy_from_slice(mcu_uid);
    nonce[12..16].copy_from_slice(&inode_gen.to_le_bytes());

    let mut aad = [0u8; 4 + HASH_SIZE];
    aad[..4].copy_from_slice(&caps_mask.to_le_bytes());
    aad[4..].copy_from_slice(code_hash);

    Ascon128::new(*device_key)
        .verify_mac(&nonce, &aad, &[], expected_tag)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_leaf_pk(seed: &[u8; 32], tree_i: &[u8; LMS_N], q: u32) -> [u8; LMS_N] {
        let mut lh = AsconHash256Hasher::new();
        lh.update(b"XFW-LEAF");
        lh.update(tree_i);
        lh.update(&q.to_le_bytes());
        for i in 0..LMS_P {
            let mut sk_h = AsconHash256Hasher::new();
            sk_h.update(b"XFW-SK00");
            sk_h.update(seed);
            sk_h.update(tree_i);
            sk_h.update(&q.to_le_bytes());
            sk_h.update(&(i as u16).to_le_bytes());
            let sk_i = sk_h.finalize_16();
            let pk_i = wots_chain(tree_i, q, i as u16, 0, 15, &sk_i);
            lh.update(&pk_i);
        }
        lh.finalize_16()
    }

    #[test]
    fn lms_ascon_full_wots_merkle_sign_verify_roundtrip() {
        let seed = [0x42u8; 32];
        let tree_i = [0x13u8; LMS_N];
        let height: u8 = 2; // 4 leaves
        let leaves = 1usize << height;
        let mut tree = [[0u8; LMS_N]; 8];
        for q in 0..leaves {
            tree[leaves + q] = test_leaf_pk(&seed, &tree_i, q as u32);
        }
        for node in (1..leaves).rev() {
            let mut nh = AsconHash256Hasher::new();
            nh.update(b"XFW-NODE");
            nh.update(&tree_i);
            nh.update(&(node as u32).to_le_bytes());
            nh.update(&tree[node * 2]);
            nh.update(&tree[node * 2 + 1]);
            tree[node] = nh.finalize_16();
        }
        let pk = LmsPublicKey {
            tree_i,
            root: tree[1],
        };

        let digest = AsconHash256::hash(b"farad-xfw-v1-test-payload");
        let q: u32 = 2;
        let mut mh = AsconHash256Hasher::new();
        mh.update(b"XFW-LMS-V1\0");
        mh.update(&tree_i);
        mh.update(&q.to_le_bytes());
        mh.update(&[height]);
        mh.update(&digest);
        let msg16 = mh.finalize_16();
        let nibs = wots_nibbles(&msg16);

        let mut payload = [0u8; LMS_HDR_LEN + LMS_P * LMS_N + 2 * LMS_N];
        payload[0..4].copy_from_slice(&pk.key_id());
        payload[4..8].copy_from_slice(b"krel");
        payload[8..12].copy_from_slice(&q.to_le_bytes());
        payload[12] = height;
        payload[16..32].copy_from_slice(&tree_i);
        payload[32..48].copy_from_slice(&pk.root);

        let mut off = LMS_HDR_LEN;
        for i in 0..LMS_P {
            let mut sk_h = AsconHash256Hasher::new();
            sk_h.update(b"XFW-SK00");
            sk_h.update(&seed);
            sk_h.update(&tree_i);
            sk_h.update(&q.to_le_bytes());
            sk_h.update(&(i as u16).to_le_bytes());
            let sk_i = sk_h.finalize_16();
            let sig_i = wots_chain(&tree_i, q, i as u16, 0, nibs[i], &sk_i);
            payload[off..off + LMS_N].copy_from_slice(&sig_i);
            off += LMS_N;
        }
        let mut node = leaves + q as usize;
        for _ in 0..height {
            payload[off..off + LMS_N].copy_from_slice(&tree[node ^ 1]);
            off += LMS_N;
            node >>= 1;
        }

        let v = verify_lms_ascon(&payload, &digest, &pk).expect("valid LMS-Ascon signature");
        assert_eq!(v.signer, *b"krel");
        assert_eq!(v.leaf_index, 2);
        assert_eq!(v.height, 2);

        // Tamper 1 bit in digest -> MUST reject
        let mut bad_digest = digest;
        bad_digest[0] ^= 1;
        assert!(verify_lms_ascon(&payload, &bad_digest, &pk).is_none());

        // Tamper 1 bit in WOTS chain -> MUST reject
        let mut bad_payload = payload;
        bad_payload[LMS_HDR_LEN + 5] ^= 0x80;
        assert!(verify_lms_ascon(&bad_payload, &digest, &pk).is_none());

        // Wrong pinned key -> MUST reject
        let mut wrong_pk = pk;
        wrong_pk.root[0] ^= 1;
        assert!(verify_lms_ascon(&payload, &digest, &wrong_pk).is_none());
    }

    #[test]
    fn inode_cap_seal_roundtrip_and_tamper_rejection() {
        let uid = [0xAA; 12];
        let key = [0x55; 16];
        let digest = AsconHash256::hash(b"kern-system-pkg");
        let seal = compute_inode_cap_seal(&uid, &key, 7, 0x0003_0001, &digest);
        assert!(verify_inode_cap_seal(
            &uid,
            &key,
            7,
            0x0003_0001,
            &digest,
            &seal
        ));
        assert!(!verify_inode_cap_seal(
            &uid,
            &key,
            8,
            0x0003_0001,
            &digest,
            &seal
        ));
        assert!(!verify_inode_cap_seal(
            &uid,
            &key,
            7,
            0x0003_0003,
            &digest,
            &seal
        ));
    }
}
