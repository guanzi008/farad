//! Power management: Deep Sleep (STOP), hold-to-wake, critical battery cutoff and APO.

use super::remote::is_remote_control_active;
use super::{is_headless, wake_and_notify_activity};
use crate::hardware::SystemHardware;
use crate::services::melody::{DialogSoundType, MelodyEngine};
use crate::services::power::PowerService;
use py32_hal::adc::Adc;

#[allow(unused_variables)]
fn is_plugged_in(hw: &SystemHardware) -> bool {
    #[cfg(feature = "usb")]
    let is_usb_plugged = hw.usb.is_connected();
    #[cfg(not(feature = "usb"))]
    let is_usb_plugged = false;
    is_usb_plugged || crate::power_service().is_charging()
}

fn drain_keypad_matrix(hw: &mut SystemHardware) {
    crate::boot::storage::wait_keys_released(&mut hw.key_scanner);
    hw.orchestrator.reset_hold_tracking();
}

const WAKE_HOLD_STEPS: u8 = 20; // ~20 x 50 ms (~1.0 s) hold to wake
const LPTIM_IDLE_TICKS: u16 = 1536; // ~1.5 s @ 1024 Hz LSI/32 (>2x safety margin under 6.0 s IWDG across LSI spread)
const LPTIM_HOLD_TICKS: u16 = 52; // ~50 ms @ 1024 Hz

/// Advances hold-to-wake state for `KeyCode::Exit` during STOP sleep.
/// Returns `None` once held across `WAKE_HOLD_STEPS`, or `Some(lptim_ticks)` for the next sleep window.
#[inline(always)]
fn next_stop_sleep_ticks(exit_held: bool, hold_steps: &mut u8) -> Option<u16> {
    if exit_held {
        *hold_steps = hold_steps.saturating_add(1);
        if *hold_steps >= WAKE_HOLD_STEPS {
            return None;
        }
        Some(LPTIM_HOLD_TICKS)
    } else {
        *hold_steps = 0;
        Some(LPTIM_IDLE_TICKS)
    }
}

/// Latched `EXTI4_15` pending mask captured inside ISR for STOP wakeup dispatch.
pub static WAKE_EXTI_FLAGS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[cfg(feature = "filesystem")]
fn flush_pending_config_safe(hw: &mut SystemHardware) {
    #[cfg(feature = "wire")]
    if crate::services::wire::is_write_transfer_active() {
        return;
    }
    if crate::master_config_ref().dirty != 0 {
        let _ = crate::master_config().flush_dirty(hw.filesystem);
    }
}

/// Atomic latch set by `SysTick` ISR once `PB7` (`POWER_SENSE`) has been observed HIGH and then
/// LOW for 7 consecutive 10 ms samples (~70 ms), requesting a clean foreground shutdown & reset.
#[cfg(feature = "target_k10pro")]
static K10PRO_POWER_OFF_PENDING: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Latched once `PB7` (`POWER_SENSE`) has been observed HIGH since boot (guards USB-only bench
/// power from reboot-looping, while arming both `SysTick` ISR and STOP-mode `EXTI7` power-off).
#[cfg(feature = "target_k10pro")]
static K10PRO_SEEN_HIGH: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// 1 kHz `SysTick` ISR sampler for the UV-K10 Pro rotary power-switch (`PB7`, active-high w/ pull-down).
///
/// Architecture (exceeds `boot-power-switch.md` spec):
/// 1. Samples `PB7` every 10 ms in ISR context so rapid OFF→ON flips or busy foreground loops
///    never miss a power-off edge.
/// 2. Debounces 7 consecutive LOW samples (~70 ms) after `PB7` has been seen HIGH, latching
///    `K10PRO_POWER_OFF_PENDING` for graceful foreground PA-quench + config-flush + reboot.
/// 3. **Failsafe Dead-Man Reset (500 ms)**: if foreground code is hung/blocked and fails to
///    service the latch within 500 ms, the ISR directly issues `SYSRESETREQ` into the resident
///    `8.0x` bootloader so turning the knob OFF *always* recovers without a battery pull.
/// 4. **STOP-Mode Instant Wake**: `run_stop_sleep_cycle()` arms `EXTI7` (`PB7` falling edge) so
///    turning the knob OFF during Deep Sleep wakes and resets immediately even with `SysTick` halted.
#[cfg(feature = "target_k10pro")]
pub fn on_systick_k10pro_power_sense() {
    use core::sync::atomic::{AtomicU8, Ordering};
    static TICK_DIV: AtomicU8 = AtomicU8::new(0);
    static LOW_STREAK: AtomicU8 = AtomicU8::new(0);
    static FAILSAFE_TICKS: AtomicU8 = AtomicU8::new(0);

    // Sample every 10 ms (100 Hz)
    let div = TICK_DIV.load(Ordering::Relaxed).wrapping_add(1);
    if div < 10 {
        TICK_DIV.store(div, Ordering::Relaxed);
        return;
    }
    TICK_DIV.store(0, Ordering::Relaxed);

    if K10PRO_POWER_OFF_PENDING.load(Ordering::Acquire) {
        // Dead-man failsafe: 50 * 10 ms = 500 ms grace window for graceful foreground flush
        let ft = FAILSAFE_TICKS.load(Ordering::Relaxed).saturating_add(1);
        FAILSAFE_TICKS.store(ft, Ordering::Relaxed);
        if ft >= 50 {
            kernel::power::PowerControl::reboot();
        }
        return;
    }

    if bsp::pins::POWER_SENSE.is_high() {
        K10PRO_SEEN_HIGH.store(true, Ordering::Relaxed);
        LOW_STREAK.store(0, Ordering::Relaxed);
    } else if K10PRO_SEEN_HIGH.load(Ordering::Relaxed) {
        let streak = LOW_STREAK.load(Ordering::Relaxed).saturating_add(1);
        LOW_STREAK.store(streak, Ordering::Relaxed);
        if streak >= 7 {
            FAILSAFE_TICKS.store(0, Ordering::Relaxed);
            K10PRO_POWER_OFF_PENDING.store(true, Ordering::Release);
        }
    }
}

/// UV-K10 Pro foreground power-off handler: services the `SysTick`-latched `PB7` power-off request
/// by quenching RF TX/PA, suspending all external chips (`BK4829` + `BT_EN`/`GPS_EN`, `25Q32`
/// deep power-down, `ST7565` off, audio PA off, RGB/key LEDs off, USB disconnect, dirty prefs
/// flush), marking a clean reboot, and resetting so `IWDG` stops cleanly and the MCU drops into
/// zero-backfeed STOP mode (`~4 uA`) with the `32.768 kHz` LSE RTC ticking continuously.
#[cfg(feature = "target_k10pro")]
pub(super) fn poll_k10pro_power_switch(hw: &mut SystemHardware) {
    if !K10PRO_POWER_OFF_PENDING.load(core::sync::atomic::Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "radio")]
    if hw.radio.is_tx() {
        hw.radio.stop_tx_now();
    }
    suspend_peripherals(hw, true);
    crate::boot::backup::update(kernel::boot::BackupCrashTag::FLAG_CLEAN_REBOOT, 0);
    kernel::power::PowerControl::reboot();
}

fn suspend_peripherals(hw: &mut SystemHardware, turn_off_lcd: bool) {
    #[cfg(feature = "krx_native")]
    let _ = crate::runtime::syscall::service::dispatch_kernel_hook(
        ::abi::hook::POWER_POLICY,
        if turn_off_lcd { 2 } else { 0 },
        core::ptr::null(),
    );
    #[cfg(feature = "filesystem")]
    flush_pending_config_safe(hw);
    hw.backlight.turn_off();
    if turn_off_lcd {
        hw.lcd.turn_off();
    } else {
        hw.lcd.enter_sleep();
    }
    hw.audio.shutdown();
    #[cfg(feature = "target_k10pro")]
    {
        let mut bus = bsp::RadioBus;
        bsp::Board::set_bk_gpio(&mut bus, bsp::pins::BK_GPIO_BT_EN, false);
        bsp::Board::set_bk_gpio(&mut bus, bsp::pins::BK_GPIO_GPS_EN, false);
    }
    hw.radio.sleep();
    bsp::set_status_led(bsp::StatusLed::Off);
    bsp::pins::FLASHLIGHT.set_low();
    #[cfg(feature = "filesystem")]
    hw.filesystem.dev.deep_power_down();
    #[cfg(feature = "usb")]
    hw.usb.disconnect_for_sleep();
}

fn resume_peripherals(hw: &mut SystemHardware) {
    bsp::set_status_led(bsp::StatusLed::Off);
    #[cfg(feature = "filesystem")]
    hw.filesystem.dev.release_power_down();
    crate::master_config().hw_dirty = 0x1F;
    hw.apply_dirty_configs();
    #[cfg(feature = "uart")]
    py32_hal::uart::clear_errors();
    #[cfg(feature = "usb")]
    hw.usb.init();
    #[cfg(feature = "krx_native")]
    let _ = crate::runtime::syscall::service::dispatch_kernel_hook(
        ::abi::hook::POWER_POLICY,
        1,
        core::ptr::null(),
    );
}

fn finish_wake_radio(hw: &mut SystemHardware) {
    hw.radio.wake();
}

fn fade_out_backlight(hw: &mut SystemHardware) {
    if is_headless() || !hw.backlight.is_active() {
        hw.backlight.turn_off();
        return;
    }
    hw.backlight.start_fade_off();
    let start = py32_hal::delay::millis();
    let mut last = start;
    while hw.backlight.is_fading() && py32_hal::delay::millis().wrapping_sub(start) < 220 {
        py32_hal::wdt::Watchdog::feed();
        let now = py32_hal::delay::millis();
        crate::services::tick_tones_on(&mut hw.radio, now);
        let dt = now.wrapping_sub(last);
        if dt >= 16 {
            last = now;
            hw.backlight.tick(dt.min(50) as u16);
        }
        cortex_m::asm::wfi();
    }
    hw.backlight.turn_off();
}

#[inline(never)]
pub(super) fn handle_deep_sleep_mode(hw: &mut SystemHardware) {
    // Hardened remote-control guard: never sever an active USB-C or RigWire remote link
    // by entering STOP mode (which disconnects USB and requires a physical button to wake).
    if super::remote::guard_deep_sleep(hw) {
        return;
    }

    // 1. Play gentle descending power-down cue while smoothly fading backlight down
    crate::services::enqueue_tones_on(
        &mut hw.radio,
        MelodyEngine::dialog_notes(DialogSoundType::Lock),
    );
    fade_out_backlight(hw);
    crate::radio_state().tone_seq.drain_blocking(&mut hw.radio);

    // 2. Shut down power-hungry subsystems and enter chip standby states
    suspend_peripherals(hw, false);

    // 3. Mark power service profile as deep sleep
    crate::power_service().enter_deep_sleep();

    // 4. Wait for key release before entering sleep loop to prevent immediate wake
    drain_keypad_matrix(hw);

    // 5. Downclock to direct 16 MHz HSI, shut off analog PLL, and set flash to 0WS
    // (automatically resynchronizes USART1 BRR to 16 MHz).
    py32_hal::rcc::set_sysclk_16mhz();

    // 6. Park peripheral/matrix pins and arm LPTIM1 + EXTI15 (Exit) [+ EXTI10 UART] for true STOP mode
    run_stop_sleep_cycle();

    resume_peripherals(hw);
    crate::services::rtc::resync_from_hw(py32_hal::delay::millis());
    #[cfg(any(feature = "uart", feature = "usb_cdc"))]
    hw.wire.reset_collector();

    // Reset hold tracking so no leftover hold sheet or toast lingers
    hw.orchestrator.reset_hold_tracking();

    // Wake LCD first so SPI blit succeeds (`render_frame` skips the blit when headless)
    if !is_headless() {
        hw.lcd.exit_sleep();
    }

    // Render clean UI frame into the awake LCD
    hw.render_frame();

    // Immediately wake backlight so screen appears instantly to the user
    hw.backlight.wake();

    // Wake RF modem and re-apply listening VFO channel to RF hardware
    finish_wake_radio(hw);

    // Sound unlock confirmation chime non-blockingly with display already active and responsive
    crate::services::enqueue_tones_on(
        &mut hw.radio,
        MelodyEngine::dialog_notes(DialogSoundType::Unlock),
    );

    // Ensure matrix is clean before returning to event dispatch
    drain_keypad_matrix(hw);

    // Reset power service inactivity tracking
    wake_and_notify_activity(hw);
}

#[inline(never)]
fn run_stop_sleep_cycle() {
    py32_hal::lptim::LowPowerTimer::init();
    let saved_pins = bsp::pins::park_for_stop(cfg!(feature = "uart"));

    py32_hal::exti::select_port(15, py32_hal::exti::Port::GpioB);
    py32_hal::exti::enable_line(15, py32_hal::exti::TriggerEdge::Falling);
    #[cfg(feature = "target_k10pro")]
    {
        py32_hal::exti::select_port(7, py32_hal::exti::Port::GpioB);
        py32_hal::exti::enable_line(7, py32_hal::exti::TriggerEdge::Falling);
    }
    #[cfg(feature = "uart")]
    {
        py32_hal::exti::select_port(10, py32_hal::exti::Port::GpioA);
        py32_hal::exti::enable_line(10, py32_hal::exti::TriggerEdge::Falling);
    }
    let exti_mask: u32 = (1 << 15)
        | if cfg!(feature = "uart") { 1 << 10 } else { 0 }
        | if cfg!(feature = "target_k10pro") {
            1 << 7
        } else {
            0
        };
    let wakeup_mask: u32 = exti_mask | (1 << py32_hal::exti::LINE_LPTIM1);
    py32_hal::exti::enable_lines(1 << py32_hal::exti::LINE_LPTIM1);
    py32_hal::exti::clear_pending_mask(wakeup_mask);

    use py32_hal::pac::Interrupt;
    const WAKE_IRQ_MASK: u32 =
        (1u32 << (Interrupt::EXTI4_15 as u8)) | (1u32 << (Interrupt::TIM6_LPTIM1_DAC as u8));
    let nvic_icpr = 0xE000_E280 as *mut u32;
    let nvic_iser = 0xE000_E100 as *mut u32;
    let nvic_icer = 0xE000_E180 as *mut u32;
    unsafe {
        nvic_icpr.write_volatile(WAKE_IRQ_MASK);
        nvic_iser.write_volatile(WAKE_IRQ_MASK);
    }

    let mut exit_hold_steps: u8 = 0;

    'sleep_loop: loop {
        py32_hal::wdt::Watchdog::feed();

        let wake_flags = WAKE_EXTI_FLAGS.load(core::sync::atomic::Ordering::Acquire);
        let mut exit_held = bsp::pins::is_exit_held_parked();
        if !exit_held && (wake_flags & (1 << 15)) != 0 {
            cortex_m::asm::delay(160_000);
            exit_held = bsp::pins::is_exit_held_parked();
        }

        let Some(mut sleep_ticks) = next_stop_sleep_ticks(exit_held, &mut exit_hold_steps) else {
            break 'sleep_loop;
        };
        if !exit_held && (wake_flags & (1 << 15)) != 0 {
            sleep_ticks = LPTIM_HOLD_TICKS;
        }

        cortex_m::interrupt::free(|_| {
            WAKE_EXTI_FLAGS.store(0, core::sync::atomic::Ordering::Release);
            py32_hal::lptim::LowPowerTimer::clear_expired();
            py32_hal::exti::clear_pending_mask(wakeup_mask);
            unsafe { nvic_icpr.write_volatile(WAKE_IRQ_MASK) };
            py32_hal::lptim::LowPowerTimer::start_single_shot_irq(sleep_ticks, true);
            py32_hal::pwr::enter_stop();
        });

        py32_hal::wdt::Watchdog::feed();

        #[cfg(feature = "target_k10pro")]
        if K10PRO_SEEN_HIGH.load(core::sync::atomic::Ordering::Relaxed)
            && !bsp::pins::POWER_SENSE.is_high()
        {
            cortex_m::asm::delay(320_000); // ~20 ms @ 16 MHz HSI debounce
            if !bsp::pins::POWER_SENSE.is_high() {
                crate::boot::backup::update(kernel::boot::BackupCrashTag::FLAG_CLEAN_REBOOT, 0);
                kernel::power::PowerControl::reboot();
            }
        }

        #[cfg(feature = "uart")]
        if (WAKE_EXTI_FLAGS.load(core::sync::atomic::Ordering::Acquire) & (1 << 10)) != 0 {
            py32_hal::delay::delay_ms(2);
            if py32_hal::uart::is_readable() {
                break 'sleep_loop;
            }
        }
    }

    // 7. Disarm sleep wake IRQs and restore GPIOs
    unsafe { nvic_icer.write_volatile(WAKE_IRQ_MASK) };
    py32_hal::exti::disable_lines(wakeup_mask);
    py32_hal::lptim::LowPowerTimer::stop();

    bsp::pins::restore_from_stop(&saved_pins);
}

#[inline(never)]
pub(super) fn handle_critical_battery_cutoff(hw: &mut SystemHardware, adc: &Adc) {
    // Immediately quench RF TX, sleep transceiver/flash/USB, and drop to 16 MHz HSI
    // so a critically depleted 2S Li-ion pack is not over-discharged while waiting for charge.
    #[cfg(feature = "radio")]
    if hw.radio.is_tx() {
        hw.radio.stop_tx_now();
    }
    suspend_peripherals(hw, true);
    py32_hal::rcc::set_sysclk_16mhz();
    bsp::set_status_led(bsp::StatusLed::Red);

    let mut check_ms = py32_hal::delay::millis();
    while {
        let pwr = crate::power_service();
        pwr.is_critical() && !pwr.is_charging()
    } {
        py32_hal::wdt::Watchdog::feed();
        let cur = py32_hal::delay::millis();

        let led = if ((cur >> 8) & 0x07) == 0 {
            bsp::StatusLed::Red
        } else {
            bsp::StatusLed::Off
        };
        bsp::set_status_led(led);

        if cur.wrapping_sub(check_ms) >= 500 {
            check_ms = cur;
            crate::services::telemetry::sample_battery_and_system(adc, false);
            Adc::power_down();
        }

        cortex_m::asm::wfi();
    }

    resume_peripherals(hw);
    crate::services::rtc::resync_from_hw(py32_hal::delay::millis());
    hw.lcd.init();
    if is_headless() {
        hw.lcd.enter_sleep();
    } else {
        hw.backlight.wake();
    }
    finish_wake_radio(hw);
}

pub(super) fn handle_one_second_tick(hw: &mut SystemHardware, low_batt_warning_timer: &mut u8) {
    // Catch silent Cortex-M0+ stack exhaustion before it corrupts `.bss` / `RADIO_STATE`.
    // If a KRX guest is active (even if an overflow clobbered `NATIVE_SLOT.is_loaded`),
    // contain it as an AppFault instead of panicking and tearing down USB/RigWire.
    if !kernel::sys::SystemDiagnostics::is_stack_guard_intact() {
        #[cfg(feature = "krx_native")]
        if crate::runtime::native_runner::slot_ref().is_loaded
            || hw.orchestrator.active_app_id() >= crate::AppRegistry::count()
        {
            kernel::sys::SystemDiagnostics::paint_stack();
            crate::runtime::fault::raise_contract_fault(
                kernel::runtime::fault::Exception::Stack,
                0,
                0,
            );
            hw.contain_app_fault();
            return;
        }
        panic!("stack guard breached");
    }

    #[cfg(feature = "filesystem")]
    {
        static mut CFG_DIRTY_SECS: u8 = 0;
        let is_dirty = crate::master_config_ref().dirty != 0;
        if is_dirty {
            let secs = unsafe {
                CFG_DIRTY_SECS = CFG_DIRTY_SECS.saturating_add(1);
                CFG_DIRTY_SECS
            };
            if secs >= 3 {
                flush_pending_config_safe(hw);
                unsafe { CFG_DIRTY_SECS = 0 };
            }
        } else {
            unsafe { CFG_DIRTY_SECS = 0 };
        }
    }

    let pwr = crate::power_service();
    pwr.tick_second();
    if pwr.is_low() && !pwr.is_charging() && pwr.uptime_secs() > 5 && pwr.battery_percentage() <= 15
    {
        *low_batt_warning_timer = low_batt_warning_timer.saturating_add(1);
        if *low_batt_warning_timer >= 30 {
            *low_batt_warning_timer = 0;
            if crate::master_config_ref().audio.key_beep != 0 {
                crate::services::enqueue_tones_on(
                    &mut hw.radio,
                    MelodyEngine::dialog_notes(DialogSoundType::Warning),
                );
            }
        }
    } else {
        *low_batt_warning_timer = 0;
    }

    #[cfg(feature = "usb")]
    {
        let cfg = crate::master_config_ref();
        crate::hardware::SystemHardware::sync_usb_telemetry(&mut hw.usb, cfg);
    }

    let is_plugged = is_plugged_in(hw);
    let now = py32_hal::delay::millis();
    let is_remote = is_remote_control_active(hw, now);
    super::remote::enforce_tx_failsafe(hw, now);
    if is_plugged
        || is_remote
        || hw.backlight.is_active()
        || hw.audio.is_active()
        || !hw.key_scanner.is_quiescent()
    {
        pwr.notify_activity();
    }

    let apo_fired = pwr.apo_triggered;
    pwr.apo_triggered = false;
    if apo_fired
        && !is_plugged
        && !is_remote
        && crate::master_config_ref().battery.auto_power_off_min > 0
    {
        handle_deep_sleep_mode(hw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_hold_to_wake_transitions() {
        let mut steps = 0u8;
        assert_eq!(
            next_stop_sleep_ticks(false, &mut steps),
            Some(LPTIM_IDLE_TICKS)
        );
        assert_eq!(steps, 0);
        for expected in 1..WAKE_HOLD_STEPS {
            assert_eq!(
                next_stop_sleep_ticks(true, &mut steps),
                Some(LPTIM_HOLD_TICKS)
            );
            assert_eq!(steps, expected);
        }
        // Releasing before threshold drops immediately back to idle STOP ticks
        assert_eq!(
            next_stop_sleep_ticks(false, &mut steps),
            Some(LPTIM_IDLE_TICKS)
        );
        assert!(
            LPTIM_IDLE_TICKS <= 3500,
            "Keep STOP sleep window well under 6s IWDG"
        );
        assert_eq!(steps, 0);
        // Holding through full threshold triggers wakeup (`None`)
        for _ in 1..WAKE_HOLD_STEPS {
            assert_eq!(
                next_stop_sleep_ticks(true, &mut steps),
                Some(LPTIM_HOLD_TICKS)
            );
        }
        assert_eq!(next_stop_sleep_ticks(true, &mut steps), None);
    }

    #[test]
    fn monkey_test_stop_hold_to_wake_invariants() {
        let mut steps = 0u8;
        let mut streak = 0u8;
        let mut rng: u32 = 0x570B_BA77;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        for step in 0..3000usize {
            let exit_held = (next_u32() & 3) != 0;
            if exit_held {
                streak = streak.saturating_add(1);
            } else {
                streak = 0;
            }
            match next_stop_sleep_ticks(exit_held, &mut steps) {
                None => {
                    assert!(
                        exit_held && streak >= WAKE_HOLD_STEPS,
                        "STOP wake fired early at step {step} (streak={streak})"
                    );
                    steps = 0;
                    streak = 0;
                }
                Some(ticks) => {
                    assert!(ticks <= 3500, "STOP ticks must stay safely below IWDG");
                    if !exit_held {
                        assert_eq!(steps, 0);
                        assert_eq!(ticks, LPTIM_IDLE_TICKS);
                    } else {
                        assert!(steps < WAKE_HOLD_STEPS);
                        assert_eq!(ticks, LPTIM_HOLD_TICKS);
                    }
                }
            }
        }
    }
}
