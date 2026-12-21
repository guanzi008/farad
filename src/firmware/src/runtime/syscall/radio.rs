//! Radio & Broadcast FM System Call Handlers (`Op::RfTune`, `Op::RfVfo`, `Op::RfBulk`)
//! and Shared Radio Property Accessors (`0xE0..=0xF8`).

use super::{ptr_ref, ptr_ref_mut, ptr_slice, ptr_slice_mut};
use crate::data::ChannelRecord;
use kernel::proc::abi::{KrxRadioState, KrxSweepReq, KrxSymbol};
use kernel::service::radio::{
    Actor, ClaimIntent, CssTailMode, ModulationMode, RfPowerLevel, RfRes, SubaudibleTone,
    TxPayload, VfoSlot, claim_flags, tier,
};

#[cfg(feature = "fm_radio")]
#[inline(always)]
fn fm_tuner() -> drivers::bk1080::Bk1080<
    py32_hal::i2c::BitbangI2c<py32_hal::gpio::Pin, py32_hal::gpio::Pin>,
    bsp::BspDelay,
> {
    drivers::bk1080::Bk1080::new(
        py32_hal::i2c::BitbangI2c::new(bsp::pins::FM_SCL, bsp::pins::FM_SDA),
        bsp::BspDelay,
    )
}

#[inline(always)]
fn caller_actor() -> Actor {
    let pid = super::service::active_caller_pid();
    if pid > 1 {
        Actor::Proc(pid)
    } else {
        Actor::INPUT
    }
}

/// Result of an operation refused because the image lacks `Cap::RadioTx`.
pub const RF_TX_DENIED: usize = 0xFF;

#[inline(always)]
fn has_tx_cap() -> bool {
    super::has_cap(::abi::Cap::RadioTx)
}

#[inline(always)]
fn decode_vfo_slot(slot: u8) -> Option<VfoSlot> {
    match slot {
        0 => Some(VfoSlot::VfoA),
        1 => Some(VfoSlot::VfoB),
        2 => Some(VfoSlot::VfoC),
        _ => None,
    }
}

fn decode_subaudible(kind: u8, value: u16) -> SubaudibleTone {
    if value == 0 {
        return SubaudibleTone::None;
    }
    match kind {
        1 => SubaudibleTone::Ctcss(value),
        2 => SubaudibleTone::DcsNormal(value),
        3 => SubaudibleTone::DcsInverted(value),
        _ => SubaudibleTone::None,
    }
}

#[inline(always)]
fn sync_tx_irq(tx: bool) {
    crate::TX_ACTIVE_IRQ.store(tx, core::sync::atomic::Ordering::Release);
}

#[inline(never)]
fn tx_begin() -> (Actor, kernel::service::radio::RadioEnv) {
    let env = crate::services::radio::radio_env();
    sync_tx_irq(true);
    (caller_actor(), env)
}

#[inline(never)]
fn tx_end(rc: usize) -> usize {
    sync_tx_irq(crate::services::radio_mut().is_tx());
    rc
}

/// Read any live radio scalar (`0xE0..=0xF8`) through `Radio`.
pub fn radio_prop_get(id: u8) -> usize {
    use ::abi::prop;
    let r = crate::services::radio_mut();
    match id {
        prop::RF_FREQ => r.active().rx_frequency_hz as usize,
        prop::RF_BANDWIDTH => r.active().bandwidth().in_hz() as usize,
        prop::RF_MODULATION => r.active().modulation as usize,
        prop::RF_TX => r.is_tx() as usize,
        prop::RF_RSSI => r.rssi_dbm() as i32 as u32 as usize,
        prop::RF_CARRIER => usize::from(r.is_carrier_open()),
        prop::RF_MONITOR => r.monitor as usize,
        prop::RF_CHIP_ID
        | prop::AUD_MIC_LEVEL
        | prop::RF_GLITCH..=prop::RF_NOISE
        | prop::RF_AFC..=prop::RF_CTCSS_SCAN => {
            const REG_LUT: [u8; 7] = [0x63, 0x66, 0x65, 0x6D, 0x6E, 0x6F, 0x68];
            let reg = if id == prop::RF_CHIP_ID {
                drivers::bk4829::registers::REG_CHIP_ID
            } else if id == prop::AUD_MIC_LEVEL {
                drivers::bk4829::registers::REG_AUDIO_AMP
            } else {
                REG_LUT[(id - prop::RF_GLITCH) as usize]
            };
            let raw = r.read_diag_reg(reg);
            if id == prop::RF_CTCSS_SCAN {
                drivers::bk4829::subaudible::reg_to_ctcss_deci_hz(raw) as usize
            } else if id.wrapping_sub(prop::RF_GLITCH) <= (prop::RF_NOISE - prop::RF_GLITCH) {
                (raw & 0xFF) as usize
            } else {
                raw as usize
            }
        }
        prop::FM_RSSI => {
            #[cfg(feature = "fm_radio")]
            {
                fm_tuner().get_rssi() as usize
            }
            #[cfg(not(feature = "fm_radio"))]
            0
        }
        _ => 0,
    }
}

/// Write any live radio scalar (`0xE4..=0xF8`) through `Radio`.
pub fn radio_prop_set(id: u8, val: usize) -> usize {
    use ::abi::prop;
    let r = crate::services::radio_mut();
    let slot = r.active_vfo;
    match id {
        prop::RF_MODULATION => {
            r.set_modulation(slot, ModulationMode::from_u8(val as u8));
            0
        }
        prop::RF_SQUELCH => {
            r.set_squelch(slot, val as u8);
            0
        }
        prop::RF_TX_POWER => {
            r.set_power(slot, RfPowerLevel::from_u8(val as u8));
            0
        }
        prop::RF_AF_MODE => {
            r.set_af_mode_raw(val as u8);
            0
        }
        prop::RF_MIC_MUTE => {
            r.mute_mic(val != 0);
            0
        }
        prop::RF_AGC => {
            r.set_agc_enabled(val != 0);
            0
        }
        prop::RF_TX => {
            if val != 0 {
                let (actor, env) = tx_begin();
                let perm = r.request_tx_start(actor, tier::FG, TxPayload::Voice, &env);
                tx_end(if perm.is_granted() {
                    0
                } else {
                    (perm as usize) + 1
                })
            } else {
                r.request_tx_stop();
                tx_end(0)
            }
        }
        prop::RF_MONITOR => {
            let target = if val >= 2 { !r.monitor } else { val != 0 };
            r.set_monitor(target);
            usize::from(r.monitor)
        }
        prop::RF_WATCH_MODE => usize::from(!r.apply_watch_packed(val as u32)),
        prop::RF_TAIL => {
            r.send_css_tail(CssTailMode::Tone55Hz);
            0
        }
        prop::RF_UNLOCK_VFO => {
            r.revoke_actor(caller_actor());
            0
        }
        #[cfg(feature = "fm_radio")]
        prop::FM_RSSI => {
            let _ = fm_tuner().set_frequency_10khz((val as u16).saturating_mul(10));
            0
        }
        #[cfg(feature = "fm_radio")]
        prop::FM_VOLUME => {
            let _ = fm_tuner().set_volume(val as u8);
            0
        }
        #[cfg(feature = "fm_radio")]
        prop::FM_MUTE => {
            let _ = fm_tuner().set_mute(val != 0);
            0
        }
        _ => 0,
    }
}

pub unsafe fn op_rf_tune(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::rf_tune;
    use kernel::service::radio::{Bandwidth, StepSetting};
    let r = crate::services::radio_mut();
    if a0 >= 16 {
        const BW_MAP: [Bandwidth; 4] = [
            Bandwidth::Narrow12k5,
            Bandwidth::Wide25k,
            Bandwidth::Narrow6k25,
            Bandwidth::WideOpen,
        ];
        let Some(&bandwidth) = BW_MAP.get(a1) else {
            return 1;
        };
        let Some(step) = StepSetting::from_request_hz(a2 as u32) else {
            return 1;
        };
        let slot = r.active_vfo;
        r.tune(slot, a0 as u32, Some(bandwidth), Some(step));
        return 0;
    }
    let sub = a0 as u8;
    if sub == rf_tune::BURST && (a2 as u16) != 0 && !has_tx_cap() {
        return RF_TX_DENIED;
    }
    match sub {
        rf_tune::SUBAUDIBLE => {
            let mask = a1 as u8;
            let kind = (a1 >> 8) as u8;
            r.set_subaudible(
                (mask & 1) != 0,
                (mask & 2) != 0,
                decode_subaudible(kind, a2 as u16),
            );
            0
        }
        rf_tune::DTMF => {
            r.set_dtmf(a1 as u8, a2 as u8);
            0
        }
        rf_tune::BURST => {
            let dur = a2 as u16;
            if dur == 0 {
                r.stop_1750hz();
                tx_end(0)
            } else {
                let (actor, env) = tx_begin();
                tx_end(usize::from(!r.trigger_1750hz(actor, dur, &env)))
            }
        }
        rf_tune::TONES_RAW | rf_tune::TONES_HZ => {
            let (t1, g1) = (a1 as u16, (a1 >> 16) as u8);
            let (t2, g2) = (a2 as u16, (a2 >> 16) as u8);
            if sub == rf_tune::TONES_HZ {
                r.set_dual_tones_hz(t1, g1, t2, g2);
            } else {
                r.set_dual_tones_raw(t1, g1, t2, g2);
            }
            0
        }
        rf_tune::PROFILE => {
            let prof = if a1 == 0 {
                None
            } else {
                let Some(p) = (unsafe { ptr_ref::<::abi::KrxRfProfile>(a1 as *const _) }) else {
                    return 1;
                };
                Some(p)
            };
            r.set_rf_profile(caller_actor(), prof);
            0
        }
        _ => 1,
    }
}

pub unsafe fn op_rf_vfo(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::rf_vfo;
    let r = crate::services::radio_mut();
    match a0 as u8 {
        rf_vfo::GET_CHANNEL | rf_vfo::SET_CHANNEL => {
            let is_get = (a0 as u8) == rf_vfo::GET_CHANNEL;
            let (Some(vfo), Some(rec)) = (decode_vfo_slot(a1 as u8), unsafe {
                ptr_ref_mut(a2 as *mut ChannelRecord)
            }) else {
                return 1;
            };
            if is_get {
                unsafe { core::ptr::write_bytes(rec, 0, 1) };
                rec.zone_mask = 1;
                r.save_channel(vfo, rec);
                let memory = r.mem_index[vfo.index().min(2)];
                return memory.map_or(0, |i| i as usize + 1) << 8;
            }
            let memory = ((a1 >> 8) as u16).checked_sub(1);
            r.load_channel(vfo, memory, rec);
            0
        }
        rf_vfo::STATE => {
            let Some(out) = (unsafe { ptr_ref_mut(a1 as *mut KrxRadioState) }) else {
                return 1;
            };
            let env = crate::services::radio::radio_env();
            r.fill_krx_state(caller_actor(), tier::FG, &env, out);
            0
        }
        rf_vfo::LOCK => {
            let slot = (a1 >> 16) as u8;
            let exclusive = ((a1 >> 24) as u8) != 0;
            let Some(vfo) = decode_vfo_slot(slot) else {
                return 1;
            };
            let res = RfRes(a1 as u16);
            let t = if exclusive { tier::EXCL } else { tier::FG };
            let lease_ms = if (a2 as u16) == 0 { 1500 } else { a2 as u16 };
            usize::from(!r.acquire_claim(
                caller_actor(),
                t,
                res,
                vfo,
                ClaimIntent::HoldSlot,
                lease_ms,
                claim_flags::NONE,
            ))
        }
        _ => 1,
    }
}

pub unsafe fn op_rf_bulk(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::rf_bulk;
    let sub = a0 as u8;
    if sub == rf_bulk::FSK_SEND && !has_tx_cap() {
        return RF_TX_DENIED;
    }
    let r = crate::services::radio_mut();
    match sub {
        rf_bulk::SWEEP => {
            let Some(req) = (unsafe { ptr_ref(a1 as *const KrxSweepReq) }) else {
                return 0;
            };
            if (req.out_rssi as usize & 1) != 0 {
                return 0;
            }
            let Some(bytes) =
                (unsafe { ptr_slice_mut(req.out_rssi as *mut u8, (req.count as usize) * 2) })
            else {
                return 0;
            };
            let slice = unsafe {
                core::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut i16, req.count as usize)
            };
            r.sweep_rssi(req.start_hz, req.step_hz, slice)
        }
        rf_bulk::SYMBOLS => {
            if !has_tx_cap() || !r.is_tx() {
                return RF_TX_DENIED;
            }
            let count = (a2 as u16).min(64) as usize;
            if count == 0 {
                return 0;
            }
            if (a1 & (core::mem::align_of::<KrxSymbol>() - 1)) != 0 {
                return 1;
            }
            let Some(bytes) = (unsafe { ptr_slice(a1 as *const u8, count << 2) }) else {
                return 1;
            };
            let slice =
                unsafe { core::slice::from_raw_parts(bytes.as_ptr() as *const KrxSymbol, count) };
            let mut total_us = 0u32;
            for sym in slice {
                if crate::PVD_TX_QUENCHED.load(core::sync::atomic::Ordering::Acquire) {
                    r.stop_tx_now();
                    sync_tx_irq(false);
                    return RF_TX_DENIED;
                }
                let dur = (sym.duration_us as u32).min(25_000);
                total_us = total_us.saturating_add(dur);
                if total_us > 250_000 || !r.emit_symbol_word(sym.freq_word) {
                    break;
                }
                py32_hal::delay::delay_us(dur);
            }
            0
        }
        #[cfg(feature = "rf_fsk")]
        rf_bulk::FSK_INIT => {
            r.fsk_arm_rx(a1 as u16);
            0
        }
        #[cfg(feature = "rf_fsk")]
        rf_bulk::FSK_SEND => {
            let Some(slice) = (unsafe { ptr_slice(a1 as *const u8, (a2 as u16) as usize) }) else {
                return 1;
            };
            let (actor, env) = tx_begin();
            tx_end(match r.fsk_send(actor, slice, &env) {
                Ok(()) => 0,
                Err(perm) => (perm as usize) + 1,
            })
        }
        #[cfg(feature = "rf_fsk")]
        rf_bulk::FSK_RECV => {
            let Some(slice) = (unsafe { ptr_slice_mut(a1 as *mut u8, (a2 as u16) as usize) })
            else {
                return 0;
            };
            r.fsk_recv(slice)
        }
        #[cfg(not(feature = "rf_fsk"))]
        rf_bulk::FSK_SEND => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::{Cap, CapabilitySet, Op, prop, sub};

    #[test]
    fn test_krx_vfo_slot_subaudible_and_ctcss_scale() {
        assert_eq!(decode_vfo_slot(0), Some(VfoSlot::VfoA));
        assert_eq!(decode_vfo_slot(1), Some(VfoSlot::VfoB));
        assert_eq!(decode_vfo_slot(2), Some(VfoSlot::VfoC));
        assert_eq!(decode_vfo_slot(3), None);

        assert_eq!(decode_subaudible(1, 885), SubaudibleTone::Ctcss(885));
        assert_eq!(
            decode_subaudible(3, 0o754),
            SubaudibleTone::DcsInverted(0o754)
        );
        assert_eq!(decode_subaudible(1, 0), SubaudibleTone::None);
        // BK4829 silicon-verified 20.380/Hz CTCSS scan scale: 1804 -> 885 (88.5 Hz)
        assert_eq!(drivers::bk4829::subaudible::reg_to_ctcss_deci_hz(1804), 885);
    }

    #[test]
    fn tx_gate_requires_radio_tx_capability() {
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.caps = CapabilitySet::empty().with(Cap::RadioRx);

        let tx_a0 = (prop::RF_TX as usize) | ((sub::sys_prop::SET as usize) << 8);
        assert_eq!(
            unsafe { crate::runtime::syscall::kern_call(Op::SysProp.u32_id(), tx_a0, 1, 0) },
            RF_TX_DENIED
        );
        assert_eq!(
            unsafe {
                crate::runtime::syscall::kern_call(
                    Op::RfTune.u32_id(),
                    sub::rf_tune::BURST as usize,
                    0,
                    500,
                )
            },
            RF_TX_DENIED
        );
        assert_eq!(
            unsafe {
                crate::runtime::syscall::kern_call(
                    Op::RfBulk.u32_id(),
                    sub::rf_bulk::FSK_SEND as usize,
                    0,
                    0,
                )
            },
            RF_TX_DENIED
        );
        crate::runtime::native_runner::init_native_slot();
    }
}
