//! Keypad Lock, Deep Sleep & Sticky Function Key State Handler
//!
//! Provides keypad lock protection, sticky F-key toggles, hold-to-sleep / hold-to-close,
//! and springy bottom-sheet overlays synchronized with the system menu aesthetic.

use gfx::Canvas;
use gfx::icons::Icon;
use gfx::views::{HoldProgress, TransitionProgress};
use kernel::event::{Event, KeyCode, KeyState};

const TOAST_DURATION_MS: u16 = 1800;
const SHEET_H: u8 = 36;

pub use kernel::shell::LockToast;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum HoldKind {
    Sleep = 0,
    CloseApp = 1,
    Unlock = 2,
    Lock = 3,
}

struct HoldSpec {
    icon: Icon,
    required_ms: u16,
}

utils::static_bytes!(
    static HOLD_STRINGS = b"\
Deep Sleep\0Hold EXIT\0\
Force Quit\0Hold EXIT\0\
Locked\0Hold to unlock\0\
Lock\0Hold to lock\0\
Keypad\0Unlocked\0";
);

static HOLD_SPECS: [HoldSpec; 4] = [
    HoldSpec {
        icon: Icon::Moon,
        required_ms: 1000,
    },
    HoldSpec {
        icon: Icon::Keypad,
        required_ms: 1000,
    },
    HoldSpec {
        icon: Icon::Lock,
        required_ms: 850,
    },
    HoldSpec {
        icon: Icon::Unlock,
        required_ms: 650,
    },
];

#[repr(C)]
pub struct KeypadLockManager {
    // ── Hot 1-byte scalars ──────────────────────────────────────────
    pub is_locked: bool,
    pub is_f_active: bool,
    pub sleep_requested: bool,
    pub force_close_requested: bool,
    held_confirmed: bool,
    is_long_press_triggered: bool,
    hold_ui_open: bool,
    hold_kind: HoldKind,
    toast: LockToast,
    held_code: Option<KeyCode>,

    // ── Shared animation & springy hold progress ────────────────────
    hold: HoldProgress,
    sheet_anim: TransitionProgress,
    f_drawer_anim: TransitionProgress,

    // ── 2-byte scalars ──────────────────────────────────────────────
    pub f_key_remaining_ms: u16,
    delay_elapsed_ms: u16,
    hold_start_threshold_ms: u16,
    toast_remaining_ms: u16,

    // ── 4-byte timing counters ──────────────────────────────────────
    last_tick_ms: u32,
    inactivity_ms: u32,
}

impl KeypadLockManager {
    pub const fn new() -> Self {
        Self {
            is_locked: false,
            is_f_active: false,
            sleep_requested: false,
            force_close_requested: false,
            held_confirmed: false,
            is_long_press_triggered: false,
            hold_ui_open: false,
            hold_kind: HoldKind::Sleep,
            toast: LockToast::None,
            held_code: None,
            hold: HoldProgress::new(),
            sheet_anim: TransitionProgress::closed(4),
            f_drawer_anim: TransitionProgress::closed(4),
            f_key_remaining_ms: 0,
            delay_elapsed_ms: 0,
            hold_start_threshold_ms: 550,
            toast_remaining_ms: 0,
            last_tick_ms: 0,
            inactivity_ms: 0,
        }
    }

    #[inline(always)]
    pub fn is_animating(&self) -> bool {
        self.hold_ui_open
            || self.hold.is_animating()
            || !self.sheet_anim.is_complete()
            || !self.f_drawer_anim.is_complete()
    }

    #[inline(always)]
    pub fn is_overlay_active(&self) -> bool {
        self.is_animating() || self.toast != LockToast::None
    }

    #[inline(always)]
    pub fn should_show_f_drawer(&self) -> bool {
        (self.is_f_active || self.f_drawer_anim.progress() > 0)
            && !self.is_locked
            && !self.hold_ui_open
            && self.toast == LockToast::None
    }

    #[inline(always)]
    pub fn is_f_drawer_animating(&self) -> bool {
        !self.f_drawer_anim.is_complete()
    }

    #[inline(always)]
    pub fn f_drawer_y_offset(&self, height: u8) -> i8 {
        self.f_drawer_anim.slide_offset(height)
    }

    pub fn clear_f_active(&mut self) {
        self.is_f_active = false;
        self.f_key_remaining_ms = 0;
        self.f_drawer_anim.close();
    }

    pub fn snap_f_drawer(&mut self, force_close: bool) {
        if force_close || !self.is_f_active {
            self.f_drawer_anim.reset_closed();
        } else {
            self.f_drawer_anim = TransitionProgress::completed(4);
        }
    }

    fn show_toast(&mut self, toast: LockToast) {
        self.toast = toast;
        self.toast_remaining_ms = TOAST_DURATION_MS;
        self.sheet_anim.open();
    }

    pub fn toggle_lock(&mut self) {
        self.is_locked = !self.is_locked;
        if self.is_locked {
            self.is_f_active = false;
            self.f_key_remaining_ms = 0;
            self.f_drawer_anim.reset_closed();
            self.show_toast(LockToast::Locked);
        } else {
            self.show_toast(LockToast::Unlocked);
        }
    }

    /// Reset inactivity timer when user input occurs.
    pub fn reset_input_tracking(&mut self) {
        self.inactivity_ms = 0;
    }

    fn clear_hold_flags(&mut self) {
        self.held_code = None;
        self.delay_elapsed_ms = 0;
        self.held_confirmed = false;
        self.is_long_press_triggered = false;
    }

    /// Abort any in-flight EXIT/`#` hold without firing it (a modal took focus mid-hold, so the
    /// matching release will never reach the lock manager). Returns the key that was held.
    pub fn abort_hold(&mut self) -> Option<KeyCode> {
        let held = self.held_code;
        self.reset_hold_tracking();
        held
    }

    pub fn reset_hold_tracking(&mut self) {
        self.clear_hold_flags();
        self.hold_ui_open = false;
        self.hold.reset();
        self.hold.required_ms = 0;
        if self.toast == LockToast::None {
            self.sheet_anim.close();
            self.sheet_anim.jump_complete();
        }
    }

    /// Stop advancing hold and let the progress bar springily rewind to 0 before closing.
    fn release_active_hold(&mut self) {
        self.clear_hold_flags();
        self.hold.active = false;
    }

    fn clear_hold_overlay(&mut self, reset_anim: bool) {
        self.hold.reset();
        self.hold.required_ms = 0;
        self.hold_ui_open = false;
        if reset_anim {
            self.sheet_anim.reset_closed();
        }
    }

    fn finish_hold_release(&mut self) -> bool {
        let was_long_press = self.is_long_press_triggered;
        let had_started_hold = self.hold_ui_open;
        if had_started_hold && !was_long_press {
            self.release_active_hold();
        } else {
            self.reset_hold_tracking();
        }
        was_long_press || had_started_hold
    }

    fn begin_hold(&mut self, code: KeyCode, start_ms: u16, kind: HoldKind) {
        self.clear_hold_flags();
        self.held_code = Some(code);
        self.hold_ui_open = false;
        self.hold_kind = kind;
        self.hold.reset();
        self.hold.required_ms = HOLD_SPECS[kind as usize].required_ms;
        self.hold_start_threshold_ms = start_ms;
        if self.toast == LockToast::None {
            self.sheet_anim.close();
        }
    }

    /// Process system events, hold-to-lock/unlock/sleep gestures, sticky F-key timeouts, and auto-lock.
    /// Returns `true` if the event was consumed/intercepted by the lock manager.
    pub fn handle_event(
        &mut self,
        event: &Event,
        base_hold_delay_ms: u16,
        f_timeout_ms: u32,
        auto_lock_ms: u32,
        can_sleep: bool,
    ) -> bool {
        if let Event::Tick = event {
            let dt = super::tick_dt_ms(&mut self.last_tick_ms, 200);
            let mut consumed = false;

            if self.toast_remaining_ms > 0 {
                self.toast_remaining_ms = self.toast_remaining_ms.saturating_sub(dt);
                if self.toast_remaining_ms == 0 {
                    self.sheet_anim.close();
                    consumed = true;
                }
            }

            if self.is_f_active && self.f_key_remaining_ms > 0 {
                self.f_key_remaining_ms = self.f_key_remaining_ms.saturating_sub(dt);
                if self.f_key_remaining_ms == 0 {
                    self.clear_f_active();
                    consumed = true;
                }
            }

            if auto_lock_ms > 0
                && !self.is_locked
                && self.held_code.is_none()
                && !crate::system::is_headless()
            {
                self.inactivity_ms = self.inactivity_ms.saturating_add(dt as u32);
                if self.inactivity_ms >= auto_lock_ms {
                    self.toggle_lock();
                    self.inactivity_ms = 0;
                    return true;
                }
            }

            if self.held_code.is_some() && !self.is_long_press_triggered {
                self.delay_elapsed_ms = self.delay_elapsed_ms.saturating_add(dt);

                if (self.is_locked
                    && matches!(self.hold_kind, HoldKind::Sleep | HoldKind::CloseApp))
                    || (self.hold_kind == HoldKind::Sleep
                        && (!can_sleep || crate::system::is_headless()))
                    || (self.hold_kind == HoldKind::CloseApp && can_sleep)
                {
                    self.release_active_hold();
                } else if !self.hold_ui_open {
                    if !self.held_confirmed
                        && self.delay_elapsed_ms >= base_hold_delay_ms.saturating_add(150)
                    {
                        self.reset_hold_tracking();
                    } else if self.held_confirmed
                        && self.delay_elapsed_ms >= self.hold_start_threshold_ms
                    {
                        if self.hold_kind == HoldKind::Sleep
                            && crate::system::sleep_block_now() != crate::system::SleepBlock::None
                        {
                            self.is_long_press_triggered = true;
                            self.sleep_requested = true;
                            self.clear_hold_overlay(true);
                            return true;
                        }
                        self.hold_ui_open = true;
                        self.hold.active = true;
                        self.hold.elapsed_ms = 0;
                        self.toast = LockToast::None;
                        self.toast_remaining_ms = 0;
                        self.sheet_anim.open();
                    }
                }

                if self.held_code.is_some() && self.delay_elapsed_ms > 4000 {
                    self.release_active_hold();
                }
            }

            if self.hold_ui_open {
                if self.hold.advance(dt) && !self.is_long_press_triggered {
                    self.is_long_press_triggered = true;
                    let is_exit = matches!(self.hold_kind, HoldKind::Sleep | HoldKind::CloseApp);
                    if is_exit {
                        if self.hold_kind == HoldKind::Sleep {
                            self.sleep_requested = true;
                        } else {
                            self.force_close_requested = true;
                        }
                    } else {
                        self.toggle_lock();
                    }
                    self.clear_hold_overlay(is_exit);
                    return true;
                }

                if !self.hold.active && self.hold.elapsed_ms == 0 && !self.is_long_press_triggered {
                    self.sheet_anim.close();
                    if self.sheet_anim.is_complete() {
                        self.hold_ui_open = false;
                        self.hold.required_ms = 0;
                        consumed = true;
                    }
                }
            }

            let _ = self.sheet_anim.tick();
            let _ = self.f_drawer_anim.tick();
            if self.toast != LockToast::None
                && self.toast_remaining_ms == 0
                && !self.sheet_anim.is_opening()
                && self.sheet_anim.is_complete()
            {
                self.toast = LockToast::None;
                consumed = true;
            }

            return consumed;
        }

        if matches!(event, Event::Encoder(_)) {
            self.inactivity_ms = 0;
            return false;
        }

        if let Event::Key { code, state } = event {
            self.inactivity_ms = 0;

            if let Some(held) = self.held_code {
                if *code != held {
                    self.reset_hold_tracking();
                }
            }

            let is_hash_f = *code == KeyCode::Hash || *code == KeyCode::KeyF;
            if is_hash_f || (!self.is_locked && *code == KeyCode::Exit) {
                match state {
                    KeyState::Pressed => {
                        let (threshold, kind) = if is_hash_f {
                            (
                                base_hold_delay_ms.saturating_add(150).clamp(550, 750),
                                if self.is_locked {
                                    HoldKind::Unlock
                                } else {
                                    HoldKind::Lock
                                },
                            )
                        } else {
                            if can_sleep && crate::system::is_headless() {
                                return false;
                            }
                            if can_sleep {
                                (
                                    base_hold_delay_ms.saturating_add(200).clamp(550, 950),
                                    HoldKind::Sleep,
                                )
                            } else {
                                // Leave wide headroom above app-level hold-EXIT actions (editors,
                                // text input, dialogs) so Force Quit only appears on a deliberate,
                                // sustained hold.
                                (
                                    base_hold_delay_ms.saturating_add(650).clamp(1000, 1400),
                                    HoldKind::CloseApp,
                                )
                            }
                        };
                        self.begin_hold(*code, threshold, kind);
                        if is_hash_f && !self.is_locked {
                            self.toast = LockToast::None;
                            self.toast_remaining_ms = 0;
                        }
                        if is_hash_f {
                            return true;
                        }
                    }
                    KeyState::Held => {
                        if self.held_code == Some(*code) {
                            self.held_confirmed = true;
                        }
                        // Exit Held reaches the app until the close/sleep sheet is showing, so
                        // editors can use hold-EXIT locally (see `Orchestrator::filter_active_app`).
                        if is_hash_f || (self.held_code == Some(KeyCode::Exit) && self.hold_ui_open)
                        {
                            return true;
                        }
                    }
                    KeyState::Released => {
                        let cancelled_hold = self.finish_hold_release();
                        if is_hash_f {
                            if self.is_locked && !cancelled_hold {
                                self.show_toast(LockToast::PromptUnlock);
                            } else if !self.is_locked && !cancelled_hold && *code == KeyCode::KeyF {
                                self.is_f_active = !self.is_f_active;
                                if self.is_f_active {
                                    self.f_key_remaining_ms = f_timeout_ms.min(10000) as u16;
                                    self.f_drawer_anim.open();
                                } else {
                                    self.f_key_remaining_ms = 0;
                                    self.f_drawer_anim.close();
                                }
                            }
                            return true;
                        } else if cancelled_hold {
                            return true;
                        }
                    }
                }
            } else if self.is_locked {
                if !matches!(code, KeyCode::Ptt | KeyCode::Side1 | KeyCode::Side2) {
                    if *state == KeyState::Pressed {
                        self.show_toast(LockToast::PromptUnlock);
                    }
                    return true;
                }
            } else if *state == KeyState::Pressed {
                self.reset_hold_tracking();
                if self.toast != LockToast::None {
                    self.toast = LockToast::None;
                    self.toast_remaining_ms = 0;
                    self.sheet_anim.reset_closed();
                }
            }
        }

        false
    }

    /// Renders a menu-consistent springy bottom-sheet overlay for lock/unlock, deep sleep,
    /// app close, and keypad lock status toasts.
    #[inline(always)]
    pub fn render_overlay(&self, canvas: &mut Canvas) {
        if self.hold_ui_open || self.toast != LockToast::None {
            self.render_overlay_active(canvas);
        }
    }

    fn render_overlay_active(&self, canvas: &mut Canvas) {
        let y_offset = self.sheet_anim.slide_offset(SHEET_H);
        if y_offset >= SHEET_H as i8 {
            return;
        }

        let (t_idx, m_idx, icon, show_bar, show_hint) = if self.hold_ui_open {
            let k = self.hold_kind as u8;
            (k * 2, k * 2 + 1, HOLD_SPECS[k as usize].icon, true, false)
        } else {
            match self.toast {
                LockToast::Unlocked => (8u8, 9u8, Icon::Unlock, false, false),
                LockToast::Locked => (8, 4, Icon::Lock, false, false),
                LockToast::PromptUnlock => (4, 10, Icon::Lock, false, true),
                LockToast::None => return,
            }
        };
        let title = utils::format::nth_cstr(&HOLD_STRINGS, t_idx);
        let msg = utils::format::nth_cstr(&HOLD_STRINGS, m_idx);
        gfx::views::dialog::draw_lock_sheet(
            canvas,
            title,
            msg,
            icon,
            SHEET_H,
            show_bar.then(|| self.hold.percent()),
            show_hint,
            y_offset,
            self.sheet_anim.progress() >= 8,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick_n(mgr: &mut KeypadLockManager, n: usize, can_sleep: bool) {
        let tick = Event::Tick;
        for _ in 0..n {
            mgr.handle_event(&tick, 400, 3000, 0, can_sleep);
        }
    }

    #[test]
    fn test_short_press_f_does_not_show_lock_dialog() {
        let mut mgr = KeypadLockManager::new();
        assert!(!mgr.is_locked);
        assert!(!mgr.is_f_active);
        assert!(!mgr.is_animating());

        let pressed = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Pressed,
        };
        assert!(mgr.handle_event(&pressed, 400, 3000, 0, false));
        assert!(!mgr.is_animating());

        // 200ms (< 550ms threshold)
        tick_n(&mut mgr, 4, false);
        assert!(!mgr.is_animating());

        let released = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Released,
        };
        assert!(mgr.handle_event(&released, 400, 3000, 0, false));
        assert!(!mgr.is_locked);
        assert!(!mgr.hold_ui_open);
        assert!(mgr.is_f_active);
        assert!(mgr.is_f_drawer_animating());
        tick_n(&mut mgr, 4, false);
        assert!(!mgr.is_animating());
    }

    #[test]
    fn test_long_press_f_locks_keypad_after_threshold() {
        let mut mgr = KeypadLockManager::new();
        let pressed = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Pressed,
        };
        mgr.handle_event(&pressed, 400, 3000, 0, false);

        let held = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Held,
        };
        mgr.handle_event(&held, 400, 3000, 0, false);

        // 400ms (< 550ms)
        tick_n(&mut mgr, 8, false);
        assert!(!mgr.is_animating());

        // Crosses 550ms -> sheet opens
        tick_n(&mut mgr, 4, false);
        assert!(mgr.is_animating());
        assert!(mgr.hold_ui_open);
        assert!(!mgr.is_locked);

        // Complete 650ms hold -> locks keypad
        tick_n(&mut mgr, 14, false);
        assert!(mgr.is_locked);
        assert_eq!(mgr.toast, LockToast::Locked);
    }

    #[test]
    fn test_long_press_exit_requests_sleep() {
        let mut mgr = KeypadLockManager::new();
        let pressed = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        };
        mgr.handle_event(&pressed, 400, 3000, 0, true);

        let held = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        };
        mgr.handle_event(&held, 400, 3000, 0, true);

        // 500ms (< 600ms sleep threshold for 400ms base hold delay)
        tick_n(&mut mgr, 10, true);
        assert!(!mgr.is_animating());

        // Past 600ms threshold -> sheet opens
        tick_n(&mut mgr, 3, true);
        assert!(mgr.is_animating());
        assert!(mgr.hold_ui_open);
        assert!(!mgr.sleep_requested);

        let mut canvas = Canvas::new();
        mgr.render_overlay(&mut canvas);
        let non_zero: usize = canvas
            .buffer
            .iter()
            .flat_map(|row| row.iter())
            .filter(|&&b| b != 0)
            .count();
        assert!(non_zero > 0, "Sleep bottom sheet must render during hold");

        // Hold through 1000ms -> sleep requested
        tick_n(&mut mgr, 20, true);
        assert!(mgr.sleep_requested);
        assert!(mgr.is_long_press_triggered);

        // Reset hold tracking (as drain_keypad_matrix does before/after sleep) must clear overlay
        mgr.reset_hold_tracking();
        let mut empty_canvas = Canvas::new();
        mgr.render_overlay(&mut empty_canvas);
        let empty_non_zero: usize = empty_canvas
            .buffer
            .iter()
            .flat_map(|row| row.iter())
            .filter(|&&b| b != 0)
            .count();
        assert_eq!(
            empty_non_zero, 0,
            "Overlay must be cleared after reset_hold_tracking"
        );
    }

    #[test]
    fn test_early_release_exit_springs_back_and_does_not_sleep() {
        let mut mgr = KeypadLockManager::new();
        let pressed = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        };
        mgr.handle_event(&pressed, 400, 3000, 0, true);
        let held = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        };
        mgr.handle_event(&held, 400, 3000, 0, true);

        // Open sheet (600ms = 12 ticks) + fill ~65% of 1000ms sleep bar (13 ticks)
        tick_n(&mut mgr, 25, true);
        assert!(mgr.hold_ui_open);
        assert!(mgr.hold.elapsed_ms > 500);
        assert!(!mgr.sleep_requested);

        // Release Exit before 100%
        let released = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        };
        assert!(mgr.handle_event(&released, 400, 3000, 0, true));
        assert!(!mgr.hold.active);
        assert!(!mgr.sleep_requested);
        assert!(mgr.hold_ui_open);

        // Progress rewinds at 3x speed (700ms / 150ms per tick = ~5 ticks), then sheet slides out
        tick_n(&mut mgr, 2, true);
        assert!(mgr.hold.elapsed_ms < 500);
        assert!(!mgr.sleep_requested);

        tick_n(&mut mgr, 10, true);
        assert!(!mgr.hold_ui_open);
        assert!(!mgr.is_animating());
        assert!(!mgr.sleep_requested);
    }

    #[test]
    fn test_locked_exit_prompts_unlock_instead_of_sleep_or_close() {
        let mut mgr = KeypadLockManager::new();
        mgr.is_locked = true;

        let pressed = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        };
        assert!(mgr.handle_event(&pressed, 400, 3000, 0, false));
        assert_eq!(mgr.toast, LockToast::PromptUnlock);
        assert_eq!(mgr.held_code, None);

        tick_n(&mut mgr, 20, false);
        assert!(!mgr.sleep_requested);
        assert!(!mgr.force_close_requested);
    }

    #[test]
    fn test_short_press_exit_aborts_without_held_confirmation() {
        let mut mgr = KeypadLockManager::new();
        let pressed = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        };
        mgr.handle_event(&pressed, 400, 3000, 0, true);

        tick_n(&mut mgr, 12, true);

        assert_eq!(mgr.held_code, None);
        assert_eq!(mgr.delay_elapsed_ms, 0);
        assert!(!mgr.sleep_requested);
        assert!(!mgr.hold_ui_open);
    }

    #[test]
    fn test_exit_when_cannot_sleep_tracks_force_close() {
        let mut mgr = KeypadLockManager::new();
        let pressed = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        };
        assert!(!mgr.handle_event(&pressed, 400, 3000, 0, false));
        assert_eq!(mgr.held_code, Some(KeyCode::Exit));
        assert_eq!(mgr.hold_kind, HoldKind::CloseApp);

        let held = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        };
        // Held EXIT reaches the app until the close sheet opens (editors use hold-EXIT locally).
        assert!(!mgr.handle_event(&held, 400, 3000, 0, false));
        assert!(!mgr.force_close_requested);

        // 900ms (< 1050ms Force Quit threshold for 400ms base): sheet must NOT appear yet.
        tick_n(&mut mgr, 18, false);
        assert!(!mgr.hold_ui_open);
        assert!(!mgr.force_close_requested);

        // Past 1050ms threshold -> sheet opens, still not force-closed.
        tick_n(&mut mgr, 4, false);
        assert!(mgr.hold_ui_open);
        assert!(!mgr.force_close_requested);

        // Complete 1000ms Force Quit bar -> force_close_requested fires.
        tick_n(&mut mgr, 22, false);
        assert!(mgr.force_close_requested);
        assert!(!mgr.sleep_requested);
    }

    #[test]
    fn test_abort_hold_mid_close_never_force_quits() {
        let mut mgr = KeypadLockManager::new();
        let pressed = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        };
        mgr.handle_event(&pressed, 400, 3000, 0, false);
        let held = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        };
        mgr.handle_event(&held, 400, 3000, 0, false);
        tick_n(&mut mgr, 22, false);
        assert!(mgr.hold_ui_open);

        // A modal grabbed focus: the hold is dropped and its release is never seen.
        assert_eq!(mgr.abort_hold(), Some(KeyCode::Exit));
        assert_eq!(mgr.abort_hold(), None);
        tick_n(&mut mgr, 50, false);
        assert!(!mgr.force_close_requested);
        assert!(!mgr.hold_ui_open);
        assert_eq!(mgr.held_code, None);
    }

    #[test]
    fn test_unlock_holding_f_does_not_activate_f_plus_until_pressed_again() {
        let mut mgr = KeypadLockManager::new();
        mgr.is_locked = true;
        assert!(!mgr.is_f_active);

        let pressed = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Pressed,
        };
        mgr.handle_event(&pressed, 400, 3000, 0, false);

        let held = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Held,
        };
        mgr.handle_event(&held, 400, 3000, 0, false);

        tick_n(&mut mgr, 32, false);

        assert!(!mgr.is_locked);
        assert!(!mgr.is_f_active);

        let held_more = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Held,
        };
        mgr.handle_event(&held_more, 400, 3000, 0, false);
        tick_n(&mut mgr, 1, false);
        assert!(!mgr.is_f_active);

        let released = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Released,
        };
        mgr.handle_event(&released, 400, 3000, 0, false);
        assert!(!mgr.is_f_active);
        assert!(!mgr.is_locked);

        // Short tap after unlock activates F+
        mgr.handle_event(&pressed, 400, 3000, 0, false);
        tick_n(&mut mgr, 3, false);
        mgr.handle_event(&released, 400, 3000, 0, false);
        assert!(mgr.is_f_active);
    }

    #[test]
    fn test_f_drawer_animates_slide_up_and_slide_down() {
        let mut mgr = KeypadLockManager::new();
        assert!(!mgr.should_show_f_drawer());
        assert!(!mgr.is_f_drawer_animating());

        let press = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Pressed,
        };
        let release = Event::Key {
            code: KeyCode::KeyF,
            state: KeyState::Released,
        };
        mgr.handle_event(&press, 400, 3000, 0, false);
        mgr.handle_event(&release, 400, 3000, 0, false);

        assert!(mgr.is_f_active);
        assert!(mgr.should_show_f_drawer());
        assert!(mgr.is_f_drawer_animating());
        assert_eq!(mgr.f_drawer_y_offset(40), 40);

        // Advance 4 ticks (step = 4 -> 4, 8, 12, 16)
        tick_n(&mut mgr, 1, false);
        assert_eq!(mgr.f_drawer_y_offset(40), 22);
        tick_n(&mut mgr, 3, false);
        assert_eq!(mgr.f_drawer_y_offset(40), 0);
        assert!(!mgr.is_f_drawer_animating());

        // Closing slides back down smoothly before hiding
        mgr.clear_f_active();
        assert!(!mgr.is_f_active);
        assert!(mgr.should_show_f_drawer());
        assert!(mgr.is_f_drawer_animating());

        tick_n(&mut mgr, 1, false);
        assert!(mgr.f_drawer_y_offset(40) > 0);
        assert!(mgr.should_show_f_drawer());

        tick_n(&mut mgr, 3, false);
        assert!(!mgr.should_show_f_drawer());
        assert!(!mgr.is_f_drawer_animating());
    }

    #[test]
    fn auto_lock_paused_while_key_is_held() {
        let mut mgr = KeypadLockManager::new();
        mgr.handle_event(
            &Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Pressed,
            },
            400,
            3000,
            1000,
            false,
        );
        // Advance past auto_lock_ms (1000 ms) while Exit is held: must NOT auto-lock.
        for _ in 0..30 {
            mgr.last_tick_ms = 0;
            mgr.handle_event(&Event::Tick, 400, 3000, 1000, false);
        }
        assert!(!mgr.is_locked);
    }

    #[test]
    fn any_key_dismisses_unlocked_toast() {
        let mut mgr = KeypadLockManager::new();
        mgr.show_toast(LockToast::Unlocked);
        assert!(mgr.is_overlay_active());
        let intercepted = mgr.handle_event(
            &Event::Key {
                code: KeyCode::Down,
                state: KeyState::Pressed,
            },
            400,
            3000,
            0,
            false,
        );
        assert!(!intercepted);
        assert_eq!(mgr.toast, LockToast::None);
        assert!(!mgr.is_overlay_active());
    }

    #[test]
    fn test_force_quit_stays_hidden_for_app_exit_hold_window_across_presets() {
        for &base_ms in &[250u16, 350, 500, 750] {
            let mut mgr = KeypadLockManager::new();
            let pressed = Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Pressed,
            };
            let held = Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Held,
            };
            let released = Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Released,
            };

            assert!(!mgr.handle_event(&pressed, base_ms, 3000, 0, false));
            assert!(!mgr.handle_event(&held, base_ms, 3000, 0, false));

            // Wait up to 900ms (or base_ms + 600ms): Force Quit must NOT open yet, leaving wide
            // headroom for app-level hold-EXIT actions (cancel edit, clear buffer, etc.).
            let safe_ticks = (base_ms.saturating_add(600).max(950) / 50) as usize;
            for _ in 0..safe_ticks {
                mgr.handle_event(&Event::Tick, base_ms, 3000, 0, false);
                assert!(
                    !mgr.hold_ui_open,
                    "Force Quit opened too early for base_ms={base_ms}"
                );
                assert!(!mgr.force_close_requested);
            }

            // Releasing EXIT before the Force Quit sheet opens must NOT be swallowed, so normal
            // back/exit navigation still receives KeyState::Released.
            assert!(
                !mgr.handle_event(&released, base_ms, 3000, 0, false),
                "Normal EXIT release was swallowed before Force Quit opened (base_ms={base_ms})"
            );
            assert!(!mgr.force_close_requested);
            assert!(!mgr.hold_ui_open);
        }
    }

    #[test]
    fn test_force_quit_early_release_rewinds_and_swallows_release() {
        let mut mgr = KeypadLockManager::new();
        let pressed = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        };
        let held = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        };
        let released = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        };

        mgr.handle_event(&pressed, 350, 3000, 0, false);
        mgr.handle_event(&held, 350, 3000, 0, false);

        // Open sheet (1000ms = 20 ticks) + fill 500ms (10 ticks) of the 1000ms bar.
        for _ in 0..30 {
            mgr.handle_event(&Event::Tick, 350, 3000, 0, false);
        }
        assert!(mgr.hold_ui_open);
        assert!(!mgr.force_close_requested);

        // Releasing after Force Quit sheet opened must consume Released (avoid accidental back)
        // and springily rewind without force-closing.
        assert!(mgr.handle_event(&released, 350, 3000, 0, false));
        assert!(!mgr.force_close_requested);
        for _ in 0..20 {
            mgr.handle_event(&Event::Tick, 350, 3000, 0, false);
        }
        assert!(!mgr.hold_ui_open);
        assert!(!mgr.is_animating());
        assert!(!mgr.force_close_requested);
    }

    #[test]
    fn test_stray_held_without_pressed_does_not_confirm_or_open() {
        let mut mgr = KeypadLockManager::new();
        let held = Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        };
        assert!(!mgr.handle_event(&held, 350, 3000, 0, false));
        assert!(!mgr.held_confirmed);
        assert_eq!(mgr.held_code, None);
        tick_n(&mut mgr, 60, false);
        assert!(!mgr.hold_ui_open);
        assert!(!mgr.force_close_requested);
    }

    #[test]
    fn test_can_sleep_flip_aborts_stale_close_app_hold() {
        let mut mgr = KeypadLockManager::new();
        mgr.handle_event(
            &Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Pressed,
            },
            350,
            3000,
            0,
            false,
        );
        mgr.handle_event(
            &Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Held,
            },
            350,
            3000,
            0,
            false,
        );
        // Simulate returning to Home mid-hold (`can_sleep` flips false -> true).
        tick_n(&mut mgr, 45, true);
        assert!(!mgr.force_close_requested);
        assert!(!mgr.sleep_requested);
        assert!(!mgr.hold_ui_open);
    }

    #[test]
    fn monkey_test_keypad_lock_invariants() {
        const KEYS: [KeyCode; 12] = [
            KeyCode::Exit,
            KeyCode::KeyF,
            KeyCode::Hash,
            KeyCode::Menu,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Ptt,
            KeyCode::Side1,
            KeyCode::Side2,
            KeyCode::Key0,
            KeyCode::Key5,
            KeyCode::Star,
        ];
        const PRESETS: [u16; 4] = [250, 350, 500, 750];

        for seed_idx in 0..4u32 {
            let mut rng: u32 = 0xFA2A_D001u32 ^ 0x9E37_79B9u32.wrapping_mul(seed_idx + 1);
            let mut next_u32 = || -> u32 {
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                rng
            };
            let mut mgr = KeypadLockManager::new();
            let mut can_sleep = false;
            let mut canvas = Canvas::new();

            for step in 0..2000usize {
                let r = next_u32();
                let base_ms = PRESETS[(r as usize) & 3];
                let auto_lock = if (r & 0x100) != 0 { 1500 } else { 0 };
                if (r & 0x1F) == 0 {
                    can_sleep = !can_sleep;
                }

                let was_locked = mgr.is_locked;
                let was_sleep = mgr.sleep_requested;
                let was_close = mgr.force_close_requested;

                match (r >> 8) % 16 {
                    0..=5 => {
                        mgr.handle_event(&Event::Tick, base_ms, 3000, auto_lock, can_sleep);
                    }
                    6..=11 => {
                        let code = KEYS[((r >> 16) as usize) % KEYS.len()];
                        let state = match (r >> 24) % 3 {
                            0 => KeyState::Pressed,
                            1 => KeyState::Held,
                            _ => KeyState::Released,
                        };
                        mgr.handle_event(
                            &Event::Key { code, state },
                            base_ms,
                            3000,
                            auto_lock,
                            can_sleep,
                        );
                    }
                    12 => {
                        let delta = if (r & 1) == 0 { 1 } else { -1 };
                        mgr.handle_event(
                            &Event::Encoder(delta),
                            base_ms,
                            3000,
                            auto_lock,
                            can_sleep,
                        );
                    }
                    13 => {
                        let _ = mgr.abort_hold();
                        assert_eq!(mgr.held_code, None);
                        assert!(!mgr.hold_ui_open);
                        assert!(!mgr.hold.active);
                    }
                    14 => {
                        mgr.toggle_lock();
                    }
                    _ => {
                        mgr.reset_hold_tracking();
                    }
                }

                // Core state invariants on every single step.
                assert!(mgr.hold.percent() <= 100);
                if mgr.is_locked {
                    assert!(!mgr.is_f_active, "F+ must never stay active while locked");
                }
                if was_locked && mgr.is_locked {
                    assert_eq!(
                        mgr.force_close_requested, was_close,
                        "Locked keypad must never trigger Force Quit (step {step})"
                    );
                    assert_eq!(
                        mgr.sleep_requested, was_sleep,
                        "Locked keypad must never trigger Sleep (step {step})"
                    );
                }
                if !can_sleep {
                    assert_eq!(
                        mgr.sleep_requested, was_sleep,
                        "Sleep must never trigger when can_sleep=false (step {step})"
                    );
                }
                if mgr.held_code.is_none() {
                    assert!(!mgr.held_confirmed);
                    assert_eq!(mgr.delay_elapsed_ms, 0);
                }
                assert!(
                    !(mgr.sleep_requested && mgr.force_close_requested),
                    "Sleep and Force Quit must never fire simultaneously"
                );
                mgr.sleep_requested = false;
                mgr.force_close_requested = false;

                if (step & 31) == 0 {
                    canvas.clear();
                    mgr.render_overlay(&mut canvas);
                }
            }

            // Quiescence check: releasing keys and ticking must always settle cleanly.
            for &k in &[KeyCode::Exit, KeyCode::KeyF, KeyCode::Hash] {
                mgr.handle_event(
                    &Event::Key {
                        code: k,
                        state: KeyState::Released,
                    },
                    350,
                    3000,
                    0,
                    can_sleep,
                );
            }
            for _ in 0..120 {
                mgr.handle_event(&Event::Tick, 350, 3000, 0, can_sleep);
            }
            assert!(!mgr.hold_ui_open, "Hold UI failed to settle after quiescence");
            assert_eq!(mgr.held_code, None);
            assert!(!mgr.is_animating(), "Animations failed to settle after quiescence");
        }
    }
}
