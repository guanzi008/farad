//! Flat 6-slot orthogonal RF resource claim table (`96 B` SRAM).
//!
//! Replaces manual multi-level lock stacks: each hardware resource domain (`RfRes`)
//! resolves its winner directly from active claims, giving automatic preemption,
//! zero-bookkeeping restoration, concurrent multi-tuner/decoder operation, and
//! 1-line atomic teardown on process exit or serial disconnect.

use super::channel::VfoSlot;

/// Identity of any actor requesting RF or audio resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub enum Actor {
    /// Kernel subsystem (`0=Watch`, `1=Input`, `2=Fsk`, `3=Tone`, `4=Power`).
    Kernel(u8),
    /// Loaded `.pkg` application process ID (`1..=254`).
    Proc(u8),
    /// RigWire serial transport port ID (`0=UsbCdc`, `1=Uart0`, `3=Ble`).
    Wire(u8),
}

impl Actor {
    pub const WATCH: Self = Self::Kernel(0);
    pub const INPUT: Self = Self::Kernel(1);
    pub const FSK: Self = Self::Kernel(2);
    pub const TONE: Self = Self::Kernel(3);
    pub const POWER: Self = Self::Kernel(4);

    #[inline(always)]
    pub const fn tag_u32(self) -> u32 {
        match self {
            Self::Kernel(k) => u32::from_be_bytes([b'K', b'R', b'N', k]),
            Self::Proc(p) => u32::from_be_bytes([b'K', b'R', b'X', p]),
            Self::Wire(w) => u32::from_be_bytes([b'W', b'I', b'R', w]),
        }
    }
}

/// Priority tiers for resource arbitration.
pub mod tier {
    pub const IDLE: u8 = 0;
    pub const BG: u8 = 10;
    pub const SVC: u8 = 20;
    pub const FG: u8 = 30;
    pub const EXCL: u8 = 40;
    pub const SAFE: u8 = 50;
}

/// Orthogonal 16-bit hardware resource bitmask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct RfRes(pub u16);

impl RfRes {
    pub const NONE: Self = Self(0);
    pub const VFO_A: Self = Self(1 << 0);
    pub const VFO_B: Self = Self(1 << 1);
    pub const VFO_C: Self = Self(1 << 2);
    pub const TX: Self = Self(1 << 3);
    pub const SPK: Self = Self(1 << 4);
    pub const FSK: Self = Self(1 << 5);
    pub const HF: Self = Self(1 << 6);
    pub const AUX: Self = Self(1 << 7);
    pub const FM: Self = Self(1 << 8);
    pub const MIC: Self = Self(1 << 9);
    pub const SCAN: Self = Self(1 << 10);
    pub const SPEC: Self = Self(1 << 11);
    pub const VERNIER: Self = Self(1 << 12);
    pub const LOOPBACK: Self = Self(1 << 13);
    pub const ADC_TAP: Self = Self(1 << 14);
    pub const BUS: Self = Self(1 << 15);
    pub const PRIMARY: Self = Self(Self::VFO_A.0 | Self::VFO_B.0 | Self::VFO_C.0);

    #[inline(always)]
    pub const fn for_slot(slot: VfoSlot) -> Self {
        match slot {
            VfoSlot::VfoA => Self::VFO_A,
            VfoSlot::VfoB => Self::VFO_B,
            _ => Self::VFO_C,
        }
    }

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline(always)]
    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }
}

/// Claim modifier flags.
pub mod claim_flags {
    pub const NONE: u8 = 0;
    /// Mute speaker audio while this claim wins `SPK`.
    pub const MUTE_SPK: u8 = 1 << 0;
    /// Incoming voice carrier may override speaker mute while active.
    pub const VOICE_OVERRIDE: u8 = 1 << 1;
    /// Shared read-only tap (does not conflict with other `SHARED` holders).
    pub const SHARED: u8 = 1 << 2;
}

/// Declarative intent carried by an active claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ClaimIntent {
    None = 0,
    HoldSlot = 1,
    Sweep = 2,
    FskListen = 3,
    Tx = 4,
    AuxFm = 5,
    AuxHf = 6,
    AudioTap = 7,
    Bench = 8,
}

/// Single active resource lease (`12 B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Claim {
    pub actor: Actor,
    pub tier: u8,
    pub slot: u8,
    pub intent: ClaimIntent,
    pub flags: u8,
    pub res: RfRes,
    /// Deadman lease countdown in ms (`0` = empty slot, `u16::MAX` = permanent).
    pub ttl_ms: u16,
}

impl Claim {
    pub const EMPTY: Self = Self {
        actor: Actor::WATCH,
        tier: tier::IDLE,
        slot: 0,
        intent: ClaimIntent::None,
        flags: 0,
        res: RfRes::NONE,
        ttl_ms: 0,
    };

    #[inline(always)]
    pub const fn is_active(&self) -> bool {
        self.ttl_ms != 0 && self.tier > tier::IDLE
    }

    #[inline(always)]
    pub const fn vfo_slot(&self) -> VfoSlot {
        match self.slot {
            1 => VfoSlot::VfoB,
            2 => VfoSlot::VfoC,
            _ => VfoSlot::VfoA,
        }
    }
}

/// Fixed 6-entry flat claim table (`72 B` SRAM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimTable {
    entries: [Claim; 6],
}

impl ClaimTable {
    pub const fn new() -> Self {
        Self {
            entries: [Claim::EMPTY; 6],
        }
    }

    /// Number of currently active claims.
    pub fn count(&self) -> u8 {
        let mut n = 0u8;
        for c in &self.entries {
            if c.is_active() {
                n += 1;
            }
        }
        n
    }

    /// True if any claim is active.
    #[inline(always)]
    pub fn has_any(&self) -> bool {
        self.entries.iter().any(Claim::is_active)
    }

    /// Return the highest-tier active claim overlapping `res`.
    pub fn winner(&self, res: RfRes) -> Option<&Claim> {
        let mut best: Option<&Claim> = None;
        for c in &self.entries {
            if !c.is_active() || !c.res.intersects(res) {
                continue;
            }
            if best.is_none_or(|b| c.tier > b.tier) {
                best = Some(c);
            }
        }
        best
    }

    /// True if another actor holds `res` at a tier that blocks `actor` at `req_tier`.
    pub fn is_blocked(&self, actor: Actor, req_tier: u8, res: RfRes, shared: bool) -> bool {
        for c in &self.entries {
            if !c.is_active() || c.actor == actor || !c.res.intersects(res) {
                continue;
            }
            if shared && (c.flags & claim_flags::SHARED) != 0 {
                continue;
            }
            if c.tier >= req_tier {
                return true;
            }
        }
        false
    }

    /// Acquire or update a claim for `actor`. Fails if a higher-or-equal tier actor blocks `res`.
    pub fn acquire(
        &mut self,
        actor: Actor,
        req_tier: u8,
        res: RfRes,
        slot: VfoSlot,
        intent: ClaimIntent,
        ttl_ms: u16,
        flags: u8,
    ) -> bool {
        if req_tier == tier::IDLE || ttl_ms == 0 || res.0 == 0 {
            return false;
        }
        let shared = (flags & claim_flags::SHARED) != 0;
        if self.is_blocked(actor, req_tier, res, shared) {
            return false;
        }

        let new_claim = Claim {
            actor,
            tier: req_tier,
            slot: slot.index() as u8,
            intent,
            flags,
            res,
            ttl_ms,
        };

        // 1. Update existing claim for same actor + intent in place.
        for c in &mut self.entries {
            if c.is_active() && c.actor == actor && c.intent == intent {
                *c = new_claim;
                return true;
            }
        }

        // 2. Place in first empty slot.
        for c in &mut self.entries {
            if !c.is_active() {
                *c = new_claim;
                return true;
            }
        }

        // 3. Evict lowest-tier entry strictly below `req_tier`.
        let mut victim: Option<usize> = None;
        for (i, c) in self.entries.iter().enumerate() {
            if c.tier < req_tier && victim.is_none_or(|v| c.tier < self.entries[v].tier) {
                victim = Some(i);
            }
        }
        if let Some(i) = victim {
            self.entries[i] = new_claim;
            true
        } else {
            false
        }
    }

    /// Renew TTL for all active claims owned by `actor`.
    pub fn renew(&mut self, actor: Actor, ttl_ms: u16) -> bool {
        let mut updated = false;
        for c in &mut self.entries {
            if c.is_active() && c.actor == actor {
                c.ttl_ms = ttl_ms;
                updated = true;
            }
        }
        updated
    }

    /// Atomically revoke every claim owned by `actor` (process exit, crash, or link drop).
    pub fn revoke(&mut self, actor: Actor) -> bool {
        let mut removed = false;
        for c in &mut self.entries {
            if c.is_active() && c.actor == actor {
                *c = Claim::EMPTY;
                removed = true;
            }
        }
        removed
    }

    /// Atomically revoke every claim with the given `intent` (e.g. `ClaimIntent::Tx` on TX stop).
    pub fn revoke_intent(&mut self, intent: ClaimIntent) -> bool {
        let mut removed = false;
        for c in &mut self.entries {
            if c.is_active() && c.intent == intent {
                *c = Claim::EMPTY;
                removed = true;
            }
        }
        removed
    }

    /// Advance finite deadman TTLs by `dt_ms`; returns `true` if any claim expired.
    pub fn tick(&mut self, dt_ms: u16) -> bool {
        let mut expired = false;
        for c in &mut self.entries {
            if !c.is_active() || c.ttl_ms == u16::MAX {
                continue;
            }
            c.ttl_ms = c.ttl_ms.saturating_sub(dt_ms);
            if c.ttl_ms == 0 {
                *c = Claim::EMPTY;
                expired = true;
            }
        }
        expired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orthogonal_concurrency_and_preemption_restore() {
        let mut t = ClaimTable::new();
        assert!(t.acquire(
            Actor::FSK,
            tier::SVC,
            RfRes::VFO_B.union(RfRes::FSK).union(RfRes::SPK),
            VfoSlot::VfoB,
            ClaimIntent::FskListen,
            1000,
            claim_flags::MUTE_SPK,
        ));
        // Concurrent FM receiver on disjoint resource succeeds!
        assert!(t.acquire(
            Actor::Proc(2),
            tier::SVC,
            RfRes::FM,
            VfoSlot::VfoA,
            ClaimIntent::AuxFm,
            2000,
            0,
        ));
        assert_eq!(t.count(), 2);

        // Higher-tier PTT preempts PRIMARY + TX + SPK without losing FSK underneath.
        assert!(t.acquire(
            Actor::INPUT,
            tier::EXCL,
            RfRes::PRIMARY.union(RfRes::TX).union(RfRes::SPK),
            VfoSlot::VfoA,
            ClaimIntent::Tx,
            5000,
            0,
        ));
        assert_eq!(t.winner(RfRes::TX).unwrap().actor, Actor::INPUT);
        assert_eq!(t.winner(RfRes::PRIMARY).unwrap().actor, Actor::INPUT);

        // Revoking PTT automatically restores FSK as winner on VFO_B + SPK!
        assert!(t.revoke(Actor::INPUT));
        assert_eq!(t.winner(RfRes::PRIMARY).unwrap().actor, Actor::FSK);
        assert_eq!(t.winner(RfRes::FM).unwrap().actor, Actor::Proc(2));

        // Deadman TTL expiry cleans up automatically.
        assert!(!t.tick(500));
        assert!(t.tick(500));
        assert!(t.winner(RfRes::PRIMARY).is_none());
        assert_eq!(t.winner(RfRes::FM).unwrap().actor, Actor::Proc(2));
    }
}
