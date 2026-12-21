//! System event loop & main execution engine.
//!
//! * [`events`]   — interrupt-safe event queue
//! * [`headless`] — headless node mode (wire-only control plane)
//! * [`remote`]   — RigWire liveness, sleep inhibition, TX link-loss failsafe
//! * [`power`]    — Deep Sleep / STOP, critical battery cutoff, APO

mod events;
mod headless;
mod power;
mod remote;

pub use events::{dequeue_event, enqueue_event};
pub use headless::{
    admits_physical_input, drain_headless_notes, is_headless, push_headless_notes,
    restore_from_backup, restore_from_config, set_headless,
};
pub use power::WAKE_EXTI_FLAGS;
#[cfg(feature = "target_k10pro")]
pub use power::on_systick_k10pro_power_sense;
pub use remote::{SleepBlock, note_wire_activity, set_wire_tx, sleep_block_now};

use crate::hardware::SystemHardware;
use crate::services::power::PowerService;
use kernel::event::Event;
use py32_hal::adc::Adc;

fn wake_and_notify_activity(hw: &mut SystemHardware) {
    hw.backlight.wake();
    crate::power_service().notify_activity();
    hw.orchestrator.notify_activity();
}

const TAG_NOTIFY_USB: u16 = 0x5553; // "US"
const TAG_NOTIFY_PWR: u16 = 0x5057; // "PW"
#[cfg(all(feature = "usb", feature = "krx_native"))]
static mut USB_NOTIFY_STAGE: u8 = 0;

#[cfg(feature = "krx_native")]
struct FwNotifySpec {
    tag_id: u16,
    flags: u8,
    icon_id: u8,
    timeout_ms: u16,
    title_idx: u8,
    body_idx: u8,
}

#[cfg(feature = "krx_native")]
utils::static_bytes!(
    static FW_NOTIFY_STRS = b"\
USB Removed\0Disconnected\0\
USB Plugged\0Enumerating...\0\
USB Ready\0Host linked\0\
Charging\0Power connected\0";
);

#[cfg(feature = "krx_native")]
const FW_NOTIFYS: [FwNotifySpec; 4] = [
    // 0: USB removed (stage 0)
    FwNotifySpec {
        tag_id: TAG_NOTIFY_USB,
        flags: ::abi::NOTIFY_FLAG_BIG_ICON,
        icon_id: kernel::ui::Icon::Plug as u8,
        timeout_ms: 1800,
        title_idx: 0,
        body_idx: 1,
    },
    // 1: USB plugged (stage 1)
    FwNotifySpec {
        tag_id: TAG_NOTIFY_USB,
        flags: ::abi::NOTIFY_FLAG_WAKE | ::abi::NOTIFY_FLAG_BIG_ICON,
        icon_id: kernel::ui::Icon::Plug as u8,
        timeout_ms: 2500,
        title_idx: 2,
        body_idx: 3,
    },
    // 2: USB ready / linked (stage 2)
    FwNotifySpec {
        tag_id: TAG_NOTIFY_USB,
        flags: ::abi::NOTIFY_FLAG_WAKE | ::abi::NOTIFY_FLAG_CHIME | ::abi::NOTIFY_FLAG_BIG_ICON,
        icon_id: kernel::ui::Icon::Plug as u8,
        timeout_ms: 2500,
        title_idx: 4,
        body_idx: 5,
    },
    // 3: Charging connected
    FwNotifySpec {
        tag_id: TAG_NOTIFY_PWR,
        flags: ::abi::NOTIFY_FLAG_WAKE,
        icon_id: kernel::ui::Icon::Bolt as u8,
        timeout_ms: 2200,
        title_idx: 6,
        body_idx: 7,
    },
];

#[cfg(feature = "krx_native")]
#[inline(never)]
pub(crate) fn post_krx_notify_ext(
    tag_id: u16,
    flags: u8,
    icon_id: u8,
    timeout_ms: u16,
    title: &[u8],
    body: &[u8],
    arg0: u8,
) {
    let mut n = ::abi::KrxNotify {
        tag_id,
        flags,
        icon_id,
        timeout_ms,
        title: [0; 12],
        body: [0; 26],
        action_pkg: [0; 12],
        action_arg: [arg0, 0, 0, 0, 0, 0, 0, 0],
    };
    let tl = title.len().min(n.title.len());
    n.title[..tl].copy_from_slice(&title[..tl]);
    let bl = body.len().min(n.body.len());
    n.body[..bl].copy_from_slice(&body[..bl]);
    let _ = crate::runtime::syscall::service::dispatch_kernel_hook(
        ::abi::SVC_NOTIFY,
        ::abi::NOTIFY_OP_POST,
        &raw const n as *const (),
    );
}

#[cfg(feature = "krx_native")]
#[inline(always)]
fn post_krx_notify(
    tag_id: u16,
    flags: u8,
    icon_id: u8,
    timeout_ms: u16,
    title: &[u8],
    body: &[u8],
) {
    post_krx_notify_ext(tag_id, flags, icon_id, timeout_ms, title, body, 0);
}

#[cfg(all(feature = "krx_native", not(test)))]
pub(crate) fn post_fw_toast(msg: &str, duration_ms: u16) {
    post_krx_notify(
        0x5453,
        0,
        kernel::proc::abi::KRX_ICON_NONE,
        if duration_ms == 0 { 1500 } else { duration_ms },
        &[],
        msg.as_bytes(),
    );
}

#[cfg(feature = "krx_native")]
#[inline(never)]
fn post_fw_notify_id(spec_idx: u8) {
    let s = &FW_NOTIFYS[spec_idx as usize];
    post_krx_notify(
        s.tag_id,
        s.flags,
        s.icon_id,
        s.timeout_ms,
        utils::format::nth_cstr(&FW_NOTIFY_STRS, s.title_idx).as_bytes(),
        utils::format::nth_cstr(&FW_NOTIFY_STRS, s.body_idx).as_bytes(),
    );
}

#[cfg(all(feature = "usb", feature = "krx_native"))]
#[inline(never)]
fn advance_usb_notify(stage: u8) {
    unsafe {
        let cur = &mut *core::ptr::addr_of_mut!(USB_NOTIFY_STAGE);
        if *cur == stage {
            return;
        }
        *cur = stage;
    }
    if !is_headless() {
        post_fw_notify_id(stage);
    }
}

#[allow(unused_variables)]
#[inline(never)]
pub(crate) fn poll_usb_and_wire(hw: &mut SystemHardware, now: u32, dirty_render: &mut bool) {
    #[cfg(feature = "usb")]
    {
        #[cfg(feature = "radio")]
        let tx_active = hw.radio.is_tx();
        #[cfg(not(feature = "radio"))]
        let tx_active = false;
        hw.usb.set_rf_tx_active(tx_active);

        if let Some(usb_ev) = hw.usb.poll() {
            *dirty_render = true;
            let new_clk = match usb_ev {
                kernel::event::UsbEvent::Connected | kernel::event::UsbEvent::Resumed => {
                    wake_and_notify_activity(hw);
                    // Index 3 = 48 MHz (HSI 16 MHz * PLL 3X, CTC SOF-locked).
                    (py32_hal::rcc::sysclk_hz() != 48_000_000).then_some(3)
                }
                kernel::event::UsbEvent::Disconnected if !tx_active => {
                    Some(crate::master_config_ref().system.cpu_clock)
                }
                _ => None,
            };
            if let Some(clk_idx) = new_clk {
                py32_hal::rcc::set_sysclk_index(clk_idx);
            }
            #[cfg(feature = "krx_native")]
            match usb_ev {
                kernel::event::UsbEvent::Connected | kernel::event::UsbEvent::Resumed => {
                    if !hw.usb.is_configured() {
                        advance_usb_notify(1);
                    }
                }
                kernel::event::UsbEvent::Disconnected => {
                    if unsafe { *core::ptr::addr_of!(USB_NOTIFY_STAGE) } != 0 {
                        advance_usb_notify(0);
                    }
                }
                _ => {}
            }
            enqueue_event(Event::Usb(usb_ev));
        }

        // Track USB host enumeration (SET_CONFIGURATION) live.
        #[cfg(feature = "krx_native")]
        if hw.usb.is_configured() && unsafe { *core::ptr::addr_of!(USB_NOTIFY_STAGE) } < 2 {
            wake_and_notify_activity(hw);
            *dirty_render = true;
            advance_usb_notify(2);
        }
    }

    #[cfg(all(feature = "wire", any(feature = "uart", feature = "usb_cdc")))]
    for _ in 0..16 {
        let Some(header) = hw.wire.poll() else {
            break;
        };
        note_wire_activity(now);
        let is_passive_read = header.channel == kernel::wire::CH_CORE
            || (header.channel == kernel::wire::CH_CONTROL
                && (header.op == kernel::wire::OP_HANDLE_GET
                    || header.op == kernel::wire::OP_HANDLE_STREAM));
        if !is_passive_read {
            wake_and_notify_activity(hw);
            *dirty_render = true;
        }
        if !crate::services::wire::dispatch_wire_record(&header, hw, now) {
            enqueue_event(Event::Sys(kernel::ipc::SysEvent {
                target: header.channel,
                command: header.op,
                arg: header.seq,
            }));
        }
        // Yield back to the render loop after a data transfer chunk or notify post so
        // `notifyd`'s live progress bar actually repaints on the LCD during fast USB transfers.
        if header.channel == kernel::wire::CH_DATA {
            break;
        }
    }
}

#[inline(never)]
fn poll_battery_tick(hw: &mut SystemHardware, adc: &Adc, dirty_render: &mut bool) {
    crate::services::telemetry::sample_battery_and_system(adc, hw.audio.is_active());

    let pwr = crate::power_service();

    if let Some(is_charging) = pwr.poll_charging_transition() {
        if is_charging && !is_headless() {
            wake_and_notify_activity(hw);
            #[cfg(feature = "krx_native")]
            {
                #[cfg(feature = "usb")]
                let usb_on = hw.usb.is_connected();
                #[cfg(not(feature = "usb"))]
                let usb_on = false;
                if !usb_on {
                    post_fw_notify_id(3);
                }
            }
        }
        *dirty_render = true;
        enqueue_event(Event::Charging(is_charging));
    }

    if pwr.poll_low_battery_transition() && pwr.uptime_secs() >= 3 && pwr.battery_percentage() <= 15
    {
        if !is_headless() {
            wake_and_notify_activity(hw);
            crate::orchestrator::compositor::show_low_battery_popup();
        }
        crate::services::enqueue_tones_on(
            &mut hw.radio,
            crate::services::melody::MelodyEngine::dialog_notes(
                crate::services::melody::DialogSoundType::Warning,
            ),
        );
        *dirty_render = true;
    }

    if pwr.is_critical() && !pwr.is_charging() {
        power::handle_critical_battery_cutoff(hw, adc);
        *dirty_render = true;
    }
}

#[inline(always)]
fn should_keep_awake_on_keypad(
    admit: bool,
    keypad_locked: bool,
    had_event: bool,
    any_key_down: bool,
) -> bool {
    admit && !keypad_locked && (had_event || any_key_down)
}

#[inline(never)]
fn poll_keypad_tick(hw: &mut SystemHardware, dt: u16) {
    hw.key_scanner.scan_with_dt(dt);
    let admit = admits_physical_input();
    let raw_mask = hw.key_scanner.poll_raw_mask();
    let release_guard = admit
        && headless::waiting_escape_release(raw_mask != 0 || hw.key_scanner.is_any_key_down());
    let mut had_event = false;
    let mut woke_from_sleep = false;
    let display_asleep = hw.backlight.is_asleep() && !hw.orchestrator.is_keypad_locked();
    while let Some((code, state)) = hw.key_scanner.pop_event() {
        // Headless: the matrix keeps being scanned (debounce state stays coherent) but no
        // physical key ever reaches the system; RigWire is the sole source of input.
        if !admit || release_guard {
            continue;
        }
        // Silent first-key wake: when the backlight is asleep, absorb the first non-PTT press
        // (and its trailing hold/release via `sink_key`) so waking the screen never triggers an
        // unintended action. PTT always passes through immediately.
        if display_asleep
            && !woke_from_sleep
            && state == kernel::event::KeyState::Pressed
            && code != kernel::event::KeyCode::Ptt
        {
            woke_from_sleep = true;
            had_event = true;
            crate::orchestrator::sink_key(code);
            continue;
        }
        had_event = true;
        enqueue_event(Event::Key { code, state });
    }
    if !admit {
        let combo = drivers::keyboard::key_to_bit(kernel::event::KeyCode::Menu)
            | drivers::keyboard::key_to_bit(kernel::event::KeyCode::Exit);
        let escape_held = (raw_mask & combo) == combo
            || (hw.key_scanner.is_key_down(kernel::event::KeyCode::Menu)
                && hw.key_scanner.is_key_down(kernel::event::KeyCode::Exit));
        if headless::poll_physical_escape(dt, escape_held) {
            set_headless(hw, false);
            crate::services::enqueue_tones_on(
                &mut hw.radio,
                crate::services::melody::MelodyEngine::dialog_notes(
                    crate::services::melody::DialogSoundType::Unlock,
                ),
            );
            crate::orchestrator::compositor::active_modal_mut()
                .show_toast("Headless mode off", 1800);
            wake_and_notify_activity(hw);
        }
        return;
    }
    if release_guard {
        return;
    }
    if had_event {
        crate::services::trng::feed(crypto::trng::EntropySource::AsyncEvent, 0, 4);
    }
    // Keep backlight and idle/auto-lock timers awake on every key transition AND
    // continuously while any key remains held (long press or key-repeat scrolling).
    if should_keep_awake_on_keypad(
        admit,
        hw.orchestrator.is_keypad_locked(),
        had_event,
        hw.key_scanner.is_any_key_down(),
    ) {
        wake_and_notify_activity(hw);
    }
}

fn timer_due(last: &mut u32, now: u32, period: u32) -> Option<u32> {
    let dt = now.wrapping_sub(*last);
    if dt >= period {
        *last = now;
        Some(dt)
    } else {
        None
    }
}

#[inline(never)]
fn drain_events_and_render(
    hw: &mut SystemHardware,
    is_anim: bool,
    is_ui_live: bool,
    dirty_render: &mut bool,
    dimmed_dirty: &mut bool,
    krx_animating: &mut bool,
) -> bool {
    while let Some(ev) = dequeue_event() {
        let had_lock = hw.orchestrator.is_lock_overlay_active();
        let consumed = hw.dispatch_event_and_actions(&ev);
        if had_lock || hw.orchestrator.is_lock_overlay_active() {
            *dimmed_dirty = true;
        }
        if matches!(ev, Event::Tick) {
            *krx_animating = consumed;
        } else if matches!(ev, Event::Key { .. } | Event::Encoder(_)) {
            *krx_animating = true;
        }
        if !matches!(ev, Event::Tick) || consumed || is_anim {
            *dirty_render = true;
        }
    }

    if hw.orchestrator.take_sleep_requested() {
        power::handle_deep_sleep_mode(hw);
        *dirty_render = true;
    }

    if *dirty_render && (is_ui_live || *dimmed_dirty) {
        hw.render_frame();
        *dirty_render = false;
        *dimmed_dirty = false;
        return true;
    }
    false
}

/// Returns `(is_ui_live, is_anim)` for the UI tick scheduler.
///
/// The UI is observed either on the panel or remotely over RigWire (headless), so tick
/// cadence follows `is_ui_live`, never the panel power state alone.
#[inline(always)]
fn ui_cadence(
    headless: bool,
    display_awake: bool,
    ui_animating: bool,
    lock_animating: bool,
) -> (bool, bool) {
    let is_ui_live = display_awake || headless;
    (is_ui_live, (ui_animating && is_ui_live) || lock_animating)
}

#[repr(C)]
struct LoopState {
    // Hot 1-byte flags first so Cortex-M0+ Thumb-1 ldrb/strb uses 2-byte imm5 offsets.
    dirty_render: bool,
    dimmed_dirty: bool,
    krx_animating: bool,
    crash_loop_cleared: bool,
    low_batt_warning_timer: u8,
    #[cfg(not(feature = "usb"))]
    clk_scaled_down: bool,
    last_tick: u32,
    last_battery_tick: u32,
    last_key_tick: u32,
    last_ui_tick: u32,
    last_bl_tick: u32,
    #[cfg(feature = "radio")]
    last_radio_tick: u32,
    #[cfg(feature = "radio")]
    radio_poll_gov: kernel::service::radio::power_seq::RadioPollGovernor,
    #[cfg(feature = "grayscale")]
    last_subframe_tick: u32,
    #[cfg(not(feature = "usb"))]
    power_gov: kernel::sched::PowerGovernor,
}

#[unsafe(link_section = ".uninit")]
static mut LOOP_STATE: core::mem::MaybeUninit<LoopState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn poll_periodic_services(
    hw: &mut SystemHardware,
    adc: &Adc,
    ls: &mut LoopState,
    now: u32,
    boot_start_ms: u32,
) -> (bool, bool) {
    crate::services::tick_tones_on(&mut hw.radio, now);
    crate::services::tick_dac_tone(hw, now);
    poll_usb_and_wire(hw, now, &mut ls.dirty_render);
    headless::service_deferred(hw, &mut ls.dirty_render);

    #[cfg(feature = "radio")]
    {
        let pprof = crate::master_config_ref().battery.power_profile;
        let radio_period = if pprof >= 2 {
            10u32
        } else {
            ls.radio_poll_gov.next_interval_ms(
                now,
                hw.radio.is_tx(),
                hw.radio.needs_fast_tick(),
                false,
                pprof == 0 && !hw.backlight.is_active(),
            ) as u32
        };
        if timer_due(&mut ls.last_radio_tick, now, radio_period).is_some() {
            hw.tick_radio_services();
        }
    }

    if !ls.crash_loop_cleared && now.wrapping_sub(boot_start_ms) >= 10_000 {
        crate::boot::clear_crash_strikes();
        ls.crash_loop_cleared = true;
    }

    let key_period = if hw.backlight.is_active() || hw.key_scanner.is_any_key_down() {
        5
    } else {
        20
    };
    if let Some(dt) = timer_due(&mut ls.last_key_tick, now, key_period) {
        #[cfg(feature = "target_k10pro")]
        power::poll_k10pro_power_switch(hw);
        poll_keypad_tick(hw, dt.min(50) as u16);
        headless::service_deferred(hw, &mut ls.dirty_render);
    }

    let is_display_awake = !is_headless() && hw.backlight.is_active();
    let (is_ui_live, is_anim) = ui_cadence(
        is_headless(),
        is_display_awake,
        hw.orchestrator.is_animating() || ls.krx_animating,
        hw.orchestrator.is_lock_overlay_animating(),
    );

    {
        let pwr = crate::power_service();
        if is_display_awake {
            pwr.state = kernel::power::PowerState::Active;
        } else if pwr.state != kernel::power::PowerState::DeepSleep {
            pwr.state = kernel::power::PowerState::Standby;
        }
    }

    let fast_tick = is_anim || ls.krx_animating || crate::services::is_dac_tone_active();
    #[cfg(feature = "animations")]
    let ui_tick_interval = if fast_tick {
        if is_display_awake {
            crate::config::display::anim_step_ms(crate::master_config_ref().display.refresh_rate)
        } else {
            25u32
        }
    } else if is_ui_live {
        50u32
    } else {
        100u32
    };
    #[cfg(not(feature = "animations"))]
    let ui_tick_interval = if is_ui_live || fast_tick { 25u32 } else { 100u32 };

    let bl_period = if hw.backlight.is_fading() {
        16u32
    } else {
        ui_tick_interval
    };
    if let Some(delta) = timer_due(&mut ls.last_bl_tick, now, bl_period) {
        hw.backlight.tick(delta as u16);
    }

    if let Some(delta) = timer_due(&mut ls.last_ui_tick, now, ui_tick_interval) {
        hw.audio.tick(delta as u16);
        gfx::views::repeater::set_tick_dt_ms(delta as u16);
        enqueue_event(Event::Tick);
    }

    #[cfg(feature = "grayscale")]
    if is_display_awake
        && !is_anim
        && !ls.dirty_render
        && crate::master_config_ref().display.shading_mode == 0
        && timer_due(&mut ls.last_subframe_tick, now, 2).is_some()
    {
        hw.refresh_subframe();
    }

    let batt_interval = if is_display_awake || hw.audio.is_active() {
        200u32
    } else {
        1000u32
    };
    if timer_due(&mut ls.last_battery_tick, now, batt_interval).is_some() {
        poll_battery_tick(hw, adc, &mut ls.dirty_render);
        if !is_display_awake && !hw.audio.is_active() {
            Adc::power_down();
        }
    }

    if timer_due(&mut ls.last_tick, now, 1000).is_some() {
        power::handle_one_second_tick(hw, &mut ls.low_batt_warning_timer);
        ls.dirty_render = true;
    }

    (is_ui_live, is_anim)
}

pub fn run_system_loop(hw: &mut SystemHardware, adc: Adc, boot_start_ms: u32) -> ! {
    let t0 = py32_hal::delay::millis();
    let ls = unsafe {
        let p = (*core::ptr::addr_of_mut!(LOOP_STATE)).as_mut_ptr();
        p.write(LoopState {
            last_tick: t0,
            last_battery_tick: t0,
            last_key_tick: t0,
            last_ui_tick: t0,
            last_bl_tick: t0,
            #[cfg(feature = "radio")]
            last_radio_tick: t0,
            #[cfg(feature = "radio")]
            radio_poll_gov: kernel::service::radio::power_seq::RadioPollGovernor::new(),
            #[cfg(feature = "grayscale")]
            last_subframe_tick: t0,
            #[cfg(not(feature = "usb"))]
            power_gov: kernel::sched::PowerGovernor::new(),
            #[cfg(not(feature = "usb"))]
            clk_scaled_down: false,
            dirty_render: false,
            dimmed_dirty: false,
            krx_animating: false,
            crash_loop_cleared: false,
            low_batt_warning_timer: 0,
        });
        &mut *p
    };

    // Complete initial OS frame before entering the event loop so LCD never stays blank.
    hw.render_frame();
    if !is_headless() {
        hw.lcd.turn_on();
        hw.backlight.wake();
    }

    loop {
        py32_hal::wdt::Watchdog::feed();
        let now = py32_hal::delay::millis();
        let (is_ui_live, is_anim) = poll_periodic_services(hw, &adc, ls, now, boot_start_ms);

        let rendered = drain_events_and_render(
            hw,
            is_anim,
            is_ui_live,
            &mut ls.dirty_render,
            &mut ls.dimmed_dirty,
            &mut ls.krx_animating,
        );
        #[cfg(feature = "grayscale")]
        if rendered {
            ls.last_subframe_tick = py32_hal::delay::millis();
        }
        #[cfg(not(feature = "grayscale"))]
        let _ = rendered;

        #[cfg(feature = "usb")]
        if hw.usb.has_pending_transfer() {
            continue;
        }
        #[cfg(feature = "uart")]
        if py32_hal::uart::is_readable() {
            continue;
        }

        #[cfg(feature = "grayscale")]
        if !is_headless()
            && hw.backlight.is_active()
            && crate::master_config_ref().display.shading_mode == 0
        {
            continue;
        }

        #[cfg(not(feature = "usb"))]
        {
            use kernel::sched::{PowerTarget, WakeLocks};
            let is_display_awake = !is_headless() && hw.backlight.is_active();
            let cfg = crate::master_config_ref();
            let mut locks = WakeLocks::NONE;
            #[cfg(feature = "radio")]
            if hw.radio.is_tx() {
                locks.acquire(WakeLocks::TX_ACTIVE);
            }
            if is_display_awake || is_anim || cfg.battery.power_profile >= 2 {
                locks.acquire(WakeLocks::UI_ANIM);
            }
            if hw.audio.is_active() {
                locks.acquire(WakeLocks::RX_AUDIO);
            }
            if !hw.key_scanner.is_quiescent() {
                locks.acquire(WakeLocks::KEYPAD_ACTIVE);
            }
            #[cfg(feature = "uart")]
            let uart_busy = py32_hal::uart::is_readable() || py32_hal::uart::is_active(2_000);
            #[cfg(not(feature = "uart"))]
            let uart_busy = false;
            if uart_busy || remote::is_remote_control_active(hw, now) {
                locks.acquire(WakeLocks::SERIAL_WIRE);
            }
            let want_low = !locks.any(WakeLocks::NO_STOP_MASK)
                && ls.power_gov.evaluate(now, locks, 0) == PowerTarget::ActiveLow;
            if want_low && !ls.clk_scaled_down {
                py32_hal::rcc::set_sysclk_16mhz();
                ls.clk_scaled_down = true;
            } else if !want_low && ls.clk_scaled_down {
                let target_clk = if cfg!(feature = "overclock_72mhz") {
                    cfg.system.cpu_clock
                } else {
                    cfg.system.cpu_clock.min(3)
                };
                py32_hal::rcc::set_sysclk_index(target_clk);
                ls.clk_scaled_down = false;
            }
        }

        // SysTick (1 ms) and peripheral IRQs wake `wfi()` deterministically even during UI animations.
        cortex_m::asm::wfi();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_ui_runs_at_the_same_cadence_as_the_panel() {
        // Panel on and animating.
        assert_eq!(ui_cadence(false, true, true, false), (true, true));
        // Headless: panel is off but the UI is watched remotely, so cadence is identical.
        assert_eq!(ui_cadence(true, false, true, false), (true, true));
        assert_eq!(ui_cadence(true, false, false, false), (true, false));
        // Panel asleep and not headless: idle cadence, no animation ticks.
        assert_eq!(ui_cadence(false, false, true, false), (false, false));
        // The lock overlay animates regardless of panel state.
        assert_eq!(ui_cadence(false, false, false, true), (false, true));
    }

    #[test]
    fn keypad_hold_and_repeat_keep_backlight_and_idle_awake() {
        // Active press or release wakes backlight and resets idle timers.
        assert!(should_keep_awake_on_keypad(true, false, true, false));
        // Continuous hold (no new edge event, key still down) keeps backlight/idle awake.
        assert!(should_keep_awake_on_keypad(true, false, false, true));
        // Idle with no key down does not wake.
        assert!(!should_keep_awake_on_keypad(true, false, false, false));
        // Locked keypad and headless mode never wake the panel on physical keys.
        assert!(!should_keep_awake_on_keypad(true, true, true, true));
        assert!(!should_keep_awake_on_keypad(false, false, true, true));
    }
}
