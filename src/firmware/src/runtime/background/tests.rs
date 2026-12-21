//! Host unit and fuzz tests for Zone A background allocation, eviction, compaction, and fault isolation.

use super::*;
use core::sync::atomic::{AtomicBool, Ordering};

static BG_TEST_LOCK: AtomicBool = AtomicBool::new(false);

pub(crate) struct BgTestGuard;

impl BgTestGuard {
    pub(crate) fn lock() -> Self {
        while BG_TEST_LOCK
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        Self
    }
}

impl Drop for BgTestGuard {
    fn drop(&mut self) {
        BG_TEST_LOCK.store(false, Ordering::Release);
    }
}

#[test]
fn zone_a_coexists_with_zone_b_and_reclaims_on_stop() {
    let _guard = BgTestGuard::lock();
    super::super::native_runner::init_native_slot();
    BgManager::reset();
    assert_eq!(BgManager::active_count(), 0);
    assert_eq!(BgManager::zone_a_used_bytes(), 0);
    assert_eq!(
        crate::data::arena::zone_b_base_ptr(),
        crate::data::arena::arena_base_ptr()
    );

    let (s0, off0) = BgManager::alloc_slot(
        Pid(10),
        KrxExecType::Daemon,
        Priority::Radio,
        CapabilitySet::NONE,
        256,
        100,
    )
    .unwrap();
    assert_eq!((s0, off0), (0, 0));
    assert_eq!(BgManager::zone_a_used_bytes(), 256);

    let (s1, off1) = BgManager::alloc_slot(
        Pid(11),
        KrxExecType::Service,
        Priority::Safety,
        CapabilitySet::NONE,
        252,
        50,
    )
    .unwrap();
    assert_eq!(s1, 1);
    assert_eq!(off1, 256);
    assert_eq!(BgManager::zone_a_used_bytes(), 512);
    assert_eq!(
        crate::data::arena::zone_b_base_ptr() as usize
            - crate::data::arena::arena_base_ptr() as usize,
        512
    );
    assert_eq!(crate::data::arena::zone_b_cache_bytes(), 4096);

    // Slots 2..5 allow up to 6 concurrent compact driver/hook modules in Zone A.
    let (s2, off2) = BgManager::alloc_slot(
        Pid(12),
        KrxExecType::Driver,
        Priority::Idle,
        CapabilitySet::NONE,
        128,
        100,
    )
    .unwrap();
    assert_eq!((s2, off2), (2, 512));
    let (s3, off3) = BgManager::alloc_slot(
        Pid(13),
        KrxExecType::Module,
        Priority::Idle,
        CapabilitySet::NONE,
        128,
        100,
    )
    .unwrap();
    assert_eq!((s3, off3), (3, 640));
    let (s4, off4) = BgManager::alloc_slot(
        Pid(15),
        KrxExecType::Module,
        Priority::Idle,
        CapabilitySet::NONE,
        128,
        100,
    )
    .unwrap();
    assert_eq!((s4, off4), (4, 768));
    let (s5, off5) = BgManager::alloc_slot(
        Pid(16),
        KrxExecType::Module,
        Priority::Idle,
        CapabilitySet::NONE,
        128,
        100,
    )
    .unwrap();
    assert_eq!((s5, off5), (5, 896));

    assert_eq!(
        BgManager::alloc_slot(
            Pid(14),
            KrxExecType::Module,
            Priority::Idle,
            CapabilitySet::NONE,
            64,
            100
        ),
        Err(BgError::SlotsFull)
    );
    // Freeing slot 2 reuses its exact [512..640) gap via first-fit (zero fragmentation).
    assert!(BgManager::stop_pid(Pid(12)));
    assert_eq!(
        BgManager::alloc_slot(
            Pid(14),
            KrxExecType::Module,
            Priority::Idle,
            CapabilitySet::NONE,
            ZONE_A_MAX_BYTES - 896,
            100
        ),
        Err(BgError::OutOfArena)
    );
    let (s2_reused, off2_reused) = BgManager::alloc_slot(
        Pid(14),
        KrxExecType::Driver,
        Priority::Idle,
        CapabilitySet::NONE,
        128,
        100,
    )
    .unwrap();
    assert_eq!((s2_reused, off2_reused), (2, 512));
    assert!(BgManager::stop_pid(Pid(14)));
    assert!(BgManager::stop_pid(Pid(13)));
    assert!(BgManager::stop_pid(Pid(15)));
    assert!(BgManager::stop_pid(Pid(16)));

    assert!(BgManager::activate(s0, 0x2000_0001, 0x2000_0100));
    assert!(BgManager::activate(s1, 0x2000_0201, 0x2000_0300));
    let mut order = [0u8; 2];
    let mut n = 0usize;
    let ran = BgManager::tick_due(200, |slot| {
        order[n] = slot.pid.0;
        n += 1;
    });
    assert_eq!(ran, 2);
    assert_eq!(order, [11, 10]);

    assert_eq!(BgManager::tick_due(240, |_| {}), 0);
    let mut who = 0u8;
    assert_eq!(BgManager::tick_due(260, |s| who = s.pid.0), 1);
    assert_eq!(who, 11);

    assert!(BgManager::stop_pid(Pid(11)));
    assert_eq!(BgManager::zone_a_used_bytes(), 256);
    assert!(BgManager::stop_pid(Pid(10)));
    assert_eq!(BgManager::zone_a_used_bytes(), 0);
    assert_eq!(BgManager::active_count(), 0);
}

#[test]
fn event_driven_wait_mask_sleeps_at_zero_cpu_until_notified() {
    let _guard = BgTestGuard::lock();
    use ::abi::sub::wake;
    BgManager::reset();
    let (idx, _) = BgManager::alloc_slot(
        Pid(20),
        KrxExecType::Service,
        Priority::Radio,
        CapabilitySet::NONE,
        128,
        0,
    )
    .unwrap();
    assert!(BgManager::activate(idx, 0x2000_1A01, 0x2000_1B00));
    assert!(BgManager::set_wait_mask(
        Pid(20),
        wake::IPC | wake::USB_EP,
        0
    ));

    // Pure event-driven service consumes 0 CPU across arbitrary timer ticks.
    assert_eq!(BgManager::tick_due(100, |_| {}), 0);
    assert_eq!(BgManager::tick_due(5_000, |_| {}), 0);

    // Unmasked wake bit keeps slot asleep.
    assert!(BgManager::notify_pid(20, wake::RF_RX));
    assert_eq!(BgManager::tick_due(5_010, |_| {}), 0);

    // Masked wake bit (IPC) wakes immediately on next pass.
    assert!(BgManager::notify_pid(20, wake::IPC));
    let mut woke = 0u8;
    assert_eq!(
        BgManager::tick_due(5_010, |s| woke = s.due_reason(5_010)),
        1
    );
    assert_ne!(woke & wake::IPC, 0);
    BgManager::reset();
}

#[test]
fn fuzz_zone_a_first_fit_fragmentation_and_lifecycle() {
    let _guard = BgTestGuard::lock();
    use ::abi::sub::wake;
    BgManager::reset();

    // 1. Worst-case middle-hole coalescing: 4x256 B -> free middle [1, 2] -> alloc 512 B in gap.
    let mut pids = [Pid(1), Pid(2), Pid(3), Pid(4)];
    for (i, &pid) in pids.iter().enumerate() {
        let (slot, off) = BgManager::alloc_slot(
            pid,
            KrxExecType::Driver,
            Priority::Radio,
            CapabilitySet::NONE,
            256,
            50,
        )
        .unwrap();
        assert_eq!((slot, off), (i, i * 256));
    }
    assert!(BgManager::stop_pid(pids[1]));
    assert!(BgManager::stop_pid(pids[2]));
    let (reused_slot, reused_off) = BgManager::alloc_slot(
        Pid(9),
        KrxExecType::Service,
        Priority::Safety,
        CapabilitySet::NONE,
        512,
        25,
    )
    .unwrap();
    assert_eq!(reused_off, 256);
    assert!(reused_slot == 1 || reused_slot == 2);
    assert_eq!(BgManager::zone_a_used_bytes(), 1024);
    BgManager::reset();

    // 2. 4,000 randomized adversarial alloc/activate/stop/wake/tick iterations.
    let mut rng: u32 = 0xFA4A_D001;
    let mut next_u32 = || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng
    };

    let mut live: [(bool, u8, u16, u16, Priority); MAX_BG_SLOTS] =
        [(false, 0, 0, 0, Priority::Idle); MAX_BG_SLOTS];
    let mut next_pid: u8 = 10;
    let mut now_ms: u32 = 1000;
    let mut alloc_ok: u32 = 0;

    for _ in 0..4_000 {
        let action = next_u32() % 10;
        now_ms = now_ms.wrapping_add((next_u32() % 40) + 1);
        match action {
            0..=4 => {
                let pid = Pid(next_pid);
                next_pid = if next_pid == 250 { 10 } else { next_pid + 1 };
                let req_bytes = ((next_u32() % 520) + 1) as usize;
                let prio = match next_u32() % 4 {
                    0 => Priority::Safety,
                    1 => Priority::Radio,
                    2 => Priority::Ui,
                    _ => Priority::Idle,
                };
                let kind = match next_u32() % 4 {
                    0 => KrxExecType::Driver,
                    1 => KrxExecType::Service,
                    2 => KrxExecType::Daemon,
                    _ => KrxExecType::Module,
                };
                let period = (next_u32() % 5) as u16 * 25;
                if let Ok((idx, off)) =
                    BgManager::alloc_slot(pid, kind, prio, CapabilitySet::NONE, req_bytes, period)
                {
                    let aligned = ((req_bytes + 7) & !7) as u16;
                    assert_eq!(off & 7, 0, "Zone A offset must be 8-byte aligned");
                    assert!(
                        off + (aligned as usize) <= ZONE_A_MAX_BYTES,
                        "Zone A allocation overflowed ZONE_A_MAX_BYTES"
                    );
                    assert!(BgManager::activate(
                        idx,
                        0x2000_0001 + off,
                        (0x2000_0040 + off) as u32
                    ));
                    alloc_ok += 1;
                }
                // Resync shadow table (alloc_slot may have evicted lower-priority slots).
                for (k, s) in slots_ref().iter().enumerate() {
                    live[k] = (s.active, s.pid.0, s.arena_off, s.arena_len, s.priority);
                }
            }
            5..=7 => {
                let idx = (next_u32() as usize) % MAX_BG_SLOTS;
                if live[idx].0 {
                    assert!(BgManager::stop_pid(Pid(live[idx].1)));
                    live[idx].0 = false;
                }
            }
            8 => {
                let idx = (next_u32() as usize) % MAX_BG_SLOTS;
                if live[idx].0 {
                    let mask = ((next_u32() & 0x1F) as u8) | wake::IPC;
                    let _ =
                        BgManager::set_wait_mask(Pid(live[idx].1), mask, (next_u32() % 30) as u16);
                    let _ = BgManager::notify_pid(live[idx].1, (next_u32() & 0x1F) as u8);
                }
            }
            _ => {
                let mut last_prio = u8::MAX;
                BgManager::tick_due(now_ms, |slot| {
                    let p = slot.priority as u8;
                    assert!(
                        p <= last_prio,
                        "tick_due violated descending priority order"
                    );
                    last_prio = p;
                });
            }
        }

        // Invariants on every iteration: pairwise disjointness + exact high-water mark.
        let mut expected_hwm: usize = 0;
        let mut expected_count: usize = 0;
        for i in 0..MAX_BG_SLOTS {
            if !live[i].0 {
                continue;
            }
            expected_count += 1;
            let a0 = live[i].2 as usize;
            let a1 = a0 + live[i].3 as usize;
            if a1 > expected_hwm {
                expected_hwm = a1;
            }
            for j in (i + 1)..MAX_BG_SLOTS {
                if !live[j].0 {
                    continue;
                }
                let b0 = live[j].2 as usize;
                let b1 = b0 + live[j].3 as usize;
                assert!(
                    a1 <= b0 || b1 <= a0,
                    "Zone A overlap between slots {i} [{a0}..{a1}) and {j} [{b0}..{b1})"
                );
            }
        }
        assert_eq!(BgManager::active_count(), expected_count);
        assert_eq!(BgManager::zone_a_used_bytes(), expected_hwm);
        assert_eq!(
            crate::data::arena::zone_b_base_ptr() as usize
                - crate::data::arena::arena_base_ptr() as usize,
            expected_hwm
        );
    }

    assert!(
        alloc_ok > 500,
        "fuzz loop must exercise substantial allocations"
    );
    for entry in live.iter() {
        if entry.0 {
            assert!(BgManager::stop_pid(Pid(entry.1)));
        }
    }
    assert_eq!(BgManager::active_count(), 0);
    assert_eq!(BgManager::zone_a_used_bytes(), 0);
    pids[0] = Pid(0);
    let _ = pids;
    BgManager::reset();
}

#[test]
fn zone_a_alloc_never_overwrites_loaded_foreground_zone_b() {
    let _guard = BgTestGuard::lock();
    BgManager::reset();

    // Simulate a foreground app loaded at pinned Zone B offset 256 (immune to parallel
    // host tests touching global `NATIVE_SLOT` by using `find_zone_a_gap_within` directly).
    let fg_limit = 256usize;
    assert_eq!(BgManager::find_zone_a_gap_within(256, fg_limit, 0), Some(0));
    assert!(
        BgManager::alloc_slot(
            Pid(10),
            KrxExecType::Daemon,
            Priority::Ui,
            CapabilitySet::NONE,
            256,
            100,
        )
        .is_ok()
    );
    // Any further Zone A allocation would overlap Zone B [256..) and must be refused.
    assert_eq!(BgManager::find_zone_a_gap_within(64, fg_limit, 0), None);
    // Stopping the daemon frees [0..256) so Zone A can allocate below `fg_limit` again,
    // while a local `NativeExecSlot` with pinned `arena_off = 256` never shifts its base.
    let mut fg: super::super::native_runner::NativeExecSlot = unsafe { core::mem::zeroed() };
    fg.is_loaded = true;
    fg.arena_off = fg_limit as u16;
    let pinned = fg.arena_base();
    assert!(BgManager::stop_pid(Pid(10)));
    assert_eq!(BgManager::zone_a_used_bytes(), 0);
    assert_eq!(BgManager::find_zone_a_gap_within(64, fg_limit, 0), Some(0));
    assert_eq!(fg.arena_base(), pinned);

    BgManager::reset();
}

#[test]
fn elastic_zone_a_hosts_multiple_services_and_reclaims_for_foreground() {
    let _guard = BgTestGuard::lock();
    BgManager::reset();

    // 1. Elastic Zone A hosts 3 concurrent 1 KiB services (3,072 B > old 2 KiB wall)
    assert!(
        BgManager::alloc_slot(
            Pid(20),
            KrxExecType::Daemon,
            Priority::Safety,
            CapabilitySet::NONE,
            1024,
            100,
        )
        .is_ok()
    );
    assert!(
        BgManager::alloc_slot(
            Pid(21),
            KrxExecType::Service,
            Priority::Radio,
            CapabilitySet::NONE,
            1024,
            100,
        )
        .is_ok()
    );
    assert!(
        BgManager::alloc_slot(
            Pid(22),
            KrxExecType::Daemon,
            Priority::Idle,
            CapabilitySet::NONE,
            1024,
            100,
        )
        .is_ok()
    );
    assert_eq!(BgManager::zone_a_used_bytes(), 3072);

    // 2. Foreground app needing 4,096 B reclaims top Idle (Pid 22), leaving Safety + Radio (2,048 B)
    let after_4k = BgManager::reclaim_for_foreground(4096);
    assert_eq!(after_4k, 2048);
    assert_eq!(BgManager::active_count(), 2);

    // 3. Foreground app needing 5,120 B reclaims Radio (Pid 21), but NEVER evicts Safety (Pid 20)
    let after_5k = BgManager::reclaim_for_foreground(5120);
    assert_eq!(after_5k, 1024);
    assert_eq!(BgManager::active_count(), 1);
    assert!(BgManager::stop_pid(Pid(20)));
    BgManager::reset();
}

#[test]
fn fuzz_zone_a_zone_b_fg_lifecycle_interleaving() {
    let _guard = BgTestGuard::lock();
    BgManager::reset();

    let mut rng = 0x9E37_79B9u32;
    let mut next = || -> u32 {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng
    };

    let mut live_pids: [u8; MAX_BG_SLOTS] = [0; MAX_BG_SLOTS];
    let mut next_pid = 2u8;
    let mut fg_arena_off: Option<usize> = None;

    for _ in 0..2000usize {
        let op = next() % 10;
        if op < 3 {
            // Spawn or replace foreground app at current zone_a_used_bytes().
            let z = BgManager::zone_a_used_bytes();
            assert_eq!(z & 7, 0, "Zone A watermark must stay 8-byte aligned");
            fg_arena_off = Some(z);
        } else if op == 3 {
            // Unload foreground app.
            fg_arena_off = None;
        } else if op < 7 {
            // Attempt Zone A daemon/service allocation of random size (1..=640 B).
            let sz = ((next() as usize) % 640) + 1;
            let aligned = (sz + 7) & !7;
            let limit = fg_arena_off.map_or(ZONE_A_MAX_BYTES, |o| o.min(ZONE_A_MAX_BYTES));
            let free_idx = slots_ref().iter().position(|s| !s.active);
            if let (Some(idx), Some(off)) = (
                free_idx,
                BgManager::find_zone_a_gap_within(aligned, limit, 0),
            ) {
                let pid = next_pid;
                next_pid = if next_pid >= 240 { 2 } else { next_pid + 1 };
                let s = &mut slots_mut()[idx];
                s.active = true;
                s.pid = Pid(pid);
                s.arena_off = off as u16;
                s.arena_len = aligned as u16;
                assert_eq!(off & 7, 0);
                live_pids[idx] = pid;
            }
        } else {
            // Stop a random live Zone A slot.
            let idx = (next() as usize) % MAX_BG_SLOTS;
            if live_pids[idx] != 0 {
                assert!(BgManager::stop_pid(Pid(live_pids[idx])));
                live_pids[idx] = 0;
            }
        }

        // Global invariant check at EVERY step:
        let slots = slots_ref();
        for i in 0..MAX_BG_SLOTS {
            if !slots[i].active {
                continue;
            }
            let a0 = slots[i].arena_off as usize;
            let a1 = slots[i].end_off();
            assert!(a0 & 7 == 0 && a1 <= ZONE_A_MAX_BYTES && a0 < a1);
            if let Some(fg_off) = fg_arena_off {
                assert!(
                    a1 <= fg_off,
                    "Zone A [{a0}..{a1}) overlapped Zone B fg at {fg_off}"
                );
            }
            for j in (i + 1)..MAX_BG_SLOTS {
                if slots[j].active {
                    let b0 = slots[j].arena_off as usize;
                    let b1 = slots[j].end_off();
                    assert!(a1 <= b0 || b1 <= a0, "Zone A slots {i} and {j} overlapped");
                }
            }
        }
    }

    BgManager::reset();
}

#[test]
fn zone_a_priority_eviction_suspend_and_idempotency() {
    let _guard = BgTestGuard::lock();
    BgManager::reset();

    // Fill all 6 slots: 1 Safety, 2 Radio, 3 Idle with distinct KernFS inodes.
    let specs = [
        (Pid(30), Priority::Safety, 101u16, 512usize),
        (Pid(31), Priority::Radio, 102u16, 512usize),
        (Pid(32), Priority::Radio, 103u16, 512usize),
        (Pid(33), Priority::Idle, 104u16, 512usize),
        (Pid(34), Priority::Idle, 105u16, 512usize),
        (Pid(35), Priority::Idle, 106u16, 512usize),
    ];
    for (pid, prio, ino, sz) in specs {
        let (idx, off) =
            BgManager::alloc_slot(pid, KrxExecType::Daemon, prio, CapabilitySet::NONE, sz, 100)
                .unwrap();
        BgManager::set_slot_ino(idx, ino);
        assert!(BgManager::activate(idx, 0x2000_0001 + off, 0x2000_0100));
    }
    assert_eq!(BgManager::active_count(), 6);
    assert_eq!(BgManager::zone_a_used_bytes(), 3072);
    assert_eq!(BgManager::find_slot_by_ino(102), Some(1));

    // Incoming Radio service preempts the top Idle slot (ino 106) and records it as suspended.
    let (idx_new, _) = BgManager::alloc_slot(
        Pid(36),
        KrxExecType::Service,
        Priority::Radio,
        CapabilitySet::NONE,
        512,
        100,
    )
    .unwrap();
    BgManager::set_slot_ino(idx_new, 107);
    assert!(BgManager::has_suspended());
    let susp = BgManager::take_suspended_inos();
    assert!(susp.contains(&106));
    assert!(!BgManager::has_suspended());

    // Foreground app needing `TRANSIENT_ARENA_BYTES - 512` B evicts every non-Safety slot
    // (recording their inodes), leaving ONLY Safety (Pid 30, 512 B).
    assert!(BgManager::reclaim_one_slot());
    assert_eq!(BgManager::active_count(), 5);
    let after = BgManager::reclaim_for_foreground(crate::data::arena::TRANSIENT_ARENA_BYTES - 512);
    assert_eq!(after, 512);
    assert_eq!(BgManager::active_count(), 1);
    assert!(!BgManager::reclaim_one_slot());
    assert!(BgManager::has_suspended());
    let susp2 = BgManager::take_suspended_inos();
    assert!(susp2.contains(&102));
    assert!(susp2.contains(&103));
    assert!(susp2.contains(&104));
    assert!(susp2.contains(&105));
    assert!(susp2.contains(&107));
    assert!(!susp2.contains(&101));

    BgManager::reset();
}

extern "C" fn faulting_bg_entry(
    _op: u32,
    _api: *const kernel::proc::abi::KrxApiTable,
    _param: *const (),
) -> u32 {
    super::super::fault::raise_contract_fault(
        kernel::runtime::fault::Exception::Fault,
        0,
        0xDEAD_BEEF,
    );
    kernel::runtime::fault::KRX_FAULT_SENTINEL
}

#[test]
fn zone_a_fault_is_isolated_from_running_foreground_app() {
    let _guard = BgTestGuard::lock();
    BgManager::reset();
    super::super::native_runner::init_native_slot();
    super::super::fault::clear_loaded_pkg();

    // Pretend a Zone B foreground app (Pid 5) is loaded and running.
    let fg = super::super::native_runner::slot_mut();
    fg.is_loaded = true;
    fg.pid = Pid(5);
    fg.arena_off = 512;
    super::super::fault::note_loaded_pkg(Pid(5), "/apps/scripts.pkg");

    // Allocate a Zone A daemon (Pid 42) in [0..64) with a host trampoline that faults.
    let (idx, off) = BgManager::alloc_slot(
        Pid(42),
        KrxExecType::Daemon,
        Priority::Ui,
        CapabilitySet::NONE,
        64,
        10,
    )
    .unwrap();
    let arena = crate::data::arena::transient_arena_bytes_mut();
    arena[off..off + 4].copy_from_slice(&[0x00, 0x4b, 0x18, 0x47]);
    let fn_addr = faulting_bg_entry as *const () as usize;
    let fn_bytes = fn_addr.to_ne_bytes();
    arena[off + 4..off + 4 + fn_bytes.len()].copy_from_slice(&fn_bytes);
    let entry = (crate::data::arena::arena_base_ptr() as usize + off) | 1;
    assert!(BgManager::activate(idx, entry, 0));

    // Ticking the faulting Zone A daemon must contain & reap ONLY Pid 42, leaving
    // zero pending fault and keeping the foreground app (Pid 5) completely intact.
    let _ = BgManager::tick_system(100);
    assert_eq!(BgManager::active_count(), 0);
    assert!(
        !super::super::fault::has_pending_fault(),
        "Zone A fault must never leak into Zone B foreground app"
    );
    assert!(super::super::native_runner::slot_ref().is_loaded);
    assert_eq!(super::super::native_runner::slot_ref().pid, Pid(5));

    super::super::native_runner::init_native_slot();
    super::super::fault::clear_loaded_pkg();
    BgManager::reset();
}

#[test]
fn zone_a_priority_eviction_and_compaction_preserves_radio_driver_above_idle_daemon() {
    let _guard = BgTestGuard::lock();
    super::super::native_runner::init_native_slot();
    BgManager::reset();

    // Simulate boot: notifyd.dmn (Idle, 1840 B) loads at [0..1840), then bk1080.drv
    // (Radio, 1920 B) loads above it at [1840..3760).
    let (s_idle, off_idle) = BgManager::alloc_slot(
        Pid(50),
        KrxExecType::Daemon,
        Priority::Idle,
        CapabilitySet::NONE,
        1840,
        100,
    )
    .unwrap();
    BgManager::set_slot_ino(s_idle, 201);
    assert_eq!(off_idle, 0);

    let (s_radio, off_radio) = BgManager::alloc_slot(
        Pid(51),
        KrxExecType::Driver,
        Priority::Radio,
        CapabilitySet::NONE,
        1920,
        100,
    )
    .unwrap();
    BgManager::set_slot_ino(s_radio, 202);
    assert_eq!(off_radio, 1840);
    assert_eq!(BgManager::zone_a_used_bytes(), 3760);
    assert_eq!(BgManager::live_bytes(), 3760);
    assert!(!BgManager::is_fragmented());

    // Foreground fmradio.pkg needs 3,912 B. Priority-first eviction suspends Idle (201)
    // FIRST and compacts surviving Radio (202) down to offset 0, yielding 4,224 B >= 3,912 B.
    let after = BgManager::reclaim_for_foreground(3912);
    assert_eq!(after, 1920);
    assert!(BgManager::has_suspended());
    let susp = BgManager::take_suspended_inos();
    assert!(
        susp.contains(&201),
        "Idle notifyd.dmn must be suspended first"
    );
    assert!(
        !susp.contains(&202),
        "Radio bk1080.drv must survive when live bytes fit"
    );
    assert_eq!(BgManager::active_count(), 1);
    assert_eq!(BgManager::live_bytes(), 1920);
    assert!(!BgManager::is_fragmented());
    assert!(crate::data::arena::zone_b_free_bytes() >= 3912);

    // Also verify `prepare_compact_inos` preserves descending priority order (`Safety > Radio`).
    let (s_safe, _) = BgManager::alloc_slot(
        Pid(53),
        KrxExecType::Service,
        Priority::Safety,
        CapabilitySet::NONE,
        512,
        100,
    )
    .unwrap();
    BgManager::set_slot_ino(s_safe, 203);
    assert!(BgManager::stop_pid(Pid(51)));
    assert!(BgManager::is_fragmented());
    let (inos, cnt) = BgManager::prepare_compact_inos();
    assert_eq!(cnt, 1);
    assert_eq!(inos[0], 203);
    assert_eq!(BgManager::active_count(), 0);

    BgManager::reset();
}

#[test]
fn dual_ended_arena_allows_radio_driver_load_after_top_aligned_fg_app() {
    let _g = BgTestGuard::lock();
    // Simulate a top-aligned P1 foreground app (e.g. fmradio.pkg: 4,096 B) anchored at the top
    // of TRANSIENT_ARENA (6,656 - 4,096 = 2,560), leaving full contiguous [0..2,560] for Zone A.
    let fg_need = 4096usize;
    let fg_off = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(fg_need) & !7;
    assert_eq!(fg_off, 2560);
    {
        let fg = crate::runtime::native_runner::slot_mut();
        fg.is_loaded = true;
        fg.arena_off = fg_off as u16;
    }

    // Load Idle daemon first (1,856 B), then Radio driver (2,048 B > 1,856 B!).
    // Radio driver MUST evict Idle daemon and fit cleanly inside [0..2,560] without Err 07.
    let (s_idle, off_idle) = BgManager::alloc_slot(
        Pid(60),
        KrxExecType::Daemon,
        Priority::Idle,
        CapabilitySet::NONE,
        1856,
        100,
    )
    .unwrap();
    BgManager::set_slot_ino(s_idle, 301);
    assert_eq!(off_idle, 0);

    let (s_radio, off_radio) = BgManager::alloc_slot(
        Pid(61),
        KrxExecType::Driver,
        Priority::Radio,
        CapabilitySet::NONE,
        2048,
        100,
    )
    .unwrap();
    BgManager::set_slot_ino(s_radio, 302);
    assert_eq!(off_radio, 0);
    assert_eq!(BgManager::zone_a_used_bytes(), 2048);
    assert!(BgManager::zone_a_used_bytes() <= fg_off);
    assert!(BgManager::has_suspended());
    assert!(BgManager::take_suspended_inos().contains(&301));

    // A small helper module (512 B) STILL coexists right alongside bk1080.drv + fmradio.pkg!
    let (_s_mod, off_mod) = BgManager::alloc_slot(
        Pid(62),
        KrxExecType::Service,
        Priority::Idle,
        CapabilitySet::NONE,
        512,
        100,
    )
    .unwrap();
    assert_eq!(off_mod, 2048);
    assert_eq!(BgManager::zone_a_used_bytes(), 2560);
    assert_eq!(BgManager::zone_a_used_bytes(), fg_off);

    crate::runtime::native_runner::slot_mut().is_loaded = false;
    crate::runtime::native_runner::slot_mut().arena_off = 0;
    BgManager::reset();
}
