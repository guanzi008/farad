// Microkernel OS Orchestrator & Shell Compositor
// Routes hardware events to the active foreground application, manages background execution,
// and orchestrates global microkernel services like IPC shortcut dispatching.

pub mod compositor;
mod key_sink;
pub mod keypad_lock;
mod procs;

pub use key_sink::*;
pub use procs::*;

/// Shared monotonic tick delta helper for compositor and lock/sleep hold timers.
pub(super) fn tick_dt_ms(last_ms: &mut u32, max_dt: u16) -> u16 {
    #[cfg(target_arch = "arm")]
    let (now, dt) = {
        let now = py32_hal::delay::millis();
        let dt = if *last_ms == 0 {
            20
        } else {
            now.wrapping_sub(*last_ms).min(max_dt as u32) as u16
        };
        (now, dt)
    };
    #[cfg(not(target_arch = "arm"))]
    let (now, dt) = (last_ms.wrapping_add(50), 50u16.min(max_dt));
    *last_ms = now;
    dt
}

#[cfg(not(test))]
use crate::apps::APP_ID_SETTINGS;
use crate::apps::{APP_ID_LAUNCHER, APP_ID_VFO, Shortcut};
#[cfg(test)]
use ::abi::CapabilitySet;
use compositor::OsCompositor;
use gfx::Canvas;
use kernel::app::EventResult;
use kernel::event::{Event, KeyCode, KeyState};
use kernel::ipc::ipc_target;
#[cfg(feature = "krx_native")]
use kernel::ipc::{ipc_flags, ipc_msg_type};
use kernel::nav::NavStack;
use kernel::proc::{ExecType, ProcState, ProcessTable};
use keypad_lock::KeypadLockManager;

#[repr(C)]
pub struct Orchestrator {
    // Hot byte-addressed `lock_mgr` at offset 0 of both `Orchestrator` and `SystemHardware`
    // so `is_locked`, `is_f_active`, `sleep_requested`, and hold/drawer flags stay in 1-insn ldrb #imm5.
    lock_mgr: KeypadLockManager,
    side1_held: bool,
    side2_held: bool,
    owned_key: Option<KeyCode>,
    active_app_id: usize,
    previous_app: Option<usize>,
    nav_stack: NavStack<6>,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct KrxReturnFrame {
    path: [u8; 24],
    path_len: u8,
    nav_len: u8,
    nav: [u8; 12],
}

#[unsafe(link_section = ".uninit")]
static mut KRX_RET_FRAMES: core::mem::MaybeUninit<[KrxReturnFrame; 3]> =
    core::mem::MaybeUninit::uninit();
static mut KRX_RET_DEPTH: u8 = 0;

#[unsafe(link_section = ".uninit")]
static mut LAUNCH_PATH_SCRATCH: [u8; 32] = [0u8; 32];

/// True only when TX Lock was engaged via the quick-toggle `Shortcut::TxLock`
/// (Settings / persistent RX-only mode stays quiet with no status-bar shield icon).
static TX_LOCK_SHORTCUT_ICON: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

#[inline(always)]
pub fn tx_lock_icon_active() -> bool {
    TX_LOCK_SHORTCUT_ICON.load(core::sync::atomic::Ordering::Relaxed)
}

#[inline(always)]
pub fn clear_tx_lock_icon() {
    TX_LOCK_SHORTCUT_ICON.store(false, core::sync::atomic::Ordering::Relaxed);
}

/// Push a caller KRX package path + optional `12 B` `NavFrame` bookmark onto the return stack.
pub fn push_krx_return(path: &str, nav: &[u8]) {
    let pb = path.as_bytes();
    if pb.is_empty() || pb.len() > 24 {
        return;
    }
    unsafe {
        let frames = (*core::ptr::addr_of_mut!(KRX_RET_FRAMES))
            .as_mut_ptr()
            .cast::<KrxReturnFrame>();
        let mut idx = KRX_RET_DEPTH as usize;
        if idx >= 3 {
            for i in 0..2 {
                core::ptr::copy_nonoverlapping(frames.add(i + 1), frames.add(i), 1);
            }
            idx = 2;
        } else {
            KRX_RET_DEPTH = (idx + 1) as u8;
        }
        let slot = &mut *frames.add(idx);
        core::ptr::copy_nonoverlapping(pb.as_ptr(), slot.path.as_mut_ptr(), pb.len());
        slot.path_len = pb.len() as u8;
        let nl = nav.len().min(12);
        if nl > 0 {
            core::ptr::copy_nonoverlapping(nav.as_ptr(), slot.nav.as_mut_ptr(), nl);
        }
        slot.nav_len = nl as u8;
    }
}

/// Pop the top caller KRX package path + `NavFrame` bookmark (`0 B` stack).
fn pop_krx_return() -> Option<(&'static str, &'static [u8])> {
    unsafe {
        if KRX_RET_DEPTH == 0 {
            return None;
        }
        KRX_RET_DEPTH -= 1;
        let frames = (*core::ptr::addr_of!(KRX_RET_FRAMES))
            .as_ptr()
            .cast::<KrxReturnFrame>();
        let slot = &*frames.add(KRX_RET_DEPTH as usize);
        let pl = (slot.path_len as usize).min(24);
        let nl = (slot.nav_len as usize).min(12);
        let path =
            core::str::from_utf8_unchecked(core::slice::from_raw_parts(slot.path.as_ptr(), pl));
        let nav = core::slice::from_raw_parts(slot.nav.as_ptr(), nl);
        Some((path, nav))
    }
}

pub fn clear_krx_return_stack() {
    unsafe {
        KRX_RET_DEPTH = 0;
    }
}

pub(crate) fn launch_krx_shortcut_arg(path: &str, action_id: u32) -> bool {
    let pb = path.as_bytes();
    let plen = pb.len().min(32);
    let safe_path = unsafe {
        let dst = (*core::ptr::addr_of_mut!(LAUNCH_PATH_SCRATCH)).as_mut_ptr();
        core::ptr::copy_nonoverlapping(pb.as_ptr(), dst, plen);
        core::str::from_utf8_unchecked(core::slice::from_raw_parts(dst, plen))
    };
    if let Err(err) = crate::runtime::launch_krx_package(safe_path, action_id) {
        crate::runtime::show_launch_error_dialog(safe_path, err);
        crate::services::play_dialog_sound(crate::services::melody::DialogSoundType::Error);
        return false;
    }
    sink_modal_keys();
    true
}

#[cfg(feature = "filesystem")]
#[inline(always)]
pub(crate) fn launch_krx_shortcut(path: &str) -> bool {
    launch_krx_shortcut_arg(path, 0)
}

impl Orchestrator {
    /// Initialize an `Orchestrator` directly in caller storage without a stack temporary.
    pub unsafe fn init_in_place(dst: *mut Self, startup_app: usize) {
        init_proc_table();
        let table = proc_table_mut();

        // Spawn only real resident/foreground application actors (zero fake static kernel PCBs).
        let name = crate::AppRegistry::descriptor(startup_app)
            .map(|m| m.name)
            .unwrap_or("Home");
        let caps = crate::AppRegistry::required_caps(startup_app);
        if table
            .spawn(
                name,
                startup_app,
                kernel::sched::Priority::Ui,
                ExecType::StaticFirmware,
                caps,
            )
            .is_ok()
            && let Some(pcb) = table.find_mut_by_app(startup_app)
        {
            pcb.set_state(ProcState::Running);
        }

        unsafe {
            core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
            core::ptr::write(core::ptr::addr_of_mut!((*dst).active_app_id), startup_app);
            core::ptr::write(core::ptr::addr_of_mut!((*dst).previous_app), None);
            core::ptr::write(core::ptr::addr_of_mut!((*dst).nav_stack), NavStack::new());
            core::ptr::write(core::ptr::addr_of_mut!((*dst).owned_key), None);
            core::ptr::write(
                core::ptr::addr_of_mut!((*dst).lock_mgr),
                KeypadLockManager::new(),
            );
        }
    }

    pub fn new(startup_app: usize) -> Self {
        let mut uninit = core::mem::MaybeUninit::<Self>::uninit();
        unsafe {
            Self::init_in_place(uninit.as_mut_ptr(), startup_app);
            uninit.assume_init()
        }
    }

    #[inline(always)]
    pub fn proc_table(&self) -> &'static ProcessTable<MAX_PROCESSES> {
        proc_table()
    }

    #[inline(always)]
    pub fn proc_table_mut(&mut self) -> &'static mut ProcessTable<MAX_PROCESSES> {
        proc_table_mut()
    }

    pub fn is_keypad_locked(&self) -> bool {
        self.lock_mgr.is_locked
    }

    #[inline(always)]
    pub fn is_lock_overlay_active(&self) -> bool {
        self.lock_mgr.is_overlay_active()
    }

    #[inline(always)]
    pub fn is_lock_overlay_animating(&self) -> bool {
        self.lock_mgr.is_animating()
    }

    pub fn is_f_active(&self) -> bool {
        self.lock_mgr.is_f_active
    }

    pub fn toggle_keypad_lock(&mut self) {
        self.lock_mgr.toggle_lock();
    }

    pub fn take_sleep_requested(&mut self) -> bool {
        let req = self.lock_mgr.sleep_requested;
        self.lock_mgr.sleep_requested = false;
        req
    }

    pub fn reset_hold_tracking(&mut self) {
        self.lock_mgr.reset_hold_tracking();
    }

    pub fn active_app_id(&self) -> usize {
        self.active_app_id
    }

    pub fn set_startup_app(&mut self, app_id: usize) {
        if self.active_app_id != app_id {
            let prev = self.active_app_id;
            self.active_app_id = app_id;
            let table = proc_table_mut();
            if let Some(pcb) = table.find_mut_by_app(prev) {
                let name = crate::AppRegistry::descriptor(app_id)
                    .map(|m| m.name)
                    .unwrap_or("App");
                pcb.name.clear();
                let _ = pcb.name.push_str(name);
                pcb.app_id = app_id as u8;
            }
        }
    }

    /// Reset auto-lock inactivity countdown on external user or hardware activity.
    pub fn notify_activity(&mut self) {
        self.lock_mgr.reset_input_tracking();
    }

    fn tick_background_services(&mut self) -> bool {
        #[cfg(all(feature = "krx_native", not(test)))]
        {
            crate::runtime::background::BgManager::tick_system(py32_hal::delay::millis())
        }
        #[cfg(not(all(feature = "krx_native", not(test))))]
        {
            false
        }
    }

    fn quench_app_radio(app_id: usize) {
        crate::services::abort_dac_tone();
        // The BK4829 bit-banged bus has no host twin; lifecycle tests exercise the rest.
        #[cfg(not(test))]
        {
            let radio = crate::services::radio_mut();
            if radio.is_tx() {
                radio.request_tx_stop();
            }
            radio.set_agc_enabled(true);
            radio.set_monitor(false);
            if app_id >= crate::AppRegistry::count()
                && let Some(pcb) = proc_table().find_by_app(app_id)
            {
                radio.revoke_actor(kernel::service::radio::Actor::Proc(pcb.pid.0));
            }
        }
        #[cfg(test)]
        let _ = app_id;
    }

    fn reap_dynamic_app(app_id: usize) {
        if let Some(pcb) = proc_table().find_by_app(app_id) {
            reap_pid_only(pcb.pid);
        }
        crate::AppRegistry::unregister_dynamic();
    }

    #[inline(always)]
    pub fn is_home_active(&self) -> bool {
        if self.active_app_id == APP_ID_LAUNCHER {
            return true;
        }
        #[cfg(all(not(test), feature = "krx_native"))]
        {
            crate::runtime::native_runner::active_pkg_matches("/apps/home.pkg")
        }
        #[cfg(not(all(not(test), feature = "krx_native")))]
        false
    }

    fn return_to_home(&mut self) {
        #[cfg(all(not(test), feature = "filesystem", feature = "krx_native"))]
        {
            if crate::runtime::native_runner::active_pkg_matches("/apps/home.pkg") {
                return;
            }
            if crate::services::storage_mut()
                .file_size("/apps/home.pkg")
                .is_ok()
                && launch_krx_shortcut("/apps/home.pkg")
            {
                return;
            }
        }
        self.switch_app_internal(APP_ID_LAUNCHER, false);
    }

    /// Reap a running dynamic `/apps/home.pkg` and reload it (or fall back to failsafe
    /// `APP_ID_LAUNCHER` if deleted). Used after `/apps/` mutations over RigWire so P1 paging
    /// never reads a stale/deleted flash inode and newly sideloaded apps appear immediately.
    #[cfg(all(not(test), feature = "krx_native"))]
    pub fn reload_dynamic_home(&mut self) {
        if self.active_app_id >= crate::AppRegistry::count()
            && crate::runtime::native_runner::active_pkg_matches("/apps/home.pkg")
        {
            unsafe { crate::runtime::native_runner::force_teardown_stale_slot() };
            Self::reap_dynamic_app(self.active_app_id);
            self.return_to_home();
        }
    }

    /// Force-quit an active dynamic app whose backing `/apps/*.pkg` was overwritten or deleted
    /// without invoking its stale `KRX_OP_EXIT` handler, then return cleanly to Home.
    #[cfg(all(not(test), feature = "krx_native"))]
    pub fn force_close_stale_active_app(&mut self) {
        if self.is_home_active() {
            return;
        }
        unsafe { crate::runtime::native_runner::force_teardown_stale_slot() };
        self.force_close_active_app();
    }

    pub fn force_close_active_app(&mut self) {
        if self.is_home_active() {
            return;
        }
        let closing_app = self.active_app_id;
        Self::quench_app_radio(closing_app);
        // Any sheet/dialog belongs to the app being killed: drop it without delivering a result.
        crate::orchestrator::compositor::active_modal_mut().dismiss();
        self.lock_mgr.clear_f_active();
        self.lock_mgr.reset_input_tracking();
        self.nav_stack.clear();
        clear_krx_return_stack();
        if closing_app >= crate::AppRegistry::count() {
            Self::reap_dynamic_app(closing_app);
        } else if let Some(pcb) = proc_table_mut().find_mut_by_app(closing_app) {
            pcb.set_state(ProcState::Stopped);
        }
        self.return_to_home();
        // `switch_app_internal` already sinks MENU/5/EXIT; the trailing EXIT release of the
        // completed hold is therefore swallowed and can never pop Home or reach the launcher.
        crate::services::play_dialog_sound(crate::services::melody::DialogSoundType::Success);
    }
}

use kernel::shell::FilterFlow;

impl Orchestrator {
    fn handle_f_key_action(&mut self, code: KeyCode) {
        self.lock_mgr.clear_f_active();
        if code == KeyCode::Exit {
            if !self.is_home_active() {
                self.nav_stack.clear();
                self.return_to_home();
                crate::services::play_dialog_sound(
                    crate::services::melody::DialogSoundType::Success,
                );
            }
            return;
        }

        let slot = match code {
            KeyCode::Key0 => Some(14),
            KeyCode::Star => Some(15),
            KeyCode::Menu => Some(16),
            KeyCode::Side1 => Some(17),
            KeyCode::Side2 => Some(18),
            _ => code
                .to_digit()
                .filter(|&d| d >= 1)
                .map(|d| 5 + (d - 1) as usize),
        };
        let cur_ctx = crate::apps::shortcut::active_context(self.active_app_id);
        let target_id = slot.map_or(0, |i| {
            crate::apps::shortcut::resolve_slot(&crate::services::config().keys, i, cur_ctx)
        });
        self.execute_shortcut_target(target_id, true);
    }

    pub fn execute_shortcut_target(&mut self, target_id: u16, warn_if_empty: bool) -> bool {
        let cat = crate::apps::launcher::catalog::get_catalog();
        #[cfg(feature = "filesystem")]
        if (target_id & 0x8000) != 0 && !cat.scanned {
            cat.scan(crate::services::storage_mut());
        }
        match crate::apps::shortcut::resolve(target_id, cat) {
            crate::apps::shortcut::ResolvedShortcut::Builtin(cmd) => {
                self.process_ipc_command(cmd);
                true
            }
            crate::apps::shortcut::ResolvedShortcut::App { path, action_id } => {
                #[cfg(feature = "krx_native")]
                if self.active_app_id >= crate::AppRegistry::count()
                    && crate::runtime::native_runner::active_pkg_matches(path)
                {
                    if action_id != 0 {
                        crate::runtime::native_runner::dispatch_action(action_id);
                    }
                    return true;
                }
                launch_krx_shortcut_arg(path, action_id as u32)
            }
            crate::apps::shortcut::ResolvedShortcut::None => {
                if warn_if_empty {
                    crate::services::play_dialog_sound(
                        crate::services::melody::DialogSoundType::Warning,
                    );
                }
                false
            }
        }
    }

    #[inline(never)]
    fn filter_keypad_lock(&mut self, event: &Event) -> FilterFlow {
        let was_locked = self.lock_mgr.is_locked;
        let was_f_active = self.lock_mgr.is_f_active;
        let was_f_drawer_animating = self.lock_mgr.is_f_drawer_animating();
        let was_overlay = self.lock_mgr.is_overlay_active();

        let is_modal_active = crate::orchestrator::compositor::active_modal_mut().is_active();
        let can_sleep = !self.lock_mgr.is_locked && self.is_home_active() && !is_modal_active;

        let cfg = crate::services::config();
        let intercepted = self.lock_mgr.handle_event(
            event,
            cfg.keys.hold_delay_ms(),
            cfg.keys.f_key_timeout_ms(),
            cfg.keys.auto_lock_ms(),
            can_sleep,
        );

        if cfg.keys.f_drawer == 0 {
            self.lock_mgr.snap_f_drawer(true);
        } else if !cfg.display.animations_enabled() {
            self.lock_mgr.snap_f_drawer(false);
        }

        if self.lock_mgr.force_close_requested {
            self.lock_mgr.force_close_requested = false;
            self.force_close_active_app();
            self.lock_mgr.reset_hold_tracking();
            return FilterFlow::Stop(true);
        }

        let state_changed = was_locked != self.lock_mgr.is_locked
            || was_f_active != self.lock_mgr.is_f_active
            || was_f_drawer_animating
            || self.lock_mgr.is_f_drawer_animating()
            || was_overlay != self.lock_mgr.is_overlay_active();

        if was_locked != self.lock_mgr.is_locked {
            if self.lock_mgr.is_locked {
                crate::services::play_dialog_sound(crate::services::melody::DialogSoundType::Lock);
            } else {
                crate::services::wake_display();
                crate::services::play_dialog_sound(
                    crate::services::melody::DialogSoundType::Unlock,
                );
            }
        } else if !was_f_active && self.lock_mgr.is_f_active {
            // Give the active app first dibs on short-press `KeyF` (e.g. script editor, textinput,
            // clock, hexview). If the app consumes `KeyF`, sink it so the F-shortcut drawer never opens.
            let f_ev = Event::Key {
                code: KeyCode::KeyF,
                state: KeyState::Pressed,
            };
            if crate::AppRegistry::on_event(self.active_app_id, &f_ev) == EventResult::Consumed {
                self.lock_mgr.clear_f_active();
                self.lock_mgr.snap_f_drawer(true);
                return FilterFlow::Stop(true);
            }
            crate::services::play_dialog_sound(crate::services::melody::DialogSoundType::Prompt);
        }

        if intercepted {
            return FilterFlow::Stop(true);
        }

        // When locked, any non-intercepted key event (except Ptt, Side1, Side2) must be sunk
        if self.lock_mgr.is_locked {
            if let Event::Key { code, .. } = *event {
                if !matches!(
                    code,
                    KeyCode::Ptt | KeyCode::Side1 | KeyCode::Side2 | KeyCode::Side3
                ) {
                    return FilterFlow::Stop(state_changed);
                }
            }
        }

        if state_changed {
            FilterFlow::DirtyContinue
        } else {
            FilterFlow::Continue
        }
    }

    fn update_key_ownership(&mut self, event: &Event, status: EventResult) {
        if let Event::Key { code, state } = *event {
            if state == KeyState::Pressed {
                self.owned_key = if status == EventResult::Consumed {
                    Some(code)
                } else {
                    None
                };
            } else if state == KeyState::Released && self.owned_key == Some(code) {
                self.owned_key = None;
            }
        }
    }

    fn handle_system_audio_events(&self, event: &Event) {
        use crate::services::melody::DialogSoundType;
        let sound = match event {
            Event::Charging(true) => Some(DialogSoundType::Charging),
            #[cfg(feature = "usb")]
            Event::Usb(usb_ev) => match usb_ev {
                kernel::event::UsbEvent::Connected | kernel::event::UsbEvent::Resumed => {
                    Some(DialogSoundType::UsbConnect)
                }
                kernel::event::UsbEvent::Disconnected | kernel::event::UsbEvent::Suspended => {
                    Some(DialogSoundType::UsbDisconnect)
                }
                _ => None,
            },
            #[cfg(feature = "radio")]
            Event::Bus(bus_evt)
                if bus_evt.topic == kernel::ipc::Topic::RADIO
                    && crate::services::config().audio.key_beep != 0 =>
            {
                match crate::services::radio::RadioEvent::from_bus_event(bus_evt) {
                    Some(crate::services::radio::RadioEvent::TotWarning { .. }) => {
                        Some(DialogSoundType::Warning)
                    }
                    Some(crate::services::radio::RadioEvent::TotExpired) => {
                        Some(DialogSoundType::Error)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(s) = sound {
            crate::services::play_dialog_sound(s);
        }
    }

    fn filter_hotkeys_and_system(&mut self, event: &Event) -> FilterFlow {
        #[cfg(all(feature = "krx_native", not(test)))]
        if let Event::Key { code, state } = *event
            && code != KeyCode::Ptt
        {
            let op = (code as u32)
                | ((state as u32) << 8)
                | (u32::from(self.lock_mgr.is_f_active) << 16);
            if crate::runtime::syscall::service::dispatch_kernel_hook(
                ::abi::hook::INPUT_FILTER,
                op,
                core::ptr::null(),
            ) == Some(1)
            {
                return FilterFlow::Stop(true);
            }
        }
        if let Event::Key {
            code,
            state: KeyState::Pressed,
        } = *event
        {
            if self.lock_mgr.is_f_active {
                self.handle_f_key_action(code);
                return FilterFlow::Stop(true);
            }
            let key_beep = crate::services::config().audio.key_beep;
            if code != KeyCode::Ptt && code != KeyCode::KeyF && key_beep != 0 {
                crate::services::play_beep(crate::services::melody::BeepType::from_u8(key_beep));
            }
        }

        self.handle_system_audio_events(event);

        if matches!(event, Event::Tick) && self.tick_background_services() {
            return FilterFlow::DirtyContinue;
        }

        if let Event::Sys(sys_evt) = *event {
            if self.handle_kernel_sys_event(sys_evt) {
                return FilterFlow::Stop(true);
            }
        }

        FilterFlow::Continue
    }

    pub fn dispatch_event(&mut self, event: Event) -> bool {
        if filter_sunk_keys(&event) {
            self.lock_mgr.reset_input_tracking();
            return false;
        }
        let mut handled = false;
        #[cfg(any(test, not(feature = "krx_native")))]
        if matches!(
            event,
            Event::Key {
                state: KeyState::Pressed,
                ..
            }
        ) {
            let modal = crate::orchestrator::compositor::active_modal_mut();
            if modal.toast.is_active {
                modal.toast.dismiss();
                handled = true;
            }
        }
        #[cfg(any(test, not(feature = "krx_native")))]
        if matches!(event, Event::Tick)
            && crate::orchestrator::compositor::active_modal_mut()
                .tick(gfx::views::repeater::tick_dt_ms())
        {
            handled = true;
        }
        macro_rules! run_step {
            ($step:expr) => {
                match $step {
                    FilterFlow::Continue => false,
                    FilterFlow::DirtyContinue => {
                        handled = true;
                        false
                    }
                    FilterFlow::Stop(res) => {
                        handled |= res;
                        true
                    }
                }
            };
        }
        let _ = run_step!(self.filter_modal_event(&event))
            || run_step!(self.filter_keypad_lock(&event))
            || run_step!(self.filter_hotkeys_and_system(&event))
            || run_step!(self.filter_active_app(&event));
        handled
    }

    fn filter_active_app(&mut self, event: &Event) -> FilterFlow {
        #[cfg(feature = "krx_native")]
        if let Event::Key { code, state } = *event
            && crate::runtime::background::BgManager::overlay_dispatch(
                kernel::proc::abi::KRX_OP_EVENT,
                code as u8,
                state as u8,
            )
        {
            return FilterFlow::Stop(true);
        }
        let prev_app = self.active_app_id;

        let is_key = matches!(*event, Event::Key { .. });
        let is_key_owned = match *event {
            Event::Key { code, .. } => self.owned_key == Some(code),
            _ => false,
        };

        // Forward event to active foreground app
        let status = crate::AppRegistry::on_event(self.active_app_id, event);
        record_proc_event_and_stack(self.active_app_id);

        // Track key ownership or release
        self.update_key_ownership(event, status);

        // An app that consumes a held EXIT handled it locally (e.g. leaving an editor):
        // cancel the global close/sleep hold and swallow the trailing release.
        if status == EventResult::Consumed
            && matches!(
                event,
                Event::Key {
                    code: KeyCode::Exit,
                    state: KeyState::Held
                }
            )
        {
            self.lock_mgr.reset_hold_tracking();
            sink_exit_key();
        }

        // If foreground app consumed the event or owns this key, it is sunk.
        // Exception: when an app consumes EXIT Pressed (so hold-to-close can arm) and then
        // returns Ignored on EXIT Released at its root page, allow global EXIT pop to fire.
        let exit_release_ignored = matches!(
            event,
            Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Released
            }
        ) && status != EventResult::Consumed;
        if !exit_release_ignored && (status == EventResult::Consumed || is_key_owned) {
            if is_key {
                self.lock_mgr.reset_input_tracking();
            }
            return FilterFlow::Stop(
                status == EventResult::Consumed || self.active_app_id != prev_app,
            );
        }

        // Global navigation shortcuts & hotkeys (only if foreground app ignored the event and does not own the key)
        self.handle_global_shortcuts(*event);
        FilterFlow::Stop(self.active_app_id != prev_app || exit_release_ignored)
    }

    fn pop_active_app(&mut self) {
        if self.is_home_active() {
            return;
        }
        sink_modal_keys();
        self.lock_mgr.reset_input_tracking();
        #[cfg(all(feature = "filesystem", feature = "krx_native"))]
        if let Some((caller, nav)) = pop_krx_return() {
            if !nav.is_empty() {
                crate::runtime::syscall::service::restore_ipc_nav(nav);
            }
            if launch_krx_shortcut_arg(caller, 0) {
                return;
            }
        }
        while let Some(prev) = self.nav_stack.pop() {
            let is_valid = if prev < crate::AppRegistry::count() {
                true
            } else if prev < crate::AppRegistry::app_count() {
                crate::AppRegistry::is_dynamic_loaded()
            } else {
                false
            };
            if prev != self.active_app_id && is_valid {
                if prev == APP_ID_LAUNCHER {
                    self.return_to_home();
                } else {
                    self.switch_app_internal(prev, false);
                }
                return;
            }
        }
        self.return_to_home();
    }

    #[cold]
    #[inline(never)]
    fn handle_fault_modal_result(&mut self, is_confirmed: bool) {
        #[cfg(feature = "krx_native")]
        let mut faulted_home = false;
        #[cfg(feature = "krx_native")]
        if let Some(pkg) = crate::runtime::fault::fault_pkg_path() {
            faulted_home = pkg == "/apps/home.pkg";
            let retried = is_confirmed && launch_krx_shortcut_arg(pkg, 0);
            crate::runtime::fault::clear_fault_pkg();
            if retried {
                return;
            }
        }
        #[cfg(not(feature = "krx_native"))]
        let _ = is_confirmed;
        #[cfg(feature = "krx_native")]
        if !faulted_home {
            self.return_to_home();
            return;
        }
        self.switch_app_internal(APP_ID_LAUNCHER, false);
    }

    #[inline(never)]
    fn filter_modal_event(&mut self, event: &Event) -> FilterFlow {
        let modal_mut = crate::orchestrator::compositor::active_modal_mut();
        if !modal_mut.is_active() {
            return FilterFlow::Continue;
        }
        // The modal owns input now: a pending EXIT/`#` hold would otherwise resume after the
        // modal closes (its release never reaches the lock manager) and fire a phantom
        // force-quit / lock. Drop it and sink the stale key.
        if self.lock_mgr.abort_hold() == Some(KeyCode::Exit) {
            sink_exit_key();
        }
        if let Event::Key {
            code: KeyCode::Ptt,
            state,
        } = *event
        {
            if state == KeyState::Released {
                crate::services::handle_system_ptt(KeyState::Released);
            } else {
                sink_key(KeyCode::Ptt);
            }
        }
        let tag = modal_mut.tag;
        if let Some(res) = modal_mut.handle_event(event) {
            if let Event::Key {
                code,
                state: KeyState::Pressed,
            } = *event
            {
                sink_key(code);
            }

            if tag == TAG_FAULT_CONFIRM {
                let is_confirmed = matches!(res, kernel::app::ModalResult::Confirmed(_));
                modal_mut.dismiss();
                self.handle_fault_modal_result(is_confirmed);
            } else if tag != crate::orchestrator::compositor::TAG_SYSTEM_ALERT {
                crate::AppRegistry::on_modal_result(self.active_app_id, &res);
            }

            if modal_mut.is_active() && modal_mut.tag == tag {
                modal_mut.dismiss();
            }

            if tag == crate::orchestrator::compositor::TAG_SYSTEM_ALERT && self.is_home_active() {
                crate::orchestrator::compositor::present_next_system_alert();
            }
        }
        self.lock_mgr.reset_input_tracking();
        FilterFlow::Stop(true)
    }

    fn handle_global_shortcuts(&mut self, event: Event) {
        let cur_ctx = crate::apps::shortcut::active_context(self.active_app_id);
        let mut fire_slot: Option<u16> = None;
        match event {
            Event::Key {
                code: KeyCode::Ptt,
                state,
            } => {
                crate::services::handle_system_ptt(state);
                return;
            }
            Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Released,
            } => {
                if self.active_app_id != APP_ID_LAUNCHER {
                    self.pop_active_app();
                }
                return;
            }
            Event::Key {
                code: code @ (KeyCode::Side1 | KeyCode::Side2),
                state,
            } => {
                let (held, base_slot) = if code == KeyCode::Side1 {
                    (&mut self.side1_held, 0usize)
                } else {
                    (&mut self.side2_held, 2usize)
                };
                let keys = &crate::services::config().keys;
                let long = crate::apps::shortcut::resolve_slot(keys, base_slot + 1, cur_ctx);
                let short = crate::apps::shortcut::resolve_slot(keys, base_slot, cur_ctx);
                fire_slot = Self::handle_side_key(held, state, long, short);
            }
            Event::Key {
                code: KeyCode::Menu,
                state: KeyState::Held,
            } => {
                fire_slot = Some(crate::apps::shortcut::resolve_slot(
                    &crate::services::config().keys,
                    4,
                    cur_ctx,
                ));
            }
            Event::Key {
                code: KeyCode::Band,
                state: KeyState::Pressed,
            } => {
                if self.active_app_id != APP_ID_VFO {
                    self.switch_app_internal(APP_ID_VFO, true);
                }
                return;
            }
            _ => {}
        }
        if let Some(target_id) = fire_slot {
            self.execute_shortcut_target(target_id, false);
        }
    }

    #[inline(never)]
    fn handle_kernel_sys_event(&mut self, sys_evt: kernel::ipc::SysEvent) -> bool {
        if sys_evt.target == ipc_target::KERNEL {
            #[cfg(feature = "krx_native")]
            {
                let mut msg = kernel::ipc::KrxIpcMessage::empty();
                if crate::runtime::syscall::service::ipc_channel_mut()
                    .poll_into(ipc_target::KERNEL, &mut msg)
                {
                    let mut ack_byte = [0u8; 1];
                    let ack: Option<&[u8]> = match msg.msg_type {
                        ipc_msg_type::APP_SWITCH if msg.payload_len > 0 => {
                            let target_app = msg.payload[0] as usize;
                            self.switch_app(target_app);
                            ack_byte[0] = target_app as u8;
                            Some(&ack_byte)
                        }
                        ipc_msg_type::PING => Some(b"PONG"),
                        ipc_msg_type::DAEMON_STOP if msg.payload_len > 0 => {
                            let pid = kernel::proc::Pid(msg.payload[0]);
                            crate::runtime::background::BgManager::stop_pid(pid);
                            if let Some(pcb) = proc_table_mut().find_mut(pid) {
                                pcb.set_state(ProcState::Dormant);
                            }
                            Some(&ack_byte)
                        }
                        _ => None,
                    };
                    if let Some(reply_payload) = ack
                        && (msg.flags & ipc_flags::NEED_ACK) != 0
                    {
                        msg.make_reply_in_place(reply_payload, false);
                        let _ = crate::runtime::syscall::service::ipc_channel_mut()
                            .send_from(&msg, msg.sender_pid);
                    }
                    return true;
                }
            }
        } else if sys_evt.target != 0 {
            return false;
        }

        let cmd = Shortcut::from(sys_evt);
        if cmd != Shortcut::None {
            self.process_ipc_command(cmd);
            return true;
        }
        false
    }

    fn handle_side_key(
        held_flag: &mut bool,
        state: KeyState,
        long_cfg: u16,
        short_cfg: u16,
    ) -> Option<u16> {
        match state {
            KeyState::Held => {
                *held_flag = true;
                Some(long_cfg)
            }
            KeyState::Released => {
                let fired = !*held_flag;
                *held_flag = false;
                if fired { Some(short_cfg) } else { None }
            }
            _ => None,
        }
    }

    pub fn switch_app(&mut self, app_id: usize) {
        self.switch_app_internal(app_id, true);
    }

    #[inline(never)]
    fn switch_app_internal(&mut self, app_id: usize, push_history: bool) {
        if app_id < crate::AppRegistry::app_count() {
            if self.active_app_id < crate::AppRegistry::app_count() {
                let is_dyn_reload =
                    self.active_app_id == app_id && app_id >= crate::apps::AppRegistry::count();
                if !is_dyn_reload {
                    if let Some(pcb) = proc_table_mut().find_mut_by_app(self.active_app_id) {
                        pcb.set_state(ProcState::Suspended);
                    }
                    crate::AppRegistry::on_exit(self.active_app_id);
                    if self.active_app_id >= crate::apps::AppRegistry::count() {
                        Self::reap_dynamic_app(self.active_app_id);
                    }
                }
            }
            if self.active_app_id != app_id {
                if push_history && self.active_app_id != APP_ID_LAUNCHER {
                    self.nav_stack.push(self.active_app_id);

                    // Dynamic Max Foreground Apps & RAM cache trimming
                    let max_apps = kernel::sys::SystemDiagnostics::dynamic_max_foreground_apps();
                    let _ = self.nav_stack.trim_oldest(max_apps.saturating_sub(1));
                }
                self.previous_app = Some(self.active_app_id);
            }
            if app_id == APP_ID_LAUNCHER {
                self.nav_stack.clear();
                clear_krx_return_stack();
            }
            self.active_app_id = app_id;
            self.owned_key = None;
            self.lock_mgr.reset_input_tracking();
            self.lock_mgr.reset_hold_tracking();
            sink_modal_keys();

            // Track process activation in PCB table
            let table = proc_table_mut();
            if table.find_mut_by_app(app_id).is_none() {
                let name = crate::AppRegistry::descriptor(app_id)
                    .map(|m| m.name)
                    .unwrap_or("App");
                let caps = crate::AppRegistry::required_caps(app_id);
                let exec_type = if app_id >= crate::apps::AppRegistry::count() {
                    ExecType::RelocatableNative
                } else {
                    ExecType::StaticFirmware
                };
                let _ = table.spawn_or_recycle(
                    name,
                    app_id,
                    kernel::sched::Priority::Ui,
                    exec_type,
                    caps,
                );
            }
            if let Some(pcb) = table.find_mut_by_app(app_id) {
                pcb.set_state(ProcState::Running);
            }

            crate::AppRegistry::on_start(self.active_app_id);
        }
    }

    pub fn process_ipc_command(&mut self, cmd: Shortcut) {
        match cmd {
            Shortcut::None => {}
            Shortcut::LaunchApp(id) => {
                #[cfg(all(not(test), feature = "filesystem", feature = "krx_native"))]
                {
                    if id as usize == APP_ID_LAUNCHER {
                        self.return_to_home();
                        return;
                    }
                    let pkg_path = match id as usize {
                        APP_ID_VFO => Some("/apps/vfo.pkg"),
                        APP_ID_SETTINGS => Some("/apps/settings.pkg"),
                        _ => None,
                    };
                    if let Some(path) = pkg_path {
                        let _ = launch_krx_shortcut(path);
                        return;
                    }
                }
                self.switch_app(id as usize);
            }
            Shortcut::CloseApp => self.pop_active_app(),
            Shortcut::LaunchPendingPkg => {
                #[cfg(all(feature = "filesystem", feature = "krx_native"))]
                if let Some((path, arg)) = crate::runtime::syscall::service::take_pending_launch() {
                    let _ = launch_krx_shortcut_arg(path, arg);
                }
            }
            Shortcut::Flashlight => {
                if bsp::pins::HAS_FLASHLIGHT {
                    if bsp::pins::FLASHLIGHT.is_high() {
                        bsp::pins::FLASHLIGHT.set_low();
                    } else {
                        bsp::pins::FLASHLIGHT.set_high();
                    }
                }
            }
            Shortcut::LockKeypad => self.toggle_keypad_lock(),
            Shortcut::Sleep => {
                if !crate::system::is_headless() {
                    self.lock_mgr.sleep_requested = true;
                }
            }
            Shortcut::TxLock => {
                let cfg = crate::master_config();
                let locked = cfg.system.tx_lock == 0;
                TX_LOCK_SHORTCUT_ICON.store(locked, core::sync::atomic::Ordering::Relaxed);
                let _ = cfg.prop_set(::abi::prop::TX_LOCK, u8::from(locked));
                crate::orchestrator::compositor::active_modal_mut()
                    .show_toast(if locked { "TX Lock" } else { "TX Open" }, 1000);
                crate::services::play_dialog_sound(if locked {
                    crate::services::melody::DialogSoundType::Warning
                } else {
                    crate::services::melody::DialogSoundType::Success
                });
            }
            Shortcut::CycleColor => {
                if bsp::pins::HAS_RGB_BACKLIGHT {
                    let cfg = crate::master_config();
                    let next = (cfg.display.backlight_color + 1) % 7;
                    let _ = cfg.prop_set(::abi::prop::BACKLIGHT_COLOR, next);
                    let lbl = utils::format::nth_cstr(
                        ::abi::prop::options::BACKLIGHT_COLOR.as_bytes(),
                        next,
                    );
                    crate::orchestrator::compositor::active_modal_mut().show_toast(lbl, 900);
                }
            }
        }
    }

    #[inline]
    pub fn execute_shortcut(&mut self, action: Shortcut) {
        self.process_ipc_command(action);
    }

    pub fn render(&self, canvas: &mut Canvas) {
        OsCompositor::render(self.active_app_id, canvas, &self.lock_mgr);
    }

    pub fn is_animating(&self) -> bool {
        if crate::master_config_ref().display.ui_animations == 0 {
            return false;
        }
        if self.lock_mgr.is_animating() {
            return true;
        }
        unsafe {
            if (*core::ptr::addr_of!(crate::orchestrator::compositor::ACTIVE_MODAL)).is_animating()
            {
                return true;
            }
        }
        if self.active_app_id == APP_ID_LAUNCHER {
            return crate::apps::AppRegistry::launcher_ref().is_animating();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrator::compositor::test_guard::UiTestGuard;

    #[test]
    fn set_startup_app_updates_active_and_pcb() {
        let _guard = UiTestGuard::lock();
        let mut orch = Orchestrator::new(crate::apps::APP_ID_LAUNCHER);
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_LAUNCHER);

        orch.set_startup_app(crate::apps::APP_ID_VFO);
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_VFO);

        let table = orch.proc_table();
        assert!(table.find_by_app(crate::apps::APP_ID_LAUNCHER).is_none());
        let pcb = table
            .find_by_app(crate::apps::APP_ID_VFO)
            .expect("startup app PCB updated to new app_id");
        assert_eq!(pcb.app_id as usize, crate::apps::APP_ID_VFO);
    }

    #[test]
    fn init_in_place_initializes_active_app_without_corruption() {
        let _guard = UiTestGuard::lock();
        let mut uninit = core::mem::MaybeUninit::<Orchestrator>::uninit();
        unsafe {
            Orchestrator::init_in_place(uninit.as_mut_ptr(), crate::apps::APP_ID_SETTINGS);
        }
        let orch = unsafe { uninit.assume_init() };
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_SETTINGS);
    }

    #[test]
    fn force_close_dismisses_modal_returns_home_and_sinks_trailing_exit() {
        let _guard = UiTestGuard::lock();
        let mut orch = Orchestrator::new(crate::apps::APP_ID_LAUNCHER);
        orch.set_startup_app(crate::apps::APP_ID_SETTINGS);
        crate::orchestrator::compositor::active_modal_mut().show_popup(1, "Busy", "Working");
        assert!(crate::orchestrator::compositor::active_modal_mut().is_active());

        orch.force_close_active_app();

        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_LAUNCHER);
        assert!(!crate::orchestrator::compositor::active_modal_mut().is_active());
        let release = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        };
        assert!(
            key_sink::filter_sunk_keys(&release),
            "trailing EXIT release must be sunk"
        );
        key_sink::clear_sunk_keys();
    }

    #[test]
    fn reap_pid_resources_protects_core_daemons_and_cleans_user_process() {
        let _guard = UiTestGuard::lock();
        // Shares the global process table: keep PID lifecycle assertions in this one test.
        let mut orch = Orchestrator::new(crate::apps::APP_ID_LAUNCHER);
        // Zero fake static PCBs: only the resident Home launcher is initially spawned at PID 1.
        assert_eq!(orch.proc_table().active_count(), 1);
        let launcher_pid = orch
            .proc_table()
            .find_by_app(crate::apps::APP_ID_LAUNCHER)
            .expect("Home launcher PCB")
            .pid;
        assert!(!reap_pid_resources(0));
        assert!(!reap_pid_resources(launcher_pid.0));

        // Spawn user KRX process with an active lease.
        let pid = orch
            .proc_table_mut()
            .spawn(
                "Worker",
                77,
                kernel::sched::Priority::Ui,
                ExecType::RelocatableNative,
                CapabilitySet::empty(),
            )
            .expect("worker slot");
        assert!(pid.0 >= 2);
        assert!(
            lease_manager_mut()
                .acquire(pid, kernel::proc::LeaseKind::RadioRx, 1000, 0)
                .is_ok()
        );

        assert!(reap_pid_resources(pid.0));
        assert!(
            lease_manager()
                .holder(kernel::proc::LeaseKind::RadioRx)
                .is_none()
        );
        assert_eq!(orch.proc_table().find(pid).unwrap().state, ProcState::Dead);

        // Dynamic (KRX) apps get their Pid from the process table, never from the app index.
        let dyn_app = crate::AppRegistry::count();
        let dyn_pid = orch
            .proc_table_mut()
            .spawn_or_recycle(
                "Krx",
                dyn_app,
                kernel::sched::Priority::Ui,
                ExecType::RelocatableNative,
                CapabilitySet::empty(),
            )
            .expect("dynamic slot");
        assert!(dyn_pid.0 >= 2);
        assert_eq!(orch.proc_table().find_by_app(dyn_app).unwrap().pid, dyn_pid);

        // Transient modules run as Pid(0), which owns nothing: reaping it leaves processes intact.
        let active_before = orch.proc_table().active_count();
        reap_pid_only(kernel::proc::Pid(0));
        assert_eq!(orch.proc_table().active_count(), active_before);

        reap_pid_only(dyn_pid);
        assert_eq!(
            orch.proc_table().find(dyn_pid).unwrap().state,
            ProcState::Dead
        );
    }

    #[test]
    fn krx_return_stack_preserves_nested_callers_and_nav_frames() {
        let _guard = UiTestGuard::lock();
        clear_krx_return_stack();
        let nav_settings: [u8; 10] = [1, 4, 2, 0, 4, 1, 2, 0, 21, 5];
        let nav_power: [u8; 10] = [2, 0, 3, 1, 0, 0, 0, 0, 0, 0];

        push_krx_return("/apps/settings.pkg", &nav_settings);
        push_krx_return("/apps/power.mod", &nav_power);

        let (p1, n1) = pop_krx_return().expect("pop power");
        assert_eq!(p1, "/apps/power.mod");
        assert_eq!(n1, &nav_power);

        let (p2, n2) = pop_krx_return().expect("pop settings");
        assert_eq!(p2, "/apps/settings.pkg");
        assert_eq!(n2, &nav_settings);

        assert!(pop_krx_return().is_none());
    }

    #[test]
    fn force_quit_requires_sustained_hold_and_respects_modals() {
        let _guard = UiTestGuard::lock();
        key_sink::clear_sunk_keys();
        crate::orchestrator::compositor::active_modal_mut().dismiss();
        let mut orch = Orchestrator::new(crate::apps::APP_ID_LAUNCHER);
        orch.switch_app(crate::apps::APP_ID_SETTINGS);
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_SETTINGS);

        // Ensure default hold_delay (350ms -> 1000ms Force Quit start).
        crate::master_config().keys.hold_delay = 1;

        // 1. Hold EXIT for 850ms: Force Quit overlay must NOT appear; releasing returns normally.
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        });
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        });
        for _ in 0..17 {
            orch.dispatch_event(Event::Tick);
            assert!(
                !orch.is_lock_overlay_active(),
                "Force Quit overlay must not open before 1000ms"
            );
        }
        // Release before Force Quit opens -> normal exit back to Launcher.
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        });
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_LAUNCHER);

        // 2. Re-enter Settings, hold EXIT past 1000ms -> Force Quit opens; release early -> stays in Settings.
        orch.switch_app(crate::apps::APP_ID_SETTINGS);
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        });
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        });
        for _ in 0..24 {
            orch.dispatch_event(Event::Tick);
        }
        assert!(orch.is_lock_overlay_active());
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_SETTINGS);

        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        });
        assert_eq!(
            orch.active_app_id(),
            crate::apps::APP_ID_SETTINGS,
            "Cancelling Force Quit overlay must keep the app open"
        );
        for _ in 0..25 {
            orch.dispatch_event(Event::Tick);
        }
        assert!(!orch.is_lock_overlay_active());

        // 3. Modal opens mid-hold -> aborts Force Quit cleanly even if ticks continue.
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        });
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        });
        for _ in 0..22 {
            orch.dispatch_event(Event::Tick);
        }
        assert!(orch.is_lock_overlay_active());
        crate::orchestrator::compositor::active_modal_mut().show_popup(7, "Notice", "Hold aborted");
        orch.dispatch_event(Event::Tick);
        assert!(!orch.is_lock_overlay_active());
        crate::orchestrator::compositor::active_modal_mut().dismiss();
        for _ in 0..40 {
            orch.dispatch_event(Event::Tick);
        }
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_SETTINGS);

        // 4. Full sustained hold (~2000ms) -> Force Quit returns to Launcher and sinks release.
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        });
        orch.dispatch_event(Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        });
        for _ in 0..45 {
            orch.dispatch_event(Event::Tick);
        }
        assert_eq!(orch.active_app_id(), crate::apps::APP_ID_LAUNCHER);
        assert!(key_sink::filter_sunk_keys(&Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        }));
        key_sink::clear_sunk_keys();
    }

    #[test]
    fn monkey_test_orchestrator_input_and_lifecycle() {
        let _guard = UiTestGuard::lock();
        const KEYS: [KeyCode; 14] = [
            KeyCode::Exit,
            KeyCode::Menu,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::KeyF,
            KeyCode::Hash,
            KeyCode::Key0,
            KeyCode::Key1,
            KeyCode::Key5,
            KeyCode::Star,
            KeyCode::Band,
            KeyCode::Side1,
            KeyCode::Side2,
            KeyCode::Ptt,
        ];

        key_sink::clear_sunk_keys();
        crate::orchestrator::compositor::active_modal_mut().dismiss();
        crate::master_config().keys.hold_delay = 1;
        crate::master_config().keys.auto_lock = 0;

        let mut orch = Orchestrator::new(crate::apps::APP_ID_LAUNCHER);
        let mut canvas = Canvas::new();
        let mut rng: u32 = 0xC0DE_5EED;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        let mut down_mask: u32 = 0;

        for step in 0..3000usize {
            let r = next_u32();
            match r % 20 {
                0..=6 => {
                    orch.dispatch_event(Event::Tick);
                }
                7..=13 => {
                    let idx = ((r >> 8) as usize) % KEYS.len();
                    let code = KEYS[idx];
                    let bit = 1u32 << idx;
                    let state = if (down_mask & bit) == 0 {
                        down_mask |= bit;
                        KeyState::Pressed
                    } else if (r & 0x10000) != 0 {
                        KeyState::Held
                    } else {
                        down_mask &= !bit;
                        KeyState::Released
                    };
                    orch.dispatch_event(Event::Key { code, state });
                }
                14 => {
                    let delta = if (r & 0x100) == 0 { 1 } else { -1 };
                    orch.dispatch_event(Event::Encoder(delta));
                }
                15 => {
                    // Inject occasional stray key transitions to harden against noisy input.
                    let code = KEYS[((r >> 8) as usize) % KEYS.len()];
                    let state = match (r >> 16) % 3 {
                        0 => KeyState::Pressed,
                        1 => KeyState::Held,
                        _ => KeyState::Released,
                    };
                    orch.dispatch_event(Event::Key { code, state });
                }
                16 => {
                    let target = match (r >> 8) % 3 {
                        0 => crate::apps::APP_ID_LAUNCHER,
                        1 => crate::apps::APP_ID_VFO,
                        _ => crate::apps::APP_ID_SETTINGS,
                    };
                    orch.switch_app(target);
                }
                17 => {
                    let modal = crate::orchestrator::compositor::active_modal_mut();
                    if !modal.is_active() {
                        match (r >> 8) % 3 {
                            0 => modal.show_toast("Monkey", 300),
                            1 => modal.show_popup(10, "Monkey", "Dialog"),
                            _ => modal.show_confirm(11, "Confirm", "Continue?", "Yes", "No"),
                        }
                    } else {
                        modal.dismiss();
                    }
                }
                18 => {
                    if (r & 0x100) != 0 {
                        orch.force_close_active_app();
                    } else {
                        let _ = orch.take_sleep_requested();
                    }
                }
                _ => {
                    crate::master_config().keys.hold_delay = ((r >> 8) & 3) as u8;
                }
            }

            // Invariants checked on every single step.
            assert!(
                orch.active_app_id() < crate::AppRegistry::app_count(),
                "Invalid active_app_id at step {step}"
            );
            if orch.is_keypad_locked() {
                assert!(
                    !orch.is_f_active(),
                    "F+ must never be active while locked (step {step})"
                );
            }
            if orch.active_app_id() == crate::apps::APP_ID_LAUNCHER {
                assert!(
                    orch.nav_stack.is_empty(),
                    "Launcher must never retain stale nav_stack entries (step {step})"
                );
            }
            if (step & 31) == 0 {
                canvas.clear();
                orch.render(&mut canvas);
            }
        }

        // Release all held keys, dismiss any modal, unlock if locked, and tick to quiescence.
        crate::orchestrator::compositor::active_modal_mut().dismiss();
        for (idx, &code) in KEYS.iter().enumerate() {
            if (down_mask & (1u32 << idx)) != 0 {
                orch.dispatch_event(Event::Key {
                    code,
                    state: KeyState::Released,
                });
            }
        }
        if orch.is_keypad_locked() {
            orch.toggle_keypad_lock();
        }
        for _ in 0..120 {
            orch.dispatch_event(Event::Tick);
        }
        assert!(
            !orch.is_lock_overlay_animating(),
            "Lock/hold overlay failed to settle after monkey test quiescence"
        );
        key_sink::clear_sunk_keys();
    }
}
