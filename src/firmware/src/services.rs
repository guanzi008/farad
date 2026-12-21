pub mod calibration;
#[cfg(all(feature = "filesystem", feature = "i18n"))]
pub mod lang;
#[cfg(not(all(feature = "filesystem", feature = "i18n")))]
pub mod lang {
    #[inline(always)]
    pub fn zone_a_end_bytes() -> usize {
        0
    }
    #[inline(always)]
    pub fn reset_arena_cache() {}
    #[inline(always)]
    pub fn reload_os<D: kernfs::BlockDevice>(
        _storage: &mut kernfs::KernFS<'_, D>,
        _sys: &crate::config::SystemConfig,
    ) {
    }
    #[inline(always)]
    pub fn bind_app<D: kernfs::BlockDevice>(_storage: &mut kernfs::KernFS<'_, D>, _path: &str) {}
    #[inline(always)]
    pub fn unbind_app() {}
}
pub mod melody;
pub mod power;
pub mod radio;
pub mod rtc;
pub mod telemetry;
pub mod trng;
#[cfg(feature = "wire")]
pub mod wire;

pub use crate::data::arena::staging_buf;
pub use calibration::*;
pub use melody::*;
pub use power::*;
pub use radio::*;
pub use telemetry::*;
#[cfg(feature = "wire")]
pub use wire::*;

pub use drivers::battery::SystemPower;
pub use kernfs::{
    ATTR_COMPRESSED, ATTR_ENCRYPTED, ATTR_HIDDEN, ATTR_READ_ONLY, ATTR_SYSTEM, ATTR_UNENCRYPTED,
    Fd, FsError, KernFS,
};

#[inline(always)]
pub fn config() -> &'static crate::config::MasterConfig {
    crate::master_config_ref()
}

#[inline(always)]
pub fn config_mut() -> &'static mut crate::config::MasterConfig {
    crate::master_config()
}

#[inline(always)]
pub fn storage_mut()
-> &'static mut KernFS<'static, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>> {
    crate::kern_fs()
}

#[inline(always)]
pub fn radio_mut()
-> &'static mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'static, bsp::RadioBus>> {
    &mut crate::kern_hw().radio
}

#[inline(always)]
pub fn radio_ref()
-> &'static kernel::service::radio::Radio<drivers::bk4829::Bk4829<'static, bsp::RadioBus>> {
    &crate::kern_hw().radio
}

#[inline(always)]
pub fn power() -> &'static SystemPower {
    crate::power_service()
}

/// Enqueue a high-level `SysEvent` onto the unified lock-free system `EventRing`.
#[inline(always)]
pub fn post_event(event: kernel::ipc::SysEvent) -> bool {
    crate::system::enqueue_event(kernel::event::Event::Sys(event))
}

/// Show an OS modal popup dialog on top of the active application.
#[inline(always)]
pub fn show_popup(tag: u8, title: &str, message: &str) {
    crate::orchestrator::compositor::active_modal_mut().show_popup(tag, title, message);
}

/// Show an OS modal confirmation dialog with Confirm/Cancel badges.
#[inline(always)]
pub fn show_confirm(
    tag: u8,
    title: &str,
    message: &str,
    confirm: &'static str,
    cancel: &'static str,
) {
    crate::orchestrator::compositor::active_modal_mut()
        .show_confirm(tag, title, message, confirm, cancel);
}

#[inline(always)]
pub fn wake_display() {
    #[cfg(not(test))]
    crate::kern_hw().backlight.wake();
}

/// Enqueue notes onto an owned `Radio` instance via its tone-generator facet.
pub fn enqueue_tones_on(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
    notes: &[melody::ToneNote],
) {
    crate::radio_state().tone_seq.enqueue(radio, notes);
}

/// Advance the non-blocking `ToneSequencer` on an owned `Radio` instance.
pub fn tick_tones_on(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
    now_ms: u32,
) {
    crate::radio_state().tone_seq.tick(radio, now_ms);
}

/// Abort any active tone sequence on an owned `Radio` instance.
pub fn abort_tones_on(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
) {
    crate::radio_state().tone_seq.abort(radio);
}

/// Enqueue notes and block until playback completes (used by sleep/boot lockout paths).
#[inline(never)]
pub fn play_tones_blocking(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
    notes: &[melody::ToneNote],
) {
    let seq = &mut crate::radio_state().tone_seq;
    seq.enqueue(radio, notes);
    seq.drain_blocking(radio);
}

/// Play single keypress or system feedback beep (non-blocking via `ToneSequencer`).
pub fn play_beep(beep: BeepType) {
    enqueue_tones_on(radio_mut(), melody::MelodyEngine::beep_notes(beep));
}

/// Play a system dialog / notification sound (non-blocking via `ToneSequencer`).
pub fn play_dialog_sound(sound: melody::DialogSoundType) {
    if config().audio.volume > 0 {
        enqueue_tones_on(radio_mut(), melody::MelodyEngine::dialog_notes(sound));
    }
}

/// Play roger beep melody from file path with automatic fallback (non-blocking).
pub fn play_roger_path(path: &str) {
    crate::radio_state()
        .tone_seq
        .enqueue_roger_file(radio_mut(), storage_mut(), path);
}

/// Play currently configured active roger beep (non-blocking).
pub fn play_active_roger() {
    let audio = &config().audio;
    if audio.roger_beep != 0 {
        play_roger_path(audio.roger_path_str());
    }
}

/// Play customized frequency tone note (non-blocking via `ToneSequencer`).
pub fn play_tone(freq_hz: u16, duration_ms: u16) {
    let note = [melody::ToneNote::new(freq_hz, duration_ms)];
    enqueue_tones_on(radio_mut(), &note);
}

#[cfg(not(test))]
#[derive(Clone, Copy)]
struct DacToneState {
    phase: u8, // 0 = Idle, 1 = Playing, 2 = Hold
    deadline_ms: u32,
}

#[cfg(not(test))]
static mut DAC_TONE: DacToneState = DacToneState {
    phase: 0,
    deadline_ms: 0,
};

#[cfg(not(test))]
#[inline(always)]
fn set_dac_led(led: bsp::StatusLed) {
    crate::kern_hw()
        .radio
        .configure_transceiver(|c| c.set_status_led(led));
}

/// Play a non-blocking hardware `DAC1` (`PA4` + `TIM7`) tone completely decoupled from `BK4829`.
/// Keeps RF reception, RSSI, and squelch 100% undisturbed while pulsing the speaker PA and
/// Green / Red / Both (Orange) LEDs in lockstep with Geiger pitch.
pub fn play_dac_tone(freq_hz: u16, duration_ms: u16) {
    if crate::system::is_headless() || freq_hz == 0 || duration_ms == 0 {
        return;
    }
    #[cfg(not(test))]
    {
        use bsp::StatusLed;
        let now = py32_hal::delay::millis();
        let st = unsafe { &mut *core::ptr::addr_of_mut!(DAC_TONE) };
        if st.phase == 0 {
            crate::kern_hw().audio.enable();
        }
        let led = if freq_hz >= 1400 {
            StatusLed::Orange // Both Red + Green together
        } else if freq_hz >= 900 {
            StatusLed::Red
        } else {
            StatusLed::Green
        };
        set_dac_led(led);
        py32_hal::audio_dma::start_dac_tone_hz(freq_hz, py32_hal::rcc::sysclk_hz());
        st.phase = 1;
        st.deadline_ms = now.wrapping_add(duration_ms.min(500) as u32);
    }
}

#[cfg(not(test))]
#[inline(always)]
fn stop_dac_state(hw: &mut crate::hardware::SystemHardware, st: &mut DacToneState) {
    hw.audio.disable();
    set_dac_led(bsp::StatusLed::Off);
    py32_hal::audio_dma::stop_dac_tone();
    st.phase = 0;
}

/// Advance the non-blocking `DAC1` tone player (stops tone & LED on expiry, holds PA warm briefly).
pub fn tick_dac_tone(hw: &mut crate::hardware::SystemHardware, now_ms: u32) {
    #[cfg(not(test))]
    {
        let st = unsafe { &mut *core::ptr::addr_of_mut!(DAC_TONE) };
        if st.phase == 0 || (now_ms.wrapping_sub(st.deadline_ms) as i32) < 0 {
            return;
        }
        if st.phase == 1 {
            set_dac_led(bsp::StatusLed::Off);
            py32_hal::audio_dma::mute_dac_tone();
            st.phase = 2;
            st.deadline_ms = now_ms.wrapping_add(180);
        } else {
            stop_dac_state(hw, st);
        }
    }
    #[cfg(test)]
    {
        let _ = (hw, now_ms);
    }
}

/// Returns `true` while the decoupled `DAC1` tone player is active or holding PA warm.
#[inline(always)]
pub fn is_dac_tone_active() -> bool {
    #[cfg(not(test))]
    {
        unsafe { (*core::ptr::addr_of!(DAC_TONE)).phase != 0 }
    }
    #[cfg(test)]
    {
        false
    }
}

/// Immediately stop any active `DAC1` tone and release `PA4` / speaker PA.
pub fn abort_dac_tone() {
    #[cfg(not(test))]
    {
        let st = unsafe { &mut *core::ptr::addr_of_mut!(DAC_TONE) };
        if st.phase != 0 {
            stop_dac_state(crate::kern_hw(), st);
        }
    }
}

/// System-wide PTT key event handler (`Momentary`, `Toggle`, `DoublePressLatch`),
/// including acoustic BCLO/TOT/battery refusal warnings and post-TX roger beep playback.
pub fn handle_system_ptt(state: kernel::event::KeyState) {
    use kernel::event::KeyState;
    use kernel::service::radio::{Actor, PttMode, PttOutcome, TxRefusal};

    let pressed = match state {
        KeyState::Pressed => true,
        KeyState::Released => false,
        KeyState::Held => return,
    };
    let cfg = config();
    let mode = PttMode::from_u8(cfg.keys.ptt_mode);
    let key_beep = cfg.audio.key_beep;
    let roger_beep = cfg.audio.roger_beep;
    let now_ms = py32_hal::delay::millis();
    let env = radio::radio_env();
    let outcome = {
        let r = radio_mut();
        if pressed {
            abort_tones_on(r);
            abort_dac_tone();
        }
        let out = r.handle_ptt(mode, pressed, now_ms, Actor::INPUT, &env);
        crate::TX_ACTIVE_IRQ.store(r.is_tx(), core::sync::atomic::Ordering::Release);
        out
    };
    match outcome {
        PttOutcome::Started(refusal) if !refusal.is_granted() => {
            if refusal == TxRefusal::TxLocked && !crate::system::is_headless() {
                crate::orchestrator::compositor::active_modal_mut().show_toast("TX Lock", 900);
            }
            if matches!(
                refusal,
                TxRefusal::BusyChannel
                    | TxRefusal::TotPenalty
                    | TxRefusal::BatteryCritical
                    | TxRefusal::TxInhibited
                    | TxRefusal::TxLocked
                    | TxRefusal::ThermalCutoff
                    | TxRefusal::ModeRxOnly
            ) && key_beep != 0
            {
                play_dialog_sound(melody::DialogSoundType::Warning);
            }
        }
        PttOutcome::Stopped => {
            LAST_TX_MS.store(
                py32_hal::delay::millis() | 1,
                core::sync::atomic::Ordering::Relaxed,
            );
            if roger_beep != 0 {
                play_active_roger();
            }
        }
        _ => {}
    }
}

static LAST_TX_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[inline]
fn tx_rf_blanking_active() -> bool {
    #[cfg(all(feature = "radio", not(test)))]
    if crate::kern_hw().radio.is_tx() {
        LAST_TX_MS.store(
            py32_hal::delay::millis() | 1,
            core::sync::atomic::Ordering::Relaxed,
        );
        return true;
    }
    let last = LAST_TX_MS.load(core::sync::atomic::Ordering::Relaxed);
    last != 0 && py32_hal::delay::millis().wrapping_sub(last) < 1500
}

pub fn draw_status_bar_right_mode(canvas: &mut gfx::Canvas, inverted: bool, partial: bool) -> i16 {
    let headless = crate::system::is_headless();
    #[cfg(test)]
    let (is_usb, is_f, is_locked) = (false, false, false);
    #[cfg(not(test))]
    let (is_usb, is_f, is_locked) = {
        #[cfg(feature = "usb")]
        let usb_conn = !headless && crate::hardware::is_active_usb_connected();
        #[cfg(not(feature = "usb"))]
        let usb_conn = false;
        let orch = &crate::kern_hw().orchestrator;
        (usb_conn, orch.is_f_active(), orch.is_keypad_locked())
    };

    let serial_active =
        !headless && !tx_rf_blanking_active() && py32_hal::uart::is_active(800);
    let anim_step = ((py32_hal::delay::millis() >> 8) & 0xFF) as u8;
    let extra_flags = ((serial_active as u8) << 3)
        | ((is_f as u8) << 4)
        | ((is_locked as u8) << 5)
        | ((inverted as u8) << 6)
        | ((partial as u8) << 7);
    let cfg = config();

    draw_status_bar_right_for(
        canvas,
        power(),
        cfg.battery.battery_format,
        cfg.display.shading_mode,
        anim_step,
        is_usb,
        extra_flags,
        crate::orchestrator::status_tray().active_glyphs(),
    )
}

static mut STATUS_BAR_TRACKER: kernel::shell::status_bar::StatusBarDirtyTracker =
    kernel::shell::status_bar::StatusBarDirtyTracker::new();
static mut STATUS_BAR_LAST_LIMIT: u8 = 0;

#[inline(never)]
fn render_status_right_tracked(
    canvas: &mut gfx::Canvas,
    cfg: &gfx::views::StatusRightConfig<'_>,
) -> i16 {
    let digest = cfg.state_digest();
    let tracker = unsafe { &mut *core::ptr::addr_of_mut!(STATUS_BAR_TRACKER) };
    if cfg.is_partial() {
        if !tracker.check_digest(digest) {
            let last = unsafe { STATUS_BAR_LAST_LIMIT };
            return if last == 0 { 126 } else { last as i16 };
        }
    } else {
        tracker.invalidate();
        let _ = tracker.check_digest(digest);
    }
    let limit = cfg.render(canvas);
    unsafe { STATUS_BAR_LAST_LIMIT = limit.clamp(1, 128) as u8 };
    limit
}

#[allow(clippy::too_many_arguments)]
fn draw_status_bar_right_for(
    canvas: &mut gfx::Canvas,
    pwr: &drivers::battery::SystemPower,
    battery_format: u8,
    shading_mode: u8,
    anim_step: u8,
    is_usb: bool,
    extra_flags: u8,
    dynamic_glyphs: &[gfx::icons::StatusGlyph],
) -> i16 {
    let pct = pwr.battery_percentage();
    let flags = extra_flags
        | (pwr.is_charging() as u8)
        | (((pwr.is_low() || pct == 0) as u8) << 1)
        | ((is_usb as u8) << 2);
    let cfg = gfx::views::StatusRightConfig {
        percentage: pct,
        battery_format,
        shading_mode,
        anim_step,
        flags,
        voltage_mv: pwr.battery_voltage_mv(),
        temp_deci_c: pwr.mcu_temperature_deci_c(),
        dynamic_glyphs,
    };
    render_status_right_tracked(canvas, &cfg)
}

#[cfg(feature = "passcode")]
#[inline(always)]
pub fn draw_boot_status_right(canvas: &mut gfx::Canvas, battery_format: u8, is_usb: bool) -> i16 {
    let pwr = unsafe { &*core::ptr::addr_of!(crate::POWER_SERVICE) };
    draw_status_bar_right_for(
        canvas,
        pwr,
        battery_format,
        crate::master_config_ref().display.shading_mode,
        0,
        is_usb && !crate::system::is_headless(),
        gfx::views::chrome::STATUS_FLAG_INVERTED,
        &[],
    )
}

/// Composite hardware capability token set exposed by this firmware build.
pub const fn system_caps() -> ::abi::CapabilitySet {
    const BASE_CAPS: ::abi::CapabilitySet = ::abi::CapabilitySet::NONE
        .with(::abi::Cap::RadioRx)
        .with(::abi::Cap::RadioTx)
        .with(::abi::Cap::StorageRead)
        .with(::abi::Cap::StorageWrite)
        .with(::abi::Cap::AudioOutput)
        .with(::abi::Cap::DisplayDirect)
        .with(::abi::Cap::Keypad)
        .with(::abi::Cap::AudioCapture)
        .with(::abi::Cap::TaskControl)
        .with(::abi::Cap::ServiceRegistry)
        .with(::abi::Cap::SerialComm)
        .with(::abi::Cap::UsbComm)
        .with(::abi::Cap::HardwareCrc)
        .with(::abi::Cap::RealTimeClock)
        .with(::abi::Cap::PowerManage)
        .with(::abi::Cap::RawPeripheral)
        .with(::abi::Cap::BusAccess)
        .with(::abi::Cap::GpioAccess)
        .with(::abi::Cap::FactoryCalib)
        .with(::abi::Cap::Preferences);

    #[allow(unused_mut)]
    let mut c = BASE_CAPS;
    #[cfg(feature = "filesystem")]
    {
        c = c.with(::abi::Cap::StorageAdmin);
    }
    #[cfg(feature = "fm_radio")]
    {
        c = c.with(::abi::Cap::BroadcastFm);
    }
    #[cfg(feature = "secure_fs")]
    {
        c = c.with(::abi::Cap::CryptoAead);
    }
    c
}
