//! Host unit tests for KRX package validation, Zone A/B binding, and seal enforcement.

use super::validate::validate_krx_layout;
use super::*;
use crate::runtime::background::BgManager;
use kernel::runtime::{
    KrxClass, KrxExecType, KrxPreamble, SECTION_EXECUTION, SECTION_IDENTITY,
    SECTION_TYPE_LIFECYCLE, SectionExecution, SectionHeader,
};

extern "C" fn dummy_bg_entry(
    op: u32,
    _api: *const kernel::proc::abi::KrxApiTable,
    arg: *const (),
) -> u32 {
    if op == kernel::proc::abi::KRX_OP_START {
        let pid = crate::runtime::syscall::service::active_caller_pid();
        let caps = crate::runtime::native_runner::active_native_caps();
        assert!(pid > 0, "Zone A bg task must report its own PID");
        assert!(caps.contains(::abi::Cap::ServiceRegistry));
        return (arg as usize as u32).wrapping_add(1);
    }
    0
}

fn build_bg_krx_package(
    exec_type: KrxExecType,
    caps: ::abi::CapabilitySet,
) -> heapless::Vec<u8, 512> {
    let mut payload = [0u8; 16];
    // Host test trampoline pattern recognized by `invoke_krx_native` on x86_64:
    // [0x00, 0x4b, 0x18, 0x47, <usize fn_ptr>]
    payload[0..4].copy_from_slice(&[0x00, 0x4b, 0x18, 0x47]);
    let fn_addr = dummy_bg_entry as *const () as usize;
    let fn_bytes = fn_addr.to_ne_bytes();
    payload[4..4 + fn_bytes.len()].copy_from_slice(&fn_bytes);

    let mut secs = heapless::Vec::<u8, 256>::new();
    let push_sec = |out: &mut heapless::Vec<u8, 256>, id: u16, body: &[u8]| {
        let hdr = SectionHeader {
            id,
            length: (SectionHeader::SIZE + body.len()) as u16,
        };
        let _ = out.extend_from_slice(&hdr.id.to_le_bytes());
        let _ = out.extend_from_slice(&hdr.length.to_le_bytes());
        let _ = out.extend_from_slice(body);
        while (out.len() & 3) != 0 {
            let _ = out.push(0);
        }
    };

    let mut id_body = [0u8; 40];
    id_body[5..7].copy_from_slice(&::abi::VERSION.to_le_bytes());
    push_sec(&mut secs, SECTION_IDENTITY, &id_body);

    let mut type_body = [0u8; 12];
    type_body[0] = exec_type as u8;
    type_body[8..12].copy_from_slice(&caps.raw().to_le_bytes());
    push_sec(&mut secs, SECTION_TYPE_LIFECYCLE, &type_body);

    let exec = SectionExecution {
        min_stack_bytes: 64,
        min_heap_bytes: 0,
        page_size: 0,
        cache_blocks: 0,
        dma_burst_size: 0,
        entry_point: 0,
        payload_size: payload.len() as u32,
        reloc_offset: 0,
        reloc_count: 0,
        got_offset: 0,
        rt_pin_mask: 0,
        max_fault_latency_us: 0,
        reserved: [0; 2],
    };
    push_sec(&mut secs, SECTION_EXECUTION, unsafe {
        core::slice::from_raw_parts(&exec as *const _ as *const u8, SectionExecution::SIZE)
    });

    let header_len = (KrxPreamble::SIZE + secs.len()) as u16;
    let payload_crc = crypto::crc::CrcEngine::crc32(&payload);
    let mut preamble = KrxPreamble {
        ident: kernel::runtime::KRX_IDENT,
        app_type: KrxClass::Native as u8,
        format_version: 2,
        section_count: 3,
        header_len,
        flags: 0,
        payload_crc32: payload_crc,
        header_crc32: 0,
        link_base: 0,
    };

    let mut pkg = heapless::Vec::<u8, 512>::new();
    let _ = pkg.extend_from_slice(unsafe {
        core::slice::from_raw_parts(&preamble as *const _ as *const u8, KrxPreamble::SIZE)
    });
    let _ = pkg.extend_from_slice(&secs);
    preamble.header_crc32 = crypto::crc::CrcEngine::crc32(&pkg[KrxPreamble::SIZE..]);
    let pre_bytes = unsafe {
        core::slice::from_raw_parts(&preamble as *const _ as *const u8, KrxPreamble::SIZE)
    };
    pkg[..KrxPreamble::SIZE].copy_from_slice(pre_bytes);
    let _ = pkg.extend_from_slice(&payload);
    pkg
}

#[test]
fn zone_a_daemon_loads_with_own_pid_and_caps_and_coexists_with_zone_b() {
    let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
    crate::orchestrator::init_proc_table();
    BgManager::reset();
    crate::runtime::native_runner::init_native_slot();

    let caps = ::abi::CapabilitySet::empty().with(::abi::Cap::ServiceRegistry);
    let pkg = build_bg_krx_package(KrxExecType::Daemon, caps);
    let summary = kernel::runtime::KrxPreamble::summarize(&pkg).expect("valid KRX summary");
    let (exec, _) =
        validate_krx_layout(&summary, 3, 0, None).expect("Zone A daemon layout must validate");

    let pid = crate::orchestrator::proc_table_mut()
        .spawn_or_recycle(
            "BgTest",
            0xE0,
            summary.exec_type.default_priority(),
            kernel::proc::ExecType::RelocatableNative,
            caps,
        )
        .expect("spawn daemon PCB");
    let payload = &pkg[summary.preamble.header_len as usize..];
    let (slot_idx, dst_off) = BgManager::alloc_slot(
        pid,
        summary.exec_type,
        summary.exec_type.default_priority(),
        caps,
        payload.len(),
        100,
    )
    .expect("alloc Zone A slot");
    let dst_cap = (payload.len() + 7) & !7;
    let arena = super::super::native_runner::transient_arena_bytes_mut();
    arena[dst_off..dst_off + payload.len()].copy_from_slice(payload);

    let (entry_thumb, got_base) = super::super::native_runner::bind_krx_payload_at(
        &super::super::native_runner::KrxBindArgs {
            base_off: dst_off,
            max_bytes: dst_cap,
            payload_len: payload.len(),
            payload_crc32: summary.preamble.payload_crc32,
            link_base: summary.preamble.link_base,
            service_exports: summary.aux.service_exports,
            pid,
            is_paged: false,
        },
        exec,
    )
    .expect("Zone A daemon must bind");
    let loaded = activate_bg_slot(slot_idx, dst_cap, entry_thumb, got_base, pid, 41)
        .expect("Zone A daemon must run KRX_OP_START");

    assert!(matches!(loaded, LoadedSlot::Background(idx) if idx == slot_idx));
    assert_eq!(BgManager::active_count(), 1);
    let zone_a_bytes = crate::data::arena::zone_a_used_bytes();
    assert!(zone_a_bytes > 0);
    assert_eq!(
        crate::data::arena::zone_b_base_ptr() as usize,
        crate::data::arena::arena_base_ptr() as usize + zone_a_bytes
    );

    let pcb = crate::orchestrator::proc_table()
        .find(pid)
        .expect("daemon PCB must exist");
    assert_eq!(pcb.state, kernel::proc::ProcState::ServiceIdle);

    assert!(BgManager::stop_pid(pid));
    assert_eq!(BgManager::active_count(), 0);
    assert_eq!(crate::data::arena::zone_a_used_bytes(), 0);
    crate::orchestrator::reap_pid_only(pid);
}

#[test]
fn pkgman_mod_validates_layout_and_binds_cleanly() {
    const PKG: &[u8] = include_bytes!("../../../../../packages/sys/pkgman/pkgman.mod");
    let summary = kernel::runtime::KrxPreamble::summarize(PKG).expect("valid pkgman summary");
    let (exec, _profile) =
        validate_krx_layout(&summary, 0, 0, None).expect("pkgman layout must validate");
    let hlen = summary.preamble.header_len as usize;
    let root_len = exec.payload_size as usize;
    let payload = &PKG[hlen..hlen + root_len];
    let arena = super::super::native_runner::transient_arena_bytes_mut();
    arena[..payload.len()].copy_from_slice(payload);
    let res = super::super::native_runner::bind_krx_payload_at(
        &super::super::native_runner::KrxBindArgs {
            base_off: 0,
            max_bytes: crate::data::arena::TRANSIENT_ARENA_BYTES,
            payload_len: payload.len(),
            payload_crc32: summary.preamble.payload_crc32,
            link_base: summary.preamble.link_base,
            service_exports: summary.aux.service_exports,
            pid: kernel::proc::Pid(1),
            is_paged: true,
        },
        exec,
    );
    assert!(res.is_ok(), "pkgman bind failed: {:?}", res);

    const DFU: &[u8] = include_bytes!("../../../../../packages/sys/dfu/dfu.mod");
    let dfu_sum = kernel::runtime::KrxPreamble::summarize(DFU).expect("valid dfu summary");
    let dfu_res = validate_krx_layout(&dfu_sum, 0, 0, None);
    assert!(dfu_res.is_ok(), "dfu layout failed: {:?}", dfu_res);
}

#[test]
fn privileged_capabilities_require_valid_section_seal() {
    let priv_caps = ::abi::CapabilitySet::empty()
        .with(::abi::Cap::DisplayDirect)
        .with(::abi::Cap::StorageAdmin);
    let unsigned_pkg = build_bg_krx_package(KrxExecType::App, priv_caps);
    let summary = kernel::runtime::KrxPreamble::summarize(&unsigned_pkg).expect("valid summary");
    let test_key = [0xA5u8; 16];
    assert!(matches!(
        validate_krx_layout(&summary, 1, 0, Some(&test_key)),
        Err(KrxLaunchError::CapabilityDenied(_))
    ));
    assert!(validate_krx_layout(&summary, 5, 0, Some(&test_key)).is_ok());
}

#[test]
fn resident_arena_bounds_match_loader_without_false_truncation() {
    let make_resident = |payload_len: usize, buf: &mut [u8; 7168]| -> usize {
        let base = build_bg_krx_package(KrxExecType::App, ::abi::CapabilitySet::NONE);
        let hlen = u16::from_le_bytes([base[8], base[9]]) as usize;
        let total = hlen + payload_len;
        buf[..total].fill(0);
        buf[..hlen].copy_from_slice(&base[..hlen]);
        // Thumb `bx lr` at entry offset 0
        buf[hlen] = 0x70;
        buf[hlen + 1] = 0x47;
        // Patch SEC_EXECUTION payload_size and got_offset
        let mut off = 24usize;
        while off + 4 <= hlen {
            let sid = u16::from_le_bytes([buf[off], buf[off + 1]]);
            let slen = u16::from_le_bytes([buf[off + 2], buf[off + 3]]) as usize;
            if sid == 0x0002 && slen >= 32 {
                let body = off + 4;
                buf[body + 12..body + 16].copy_from_slice(&(payload_len as u32).to_le_bytes());
                let got_off = ((payload_len + 3) & !3).min(u16::MAX as usize) as u16;
                buf[body + 20..body + 22].copy_from_slice(&got_off.to_le_bytes());
                break;
            }
            off += (slen + 3) & !3;
        }
        let pcrc = crypto::crc::CrcEngine::crc32(&buf[hlen..total]);
        let hcrc = crypto::crc::CrcEngine::crc32(&buf[24..hlen]);
        buf[12..16].copy_from_slice(&pcrc.to_le_bytes());
        buf[16..20].copy_from_slice(&hcrc.to_le_bytes());
        total
    };

    let mut buf = [0u8; 7168];

    // 5792 B and 6032 B resident apps previously failed with false TruncatedPackage
    // due to the 656 B scratch tail; both must now validate and bind cleanly in 6144 B.
    for sz in [5792usize, 6032usize] {
        let total = make_resident(sz, &mut buf);
        let pkg = &buf[..total];
        let summary = kernel::runtime::KrxPreamble::summarize(pkg).expect("valid summary");
        let (exec, _prof) =
            validate_krx_layout(&summary, 0, 0, None).expect("must fit in 6144 B arena");
        let hlen = summary.preamble.header_len as usize;
        let payload = &pkg[hlen..];
        let arena = super::super::native_runner::transient_arena_bytes_mut();
        arena[..payload.len()].copy_from_slice(payload);
        let res = super::super::native_runner::bind_krx_payload_at(
            &super::super::native_runner::KrxBindArgs {
                base_off: 0,
                max_bytes: crate::data::arena::TRANSIENT_ARENA_BYTES,
                payload_len: payload.len(),
                payload_crc32: summary.preamble.payload_crc32,
                link_base: summary.preamble.link_base,
                service_exports: None,
                pid: kernel::proc::Pid(2),
                is_paged: false,
            },
            exec,
        );
        assert!(res.is_ok(), "resident {sz} B bind failed: {:?}", res);
    }

    // >TRANSIENT_ARENA_BYTES must fail with PayloadTooLarge (never TruncatedPackage).
    let over_arena = crate::data::arena::TRANSIENT_ARENA_BYTES + 8;
    let big_len = make_resident(over_arena, &mut buf);
    let big_sum = kernel::runtime::KrxPreamble::summarize(&buf[..big_len]).expect("valid summary");
    assert!(matches!(
        validate_krx_layout(&big_sum, 0, 0, None),
        Err(KrxLaunchError::PayloadTooLarge)
    ));

    // With 512 B Zone A active (avail = TRANSIENT_ARENA_BYTES - 512), a payload above that must fail.
    let med_len = make_resident(crate::data::arena::TRANSIENT_ARENA_BYTES - 352, &mut buf);
    let med_sum = kernel::runtime::KrxPreamble::summarize(&buf[..med_len]).expect("valid summary");
    assert!(matches!(
        validate_krx_layout(&med_sum, 0, 512, None),
        Err(KrxLaunchError::PayloadTooLarge)
    ));
}

#[cfg(feature = "krx_paged")]
#[test]
fn top_aligned_paged_slot_cache_never_exceeds_arena_tail() {
    const SYSINFO: &[u8] = include_bytes!("../../../../../packages/sys/sysinfo/sysinfo.mod");
    const SCRIPTS: &[u8] = include_bytes!("../../../../../packages/apps/scripts/scripts.pkg");

    for (name, pkg) in [("sysinfo.mod", SYSINFO), ("scripts.pkg", SCRIPTS)] {
        let summary = kernel::runtime::KrxPreamble::summarize(pkg).expect("valid summary");
        let (exec, _prof) = validate_krx_layout(&summary, 0, 0, None).expect("valid layout");
        let hlen = summary.preamble.header_len as usize;
        let root_len = exec.payload_size as usize;
        let page_sz = if exec.page_size == 0 {
            1024
        } else {
            exec.page_size as usize
        };
        let cache_ways = (exec.cache_blocks as usize).max(1);
        let fg_need = ((root_len + 7) & !7) + page_sz * cache_ways;
        let dst_off = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(fg_need) & !7;
        let fg_avail = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(dst_off);

        let slot = super::super::native_runner::slot_mut();
        slot.arena_off = dst_off as u16;
        let _ = super::setup_paged_slot(
            &summary,
            &exec,
            pkg.as_ptr() as usize,
            hlen,
            root_len,
            fg_avail,
        )
        .expect("setup_paged_slot must succeed");

        let cache = &slot.window.cache;
        let cache_end = (cache.cache_base_off as usize)
            + (cache.active_slots as usize) * (cache.page_size() as usize);
        assert!(
            dst_off + cache_end <= crate::data::arena::TRANSIENT_ARENA_BYTES,
            "{name}: paged cache end ({dst_off} + {cache_end}) exceeds TRANSIENT_ARENA_BYTES ({})",
            crate::data::arena::TRANSIENT_ARENA_BYTES
        );
        assert!(
            cache.active_slots >= 1,
            "{name}: paged cache must have at least 1 active way"
        );
    }
}
