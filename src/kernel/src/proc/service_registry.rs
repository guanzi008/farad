//! Uniform Capability & Service Registry (KRX-ABI 2.5.0 Chapter 8).
//!
//! Implements the three-tier service and capability binding broker:
//! 1. Preferred provider (`PIN_PROVIDER`)
//! 2. Kernel primitive registry (`0x0001..=0x000D`)
//! 3. Dynamic package service registry (`0x0100+` published by `.svc`/`.dmn`/`.app` actors)

use super::Pid;

/// Maximum number of concurrently registered dynamic service interfaces.
pub const MAX_REGISTERED_SERVICES: usize = 8;

/// Published service interface entry in the kernel Service Registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceEntry {
    pub interface_id: u16,
    pub abi_version: u16,
    pub provider_pid: Pid,
    pub vtable_ptr: usize,
    pub pinned: bool,
    pub client_count: u8,
}

impl ServiceEntry {
    pub const fn empty() -> Self {
        Self {
            interface_id: 0,
            abi_version: 0,
            provider_pid: Pid(0),
            vtable_ptr: 0,
            pinned: false,
            client_count: 0,
        }
    }

    #[inline(always)]
    pub const fn is_active(&self) -> bool {
        self.interface_id != 0 && self.vtable_ptr != 0
    }
}

/// Zero-allocation Service Registry for package-provided and pinned capability interfaces.
pub struct ServiceRegistry<const N: usize = MAX_REGISTERED_SERVICES> {
    pub entries: [ServiceEntry; N],
}

impl<const N: usize> Default for ServiceRegistry<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ServiceRegistry<N> {
    pub const fn new() -> Self {
        Self {
            entries: [const { ServiceEntry::empty() }; N],
        }
    }

    /// Publish or update a service interface vtable in the registry.
    pub fn register(
        &mut self,
        interface_id: u16,
        abi_version: u16,
        provider_pid: Pid,
        vtable_ptr: usize,
        pinned: bool,
    ) -> bool {
        if interface_id == 0 || vtable_ptr == 0 {
            return false;
        }
        // Update existing entry if matching interface_id (and not pinned by another provider unless pinned=true)
        for slot in self.entries.iter_mut() {
            if slot.interface_id == interface_id {
                if slot.pinned && !pinned && slot.provider_pid != provider_pid {
                    return false;
                }
                slot.abi_version = abi_version;
                slot.provider_pid = provider_pid;
                slot.vtable_ptr = vtable_ptr;
                slot.pinned = pinned;
                return true;
            }
        }
        // Allocate free slot
        for slot in self.entries.iter_mut() {
            if !slot.is_active() {
                *slot = ServiceEntry {
                    interface_id,
                    abi_version,
                    provider_pid,
                    vtable_ptr,
                    pinned,
                    client_count: 0,
                };
                return true;
            }
        }
        false
    }

    fn find_slot_idx(&self, interface_id: u16, min_abi: u16) -> Option<usize> {
        let mut fallback: Option<usize> = None;
        for (idx, slot) in self.entries.iter().enumerate() {
            if slot.is_active() && slot.interface_id == interface_id && slot.abi_version >= min_abi
            {
                if slot.pinned {
                    return Some(idx);
                }
                if fallback.is_none() {
                    fallback = Some(idx);
                }
            }
        }
        fallback
    }

    /// Zero-overhead read-only lookup for hot kernel hook dispatch (returns `(provider_pid, fn_ptr)`).
    pub fn peek_entry(&self, interface_id: u16) -> Option<(Pid, usize)> {
        let slot = &self.entries[self.find_slot_idx(interface_id, 0)?];
        Some((slot.provider_pid, slot.vtable_ptr))
    }

    /// Resolve an interface by `interface_id` and minimum ABI level `min_abi`.
    /// Returns the raw vtable pointer (`usize`) if found and compatible.
    pub fn resolve(&mut self, interface_id: u16, min_abi: u16) -> Option<usize> {
        let idx = self.find_slot_idx(interface_id, min_abi)?;
        let slot = &mut self.entries[idx];
        slot.client_count = slot.client_count.saturating_add(1);
        Some(slot.vtable_ptr)
    }

    /// Unregister a service interface by `interface_id`.
    pub fn release(&mut self, interface_id: u16) -> bool {
        for slot in self.entries.iter_mut() {
            if slot.is_active() && slot.interface_id == interface_id {
                *slot = ServiceEntry::empty();
                return true;
            }
        }
        false
    }

    /// Unbind all services owned by a terminated/quarantined actor (`provider_pid`).
    /// Returns the number of unbound interfaces so the kernel can emit `SERVICE_DIED`.
    pub fn unbind_provider(&mut self, provider_pid: Pid) -> usize {
        let mut removed = 0;
        for slot in self.entries.iter_mut() {
            if slot.is_active() && slot.provider_pid == provider_pid {
                *slot = ServiceEntry::empty();
                removed += 1;
            }
        }
        removed
    }

    /// Count of active published services.
    pub fn active_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_active()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_service_registry_pin_provider_and_reclaim() {
        let mut reg = ServiceRegistry::<4>::new();
        assert!(reg.register(0x0100, 1, Pid(5), 0x2000_1000, false));
        assert_eq!(reg.resolve(0x0100, 1), Some(0x2000_1000));
        // Higher min_abi fails
        assert_eq!(reg.resolve(0x0100, 2), None);

        // Pinned provider overrides unpinned provider
        assert!(reg.register(0x0100, 2, Pid(6), 0x2000_2000, true));
        assert_eq!(reg.resolve(0x0100, 1), Some(0x2000_2000));

        // Unbind provider Pid(6)
        assert_eq!(reg.unbind_provider(Pid(6)), 1);
        assert_eq!(reg.resolve(0x0100, 1), None);
    }

    #[test]
    fn test_service_registry_release() {
        let mut reg = ServiceRegistry::<4>::new();
        assert!(reg.register(0x0105, 1, Pid(1), 0x2000_3000, false));
        assert_eq!(reg.resolve(0x0105, 1), Some(0x2000_3000));
        assert_eq!(reg.active_count(), 1);

        assert!(reg.release(0x0105));
        assert_eq!(reg.resolve(0x0105, 1), None);
        assert_eq!(reg.active_count(), 0);

        // Releasing already released interface returns false
        assert!(!reg.release(0x0105));
    }

    #[test]
    fn fuzz_service_registry_hooks_pinning_and_reap() {
        let mut reg = ServiceRegistry::<6>::new();
        let hooks: [u16; 10] = [
            0x0000, // invalid interface_id
            abi::hook::WIRE_STREAM,
            abi::hook::WIRE_CONTROL,
            abi::hook::WIRE_CHANNEL,
            abi::hook::AUDIO_CODEC,
            abi::hook::RF_EXT_TUNER,
            abi::hook::POWER_POLICY,
            abi::hook::INPUT_FILTER,
            abi::hook::BOOT_SPLASH,
            abi::hook::USB_CLASS,
        ];

        let mut rng: u32 = 0xFA4A_D002;
        let mut next_u32 = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        for _ in 0..4_000 {
            let op = next_u32() % 10;
            let iface = hooks[(next_u32() as usize) % hooks.len()];
            let pid = Pid(((next_u32() % 8) + 1) as u8);
            let ver = ((next_u32() % 5) + 1) as u16;
            let ptr = if (next_u32() % 16) == 0 {
                0usize
            } else {
                0x2000_0101 | (((next_u32() & 0x3FE) as usize) << 1)
            };
            let pinned = (next_u32() & 3) == 0;

            match op {
                0..=3 => {
                    let prev = reg
                        .entries
                        .iter()
                        .copied()
                        .find(|e| e.is_active() && e.interface_id == iface);
                    let ok = reg.register(iface, ver, pid, ptr, pinned);
                    if iface == 0 || ptr == 0 {
                        assert!(!ok, "zero interface_id or vtable_ptr must fail");
                    } else if let Some(p) = prev {
                        if p.pinned && !pinned && p.provider_pid != pid {
                            assert!(!ok, "unpinned foreign provider must not hijack pinned hook");
                            assert_eq!(reg.peek_entry(iface), Some((p.provider_pid, p.vtable_ptr)));
                        } else {
                            assert!(ok, "valid update of existing hook must succeed");
                            assert_eq!(reg.peek_entry(iface), Some((pid, ptr)));
                        }
                    }
                }
                4..=5 => {
                    let before_counts: [u8; 6] = core::array::from_fn(|i| reg.entries[i].client_count);
                    let peeked = reg.peek_entry(iface);
                    let after_counts: [u8; 6] = core::array::from_fn(|i| reg.entries[i].client_count);
                    assert_eq!(before_counts, after_counts, "peek_entry must not mutate client_count");
                    if let Some((_, p_ptr)) = peeked {
                        assert_eq!(reg.resolve(iface, 0), Some(p_ptr));
                    } else {
                        assert_eq!(reg.resolve(iface, 0), None);
                    }
                }
                6..=7 => {
                    let existed = reg.peek_entry(iface).is_some();
                    assert_eq!(reg.release(iface), existed);
                    assert_eq!(reg.peek_entry(iface), None);
                }
                _ => {
                    let owned_before = reg
                        .entries
                        .iter()
                        .filter(|e| e.is_active() && e.provider_pid == pid)
                        .count();
                    let active_before = reg.active_count();
                    let removed = reg.unbind_provider(pid);
                    assert_eq!(removed, owned_before);
                    assert_eq!(reg.active_count(), active_before - removed);
                    assert!(
                        !reg.entries
                            .iter()
                            .any(|e| e.is_active() && e.provider_pid == pid),
                        "dangling entry left after unbind_provider"
                    );
                }
            }

            // Invariant: no duplicate active interface_ids across the 6 slots.
            for i in 0..6 {
                if !reg.entries[i].is_active() {
                    continue;
                }
                for j in (i + 1)..6 {
                    if reg.entries[j].is_active() {
                        assert_ne!(
                            reg.entries[i].interface_id, reg.entries[j].interface_id,
                            "duplicate interface_id in ServiceRegistry"
                        );
                    }
                }
            }
        }
    }
}
