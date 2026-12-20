use crate::apps::{APP_ID_SETTINGS, APP_ID_VFO, Shortcut};
#[cfg(any(test, not(feature = "krx_native")))]
use gfx::elements::{CAPSULE_FILL_ROUND, CAPSULE_ROUND, draw_selection_capsule};
use gfx::Canvas;
#[cfg(any(test, not(feature = "krx_native")))]
use gfx::Color;
use kernel::app::{EventResult, StatusBarConfig};
use kernel::event::{Event, KeyCode, KeyState};

pub mod catalog;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherTarget {
    App(u8),
    Shortcut(Shortcut),
    /// Global user-app index (`0..catalog.total_apps`).
    Package(u16),
}

#[cfg(any(test, not(feature = "krx_native")))]
const MAX_CUSTOM_ICONS_16: usize = 6;
/// Encoder events closer than this many UI ticks (~50 ms each) count as one continuous spin.
#[cfg(any(test, not(feature = "krx_native")))]
const ENC_BURST_TICKS: u8 = 3;
#[cfg(any(test, not(feature = "krx_native")))]
const ENC_MAX_STREAK: u8 = 6;
/// Upper bound of tiles moved by one encoder event (one full grid page + 2).
#[cfg(any(test, not(feature = "krx_native")))]
const ENC_MAX_STEPS: i32 = 8;

/// Dedicated `.uninit` cache for installed packages' `16x16` `SECTION_ASSETS` icons (`192 B`),
/// isolated from `TRANSIENT_ARENA` so dialogs, locales, and `.pkg` execution never clobber Home artwork.
#[cfg(any(test, not(feature = "krx_native")))]
#[unsafe(link_section = ".uninit")]
static mut LAUNCHER_ICONS_16: [[u8; 32]; MAX_CUSTOM_ICONS_16] = [[0u8; 32]; MAX_CUSTOM_ICONS_16];

#[inline(always)]
fn catalog_entry(idx: u16) -> Option<&'static catalog::PackageCatalogEntry> {
    catalog::get_catalog().entry_at_global(idx)
}

utils::static_bytes!(
    static BUILTIN_TITLES = b"Radio\0Settings\0Torch\0";
);

static BUILTIN_ICONS_8: [&[u8; 8]; 3] = [
    gfx::icons::ICON_APP_RADIO,
    gfx::icons::ICON_APP_SETTINGS,
    gfx::icons::ICON_APP_TORCH,
];

#[cfg(any(test, not(feature = "krx_native")))]
static BUILTIN_ICONS_16: [&[u8; 32]; 3] = [
    gfx::icons::ICON_16_RADIO,
    gfx::icons::ICON_16_SETTINGS,
    gfx::icons::ICON_16_FLASHLIGHT,
];

impl LauncherTarget {
    #[inline(always)]
    fn builtin_idx(self) -> usize {
        match self {
            Self::App(id) if id == APP_ID_VFO as u8 => 0,
            Self::App(_) => 1,
            _ => 2,
        }
    }

    pub fn title(self) -> &'static str {
        if let Self::Package(idx) = self {
            catalog_entry(idx).map_or("App", |e| e.title.as_str())
        } else {
            utils::format::nth_cstr(&BUILTIN_TITLES, self.builtin_idx() as u8)
        }
    }

    pub fn icon_8(self) -> &'static [u8; 8] {
        if let Self::Package(idx) = self {
            catalog_entry(idx).map_or(gfx::icons::ICON_FOLDER, |e| e.resolved_icon_8())
        } else {
            BUILTIN_ICONS_8[self.builtin_idx()]
        }
    }

    #[cfg(any(test, not(feature = "krx_native")))]
    pub fn icon_16(self, icon_slot: u8) -> &'static [u8; 32] {
        if (icon_slot as usize) < MAX_CUSTOM_ICONS_16 {
            return unsafe { &(&*core::ptr::addr_of!(LAUNCHER_ICONS_16))[icon_slot as usize] };
        }
        if let Self::Package(idx) = self {
            catalog_entry(idx).map_or(gfx::icons::ICON_16_APPS, |e| e.resolved_icon_16())
        } else {
            BUILTIN_ICONS_16[self.builtin_idx()]
        }
    }
}

/// Mark package catalog dirty and refresh the active Home Launcher view.
pub fn reload_launcher<D: kernfs::BlockDevice>(storage: &mut kernfs::KernFS<'_, D>) {
    let cat = catalog::get_catalog();
    cat.mark_dirty();
    cat.scan(storage);
    crate::apps::AppRegistry::launcher_mut().refresh_after_reload();
}

#[cfg(any(test, not(feature = "krx_native")))]
static mut HOME_LEFT_BUF: [u8; 5] = [0; 5];

/// Resolves the Home top-left status label (used in non-KRX/test builds; on KRX hardware
/// `/apps/home.pkg` owns the full dual-mode Home UI and ROM keeps a lean failsafe).
#[cfg(any(test, not(feature = "krx_native")))]
#[inline(never)]
fn home_left_label() -> &'static str {
    if crate::services::rtc::source() != kernel::service::rtc::TimeSource::Unsynced {
        let dt = crate::services::rtc::now_civil_live();
        let (h10, h1) = utils::math::div10_u16(dt.hour as u16);
        let (m10, m1) = utils::math::div10_u16(dt.min as u16);
        let dst = unsafe { &mut *core::ptr::addr_of_mut!(HOME_LEFT_BUF) };
        dst[0] = b'0' + h10 as u8;
        dst[1] = b'0' + h1 as u8;
        dst[2] = b':';
        dst[3] = b'0' + m10 as u8;
        dst[4] = b'0' + m1 as u8;
        return unsafe { core::str::from_utf8_unchecked(dst) };
    }
    let sys = &crate::services::config().system;
    if sys.has_custom_tag() {
        return sys.tag_str();
    }
    let model = sys.model_str();
    if model.is_empty() { "Home" } else { model }
}

#[inline(always)]
fn is_torch_on() -> bool {
    crate::hardware::is_torch_on()
}

/// Lean failsafe resident Home Launcher when `/apps/home.pkg` is not installed on SPI Flash.
///
/// The full dual-mode `3x2` `16x16` Grid + List Home Launcher lives in `/apps/home.pkg` (`0 B` ROM).
#[cfg(all(feature = "krx_native", not(test)))]
#[repr(C)]
pub struct LauncherApp {
    selected_idx: u16,
    scroll_top: u16,
}

#[cfg(all(feature = "krx_native", not(test)))]
impl LauncherApp {
    pub unsafe fn init_at(ptr: *mut Self) {
        unsafe {
            (*ptr).selected_idx = 0;
            (*ptr).scroll_top = 0;
        }
    }

    #[inline(always)]
    pub fn is_animating(&self) -> bool {
        false
    }

    #[inline(always)]
    fn total_len(&self) -> usize {
        2 + (catalog::get_catalog().total_apps as usize)
            + usize::from(crate::hardware::HAS_FLASHLIGHT)
    }

    fn target_at(&self, idx: usize) -> Option<LauncherTarget> {
        if idx == 0 {
            return Some(LauncherTarget::App(APP_ID_VFO as u8));
        }
        if idx == 1 {
            return Some(LauncherTarget::App(APP_ID_SETTINGS as u8));
        }
        let user_apps = catalog::get_catalog().total_apps as usize;
        let user_rel = idx - 2;
        if user_rel < user_apps {
            return Some(LauncherTarget::Package(user_rel as u16));
        }
        if crate::hardware::HAS_FLASHLIGHT && user_rel == user_apps {
            return Some(LauncherTarget::Shortcut(Shortcut::Flashlight));
        }
        None
    }

    fn sync_window(&mut self) {
        #[cfg(feature = "filesystem")]
        {
            let cat = catalog::get_catalog();
            let app_lo = self.scroll_top.saturating_sub(2);
            let win_end = cat.win_start.saturating_add(cat.entries.len() as u16);
            if cat.total_apps as usize > catalog::MAX_CATALOG_PACKAGES
                && (app_lo < cat.win_start
                    || app_lo.saturating_add(4).min(cat.total_apps) > win_end)
            {
                cat.begin_window(crate::services::storage_mut(), app_lo);
            }
            let fs = crate::services::storage_mut();
            while cat.hydrate_one(fs) {}
        }
    }

    fn refresh_after_reload(&mut self) {
        let total = self.total_len();
        if (self.selected_idx as usize) >= total {
            self.selected_idx = total.saturating_sub(1) as u16;
        }
        self.sync_window();
    }

    pub fn on_start(&mut self) {
        self.refresh_after_reload();
    }

    fn step(&mut self, delta: i32) {
        let total = self.total_len() as i32;
        if total == 0 {
            return;
        }
        let mut next = self.selected_idx as i32 + delta;
        while next < 0 {
            next += total;
        }
        while next >= total {
            next -= total;
        }
        self.selected_idx = next as u16;
        if self.selected_idx < self.scroll_top {
            self.scroll_top = self.selected_idx;
        } else if self.selected_idx >= self.scroll_top + 4 {
            self.scroll_top = self.selected_idx - 3;
        }
        self.sync_window();
    }

    fn execute_target(&self, target: LauncherTarget) {
        match target {
            LauncherTarget::App(id) => {
                crate::services::post_event(Shortcut::LaunchApp(id).into());
            }
            LauncherTarget::Shortcut(sc) => {
                crate::services::post_event(sc.into());
            }
            LauncherTarget::Package(idx) => {
                if let Some(app) = catalog_entry(idx) {
                    let _ = crate::orchestrator::launch_krx_shortcut(app.path.as_str());
                }
            }
        }
    }

    pub fn on_event(&mut self, event: &Event) -> EventResult {
        match *event {
            Event::Encoder(d) if d != 0 => {
                self.step(d.clamp(-4, 4) as i32);
                EventResult::Consumed
            }
            Event::Key {
                code,
                state: KeyState::Pressed,
            } => {
                match code {
                    KeyCode::Up | KeyCode::Key2 => self.step(-1),
                    KeyCode::Down | KeyCode::Key8 => self.step(1),
                    KeyCode::Menu | KeyCode::Key5 => {
                        if let Some(t) = self.target_at(self.selected_idx as usize) {
                            self.execute_target(t);
                        }
                    }
                    KeyCode::Key0 if crate::hardware::HAS_FLASHLIGHT => {
                        self.execute_target(LauncherTarget::Shortcut(Shortcut::Flashlight));
                    }
                    _ => return EventResult::Ignored,
                }
                EventResult::Consumed
            }
            _ => EventResult::Ignored,
        }
    }

    pub fn on_modal_result(&mut self, _result: &kernel::app::ModalResult<'_>) -> EventResult {
        EventResult::Ignored
    }

    pub fn render_with_status(&self, canvas: &mut Canvas, sb_cfg: &mut StatusBarConfig<'_>) {
        let total = self.total_len();
        let start = self.scroll_top as usize;
        let end = (start + 4).min(total);
        for i in start..end {
            let Some(item) = self.target_at(i) else {
                continue;
            };
            let y = 9 + ((i - start) as i16) * 13;
            let mut spec = gfx::elements::ListRowSpec::new(2, y, 120, 13, item.title());
            spec.icon = Some(item.icon_8());
            if matches!(item, LauncherTarget::Shortcut(Shortcut::Flashlight)) && is_torch_on() {
                spec.value = "ON";
            }
            if i == self.selected_idx as usize {
                spec.flags = gfx::elements::ROW_SELECTED | gfx::elements::ROW_CHEVRON;
            }
            gfx::elements::draw_list_row(canvas, &spec);
        }
        sb_cfg.visible = true;
        sb_cfg.context = ::abi::StatusBarContext::IconicHome;
        sb_cfg.title = Some("Home");
        sb_cfg.left_badge = None;
    }
}

/// Unified dual-mode (`3x2` `16x16` `Grid` + kinetic `List`) Home Launcher (host test & non-KRX builds).
#[cfg(any(test, not(feature = "krx_native")))]
#[repr(C)]
pub struct LauncherApp {
    is_pressed: bool,
    is_list_mode: bool,
    show_numbers: bool,
    show_labels: bool,
    nav_layout: u8,
    tick_counter: u8,
    icon_mask: u8,
    /// `tick_counter` stamp of the last encoder event (detent burst detection).
    enc_tick: u8,
    /// Consecutive fast encoder events; drives spin acceleration (`0..=ENC_MAX_STREAK`).
    enc_streak: u8,
    selected_idx: u16,
    scroll_top: u16,
    icon_page: u16,
    scroller: gfx::views::KineticScroller,
    repeater: gfx::views::KeyRepeater,
}

#[cfg(any(test, not(feature = "krx_native")))]
impl LauncherApp {
    pub unsafe fn init_at(ptr: *mut Self) {
        unsafe {
            (*ptr).icon_page = u16::MAX;
            (*ptr).icon_mask = 0;
            (*ptr).show_numbers = true;
            (*ptr).show_labels = true;
            (*ptr).scroller = gfx::views::KineticScroller::new(2);
            (*ptr).repeater = gfx::views::KeyRepeater::new(10, 2);
        }
    }

    #[inline(always)]
    pub fn is_animating(&self) -> bool {
        self.is_list_mode && self.scroller.is_animating()
    }

    #[inline(always)]
    fn total_len(&self) -> usize {
        2 + (catalog::get_catalog().total_apps as usize)
            + usize::from(crate::hardware::HAS_FLASHLIGHT)
    }

    #[inline(always)]
    fn icon_slot_for(&self, idx: usize) -> u8 {
        if self.icon_page != u16::MAX {
            let base = (self.icon_page as usize) * 6;
            if idx >= base && idx < base + 6 {
                let slot = idx - base;
                if (self.icon_mask & (1 << slot)) != 0 {
                    return slot as u8;
                }
            }
        }
        0xFF
    }

    #[inline(never)]
    fn target_at(&self, idx: usize) -> Option<LauncherTarget> {
        if idx == 0 {
            return Some(LauncherTarget::App(APP_ID_VFO as u8));
        }
        if idx == 1 {
            return Some(LauncherTarget::App(APP_ID_SETTINGS as u8));
        }
        let user_apps = catalog::get_catalog().total_apps as usize;
        let user_rel = idx - 2;
        if user_rel < user_apps {
            return Some(LauncherTarget::Package(user_rel as u16));
        }
        if crate::hardware::HAS_FLASHLIGHT && user_rel == user_apps {
            return Some(LauncherTarget::Shortcut(Shortcut::Flashlight));
        }
        None
    }

    #[inline(never)]
    fn sync_window_and_icons(&mut self) {
        #[cfg(feature = "filesystem")]
        {
            let cat = catalog::get_catalog();
            if cat.total_apps as usize > catalog::MAX_CATALOG_PACKAGES {
                let (vis_lo, vis_hi) = if self.is_list_mode {
                    (self.scroll_top, self.scroll_top.saturating_add(5))
                } else {
                    let page_start = (Self::div6(self.selected_idx as usize) * 6) as u16;
                    (page_start, page_start.saturating_add(6))
                };
                let app_lo = vis_lo.saturating_sub(2);
                let app_hi = vis_hi.saturating_sub(2).min(cat.total_apps);
                let win_end = cat.win_start.saturating_add(cat.entries.len() as u16);
                if app_hi > app_lo && (app_lo < cat.win_start || app_hi > win_end) {
                    cat.begin_window(crate::services::storage_mut(), app_lo.saturating_sub(2));
                    self.icon_page = u16::MAX;
                    self.icon_mask = 0;
                }
            }
            let page = Self::div6(self.selected_idx as usize) as u16;
            let page_changed = !self.is_list_mode && page != self.icon_page;
            if page_changed || cat.needs_hydration() {
                // Resolve the visible window (titles + 8x8 icons) and the page's 16x16 artwork
                // before its first frame: bounded to <= 8 headers + 6 x 32 B reads, and only on a
                // window/page change, so tiles never pop or swap in while the user is looking.
                let fs = crate::services::storage_mut();
                while cat.hydrate_one(fs) {}
                if page_changed {
                    self.icon_page = page;
                    self.icon_mask = 0;
                    for slot in 0..6 {
                        if let Some(LauncherTarget::Package(pkg_idx)) =
                            self.target_at(page as usize * 6 + slot)
                            && let Some(app) = catalog_entry(pkg_idx)
                            && app.icon_16_off != 0
                        {
                            let dst =
                                unsafe { &mut (*core::ptr::addr_of_mut!(LAUNCHER_ICONS_16))[slot] };
                            if fs.read_file_at(app.path.as_str(), app.icon_16_off as usize, dst)
                                == Ok(32)
                            {
                                self.icon_mask |= 1 << slot;
                            }
                        }
                    }
                }
            }
        }
    }

    fn refresh_after_reload(&mut self) {
        let total = self.total_len();
        if (self.selected_idx as usize) >= total {
            self.selected_idx = total.saturating_sub(1) as u16;
        }
        self.icon_page = u16::MAX;
        self.icon_mask = 0;
        self.sync_window_and_icons();
    }

    fn sync_config(&mut self) {
        let cfg = crate::services::config();
        self.is_list_mode = cfg.apps.launcher_style != 0;
        self.nav_layout = cfg.keys.nav_layout;
        self.show_numbers = cfg.apps.show_numbers != 0;
        self.show_labels = cfg.apps.show_labels != 0;
        self.repeater.configure(
            cfg.keys.hold_delay_ms(),
            cfg.keys.repeat_rate_ms(),
            cfg.keys.fast_scroll != 0,
        );
    }

    fn adjust_scroll(&mut self, animated: bool) {
        let prev = self.scroll_top;
        if self.selected_idx < self.scroll_top {
            self.scroll_top = self.selected_idx;
        } else if self.selected_idx >= self.scroll_top + 4 {
            self.scroll_top = self.selected_idx - 3;
        }
        let target_y = (self.scroll_top as i16) * 13;
        if !animated {
            self.scroller.jump(target_y);
        } else if self.scroll_top != prev {
            self.scroller.set_target(target_y);
        }
    }

    fn nav_delta(&self, code: KeyCode) -> Option<i8> {
        let dir = if self.nav_layout == 0 { -1 } else { 1 };
        match code {
            KeyCode::Up => return Some(dir),
            KeyCode::Down => return Some(-dir),
            _ if self.show_numbers => return None,
            KeyCode::Key2 => Some(if self.is_list_mode { -1 } else { -3 }),
            KeyCode::Key8 => Some(if self.is_list_mode { 1 } else { 3 }),
            KeyCode::Key4 if !self.is_list_mode => Some(-1),
            KeyCode::Key6 if !self.is_list_mode => Some(1),
            _ => None,
        }
    }

    #[inline(never)]
    fn step_by(&mut self, delta: i8, is_tick: bool) -> bool {
        let len = self.total_len();
        if len == 0 || delta == 0 {
            return false;
        }
        let cur = self.selected_idx as usize;
        let mut animate = crate::services::config().display.animations_enabled();
        let can_wrap = !self.is_list_mode || !is_tick || len > 4;
        let next = match delta {
            -1 if cur > 0 => cur - 1,
            -1 if can_wrap => {
                animate = false;
                len - 1
            }
            1 if cur + 1 < len => cur + 1,
            1 if can_wrap => {
                animate = false;
                0
            }
            -3 => {
                if cur >= 3 {
                    cur - 3
                } else {
                    (cur + 3).min(len - 1)
                }
            }
            3 => {
                if cur + 3 < len {
                    cur + 3
                } else {
                    utils::math::div3_u16(cur as u16).1 as usize
                }
            }
            _ => cur,
        };
        if next == cur {
            return false;
        }
        if !animate && is_tick {
            self.repeater.pause(6);
        }
        self.select(next as u16, animate, false);
        Self::scroll_pip();
        true
    }

    /// Single selection-commit path: focus `idx`, scroll it into view and resolve its
    /// catalog window / page artwork before the next frame.
    #[inline(never)]
    fn select(&mut self, idx: u16, animate: bool, pressed: bool) {
        self.selected_idx = idx;
        self.is_pressed = pressed;
        self.adjust_scroll(animate);
        self.sync_window_and_icons();
    }

    fn scroll_pip() {
        if crate::services::config().audio.key_beep != 0 {
            crate::services::play_beep(crate::services::melody::BeepType::Scroll);
        }
    }

    /// Accelerated rotary navigation: detent bursts within `ENC_BURST_TICKS` ticks build a streak
    /// that multiplies the step count (1x, 2x, 3x, 4x), so fast spins sweep whole pages while
    /// slow clicks stay precise. Only a fresh slow detent may wrap; a continuous spin stops at
    /// the edge instead of spinning around. Window/icon sync and the pip run once per event.
    fn on_encoder(&mut self, delta: i8) {
        let gap = self.tick_counter.wrapping_sub(self.enc_tick);
        self.enc_tick = self.tick_counter;
        self.enc_streak = if gap <= ENC_BURST_TICKS {
            (self.enc_streak + 1).min(ENC_MAX_STREAK)
        } else {
            0
        };
        let len = self.total_len() as i32;
        let cur = self.selected_idx as i32;
        let accel = 1 + i32::from(self.enc_streak >> 1);
        let n = ((delta as i32).abs() * accel).min(ENC_MAX_STEPS);
        let fwd = delta > 0;
        // Only a fresh, deliberate detent wraps around an end; a continuous spin clamps there.
        let wrap = self.enc_streak == 0 && if fwd { cur + 1 >= len } else { cur == 0 };
        let next = match (wrap, fwd) {
            (true, true) => n - 1,
            (true, false) => len - n,
            (false, true) => cur + n,
            (false, false) => cur - n,
        }
        .clamp(0, (len - 1).max(0));
        if len == 0 || next == cur {
            return;
        }
        let animate = !wrap && crate::services::config().display.animations_enabled();
        self.select(next as u16, animate, false);
        Self::scroll_pip();
    }

    fn toggle_launcher_style(&mut self) {
        self.is_list_mode = !self.is_list_mode;
        self.is_pressed = false;
        let _ = crate::master_config()
            .prop_set(::abi::prop::LAUNCHER_STYLE, u8::from(self.is_list_mode));
        self.adjust_scroll(false);
        self.sync_window_and_icons();
        if crate::services::config().audio.key_beep != 0 {
            crate::services::play_beep(crate::services::melody::BeepType::Click);
        }
    }

    fn execute_target(&mut self, target: LauncherTarget) {
        self.is_pressed = false;
        match target {
            LauncherTarget::App(app_id) => {
                let _ = crate::services::post_event(Shortcut::LaunchApp(app_id).into());
            }
            LauncherTarget::Shortcut(sc) => {
                let _ = crate::services::post_event(sc.into());
            }
            LauncherTarget::Package(_pkg_idx) => {
                #[cfg(feature = "filesystem")]
                {
                    self.sync_window_and_icons();
                    if let Some(pkg) = catalog::get_catalog().entry_at_global(_pkg_idx) {
                        if !crate::orchestrator::launch_krx_shortcut(pkg.path.as_str()) {
                            catalog::get_catalog().mark_dirty();
                            catalog::get_catalog().scan(crate::services::storage_mut());
                            self.refresh_after_reload();
                        }
                    }
                }
            }
        }
    }

    pub fn on_start(&mut self) {
        #[cfg(feature = "filesystem")]
        catalog::get_catalog().scan(crate::services::storage_mut());
        self.sync_config();
        self.is_pressed = false;
        self.refresh_after_reload();
        self.adjust_scroll(false);
        crate::orchestrator::compositor::present_next_system_alert();
    }

    #[inline(always)]
    fn div6(n: usize) -> usize {
        (utils::math::div3_u16(n as u16).0 >> 1) as usize
    }

    fn resolve_digit_target_idx(&self, d: u8) -> Option<u16> {
        if !self.show_numbers {
            return None;
        }
        let total = self.total_len();
        let idx = if self.is_list_mode {
            (d - 1) as usize
        } else {
            if d > 6 {
                return None;
            }
            Self::div6(self.selected_idx as usize) * 6 + (d - 1) as usize
        };
        (idx < total).then_some(idx as u16)
    }

    pub fn on_event(&mut self, event: &Event) -> EventResult {
        let animated = crate::services::config().display.animations_enabled();

        match *event {
            Event::Tick => {
                self.tick_counter = self.tick_counter.wrapping_add(1);
                // Package headers and page artwork are resolved synchronously in
                // `sync_window_and_icons` on window/page change, so ticks never touch flash.
                let animating = self.is_list_mode && self.scroller.tick();
                if let Some(code) = self.repeater.tick()
                    && let Some(delta) = self.nav_delta(code)
                    && self.step_by(delta, true)
                {
                    return EventResult::Consumed;
                }
                let cadence_mask = if self.is_list_mode { 3 } else { 7 };
                return if animating || (animated && (self.tick_counter & cadence_mask) == 0) {
                    EventResult::Consumed
                } else {
                    EventResult::Ignored
                };
            }
            Event::Encoder(delta) if delta != 0 => {
                self.on_encoder(delta);
                return EventResult::Consumed;
            }
            Event::Key { code, state } => {
                self.repeater.handle_key(code, state);
                let digit_opt = code.to_digit();
                let max_direct = if self.is_list_mode { 9 } else { 6 };
                let is_direct = code == KeyCode::Menu
                    || (self.show_numbers
                        && digit_opt.is_some_and(|d| (1..=max_direct).contains(&d)));

                match state {
                    KeyState::Pressed => {
                        if code == KeyCode::Exit {
                            if self.is_pressed {
                                self.is_pressed = false;
                                return EventResult::Consumed;
                            }
                            return EventResult::Ignored;
                        }
                        if code == KeyCode::Star || code == KeyCode::Vm {
                            self.toggle_launcher_style();
                            return EventResult::Consumed;
                        }
                        if code == KeyCode::Ab {
                            let len = self.total_len();
                            if len > 1 {
                                let step = if self.is_list_mode { 4 } else { 6 };
                                let next = if (self.selected_idx as usize) + step < len {
                                    (self.selected_idx as usize) + step
                                } else {
                                    0
                                };
                                self.select(next as u16, false, false);
                            }
                            return EventResult::Consumed;
                        }
                        if code == KeyCode::Band {
                            if let Some(target) = self.target_at(0) {
                                self.execute_target(target);
                            }
                            return EventResult::Consumed;
                        }
                        if code == KeyCode::Menu {
                            self.is_pressed = true;
                            return EventResult::Consumed;
                        }
                        if let Some(d) = digit_opt {
                            if d == 0 {
                                if crate::hardware::HAS_FLASHLIGHT {
                                    self.execute_target(LauncherTarget::Shortcut(
                                        Shortcut::Flashlight,
                                    ));
                                }
                                return EventResult::Consumed;
                            }
                            if let Some(idx) = self.resolve_digit_target_idx(d) {
                                self.select(idx, animated, true);
                                return EventResult::Consumed;
                            }
                        }
                        if let Some(delta) = self.nav_delta(code) {
                            self.step_by(delta, false);
                            return EventResult::Consumed;
                        }
                    }
                    KeyState::Held if self.is_pressed && is_direct => {
                        if code == KeyCode::Menu {
                            self.is_pressed = false;
                            self.open_action_sheet();
                        }
                        return EventResult::Consumed;
                    }
                    KeyState::Released => {
                        if self.is_pressed && is_direct {
                            self.is_pressed = false;
                            if let Some(target) = self.target_at(self.selected_idx as usize) {
                                self.execute_target(target);
                                return EventResult::Consumed;
                            }
                        }
                        if self.nav_delta(code).is_some() {
                            return EventResult::Consumed;
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        EventResult::Ignored
    }

    #[inline(never)]
    fn render_grid(&self, canvas: &mut Canvas) {
        use gfx::fonts::tomthumb::FONT as TOMTHUMB;
        let total = self.total_len();
        if total == 0 {
            return;
        }
        let total_pages = Self::div6(total + 5);
        let page = Self::div6(self.selected_idx as usize);
        let start_idx = page * 6;
        let end_idx = (start_idx + 6).min(total);
        let anim_hop = i16::from(!self.is_pressed && ((self.tick_counter >> 3) & 1) == 1);
        let single = u8::from(total_pages == 1);
        let tile_h = 25 + single;

        for idx in start_idx..end_idx {
            let page_rel = idx - start_idx;
            let (col_idx, row_idx) = if page_rel >= 3 {
                (page_rel - 3, 1u8)
            } else {
                (page_rel, 0u8)
            };
            let tx = 2u8 + (col_idx as u8) * 42;
            let ty = 8 + single + row_idx * (26 + single);
            let is_sel = idx == self.selected_idx as usize;
            let Some(item) = self.target_at(idx) else {
                continue;
            };

            let fg = if is_sel {
                draw_selection_capsule(
                    canvas,
                    [tx, ty, 40, tile_h],
                    if self.is_pressed {
                        CAPSULE_ROUND
                    } else {
                        CAPSULE_FILL_ROUND
                    },
                )
            } else {
                Color::Fill
            };

            if self.show_numbers {
                gfx::text::draw_char(
                    canvas,
                    (tx + 3) as i16,
                    (ty + 6) as i16,
                    (b'1' + page_rel as u8) as char,
                    &TOMTHUMB,
                    fg,
                );
            }

            let base_icon_y = if self.show_labels { ty + 2 } else { ty + 5 };
            let icon_y = base_icon_y as i16 - if is_sel { anim_hop } else { 0 };
            gfx::icons::draw_icon_16(
                canvas,
                (tx + 12) as i16,
                icon_y,
                item.icon_16(self.icon_slot_for(idx)),
                fg,
            );

            if self.show_labels {
                let lbl = gfx::text::localize_scratch(item.title(), true);
                let w = gfx::text::str_width(lbl, &TOMTHUMB);
                let lx = if w > 36 {
                    (tx + 2) as i16
                } else {
                    (tx + 20) as i16 - (w >> 1)
                };
                gfx::text::draw_str_ellipsis(
                    canvas,
                    lx,
                    (ty + tile_h - 2) as i16,
                    lbl,
                    &TOMTHUMB,
                    fg,
                    (tx + 38) as i16,
                );
            }
        }

        if total_pages > 1 {
            let visible = total_pages.min(9);
            let first = page.saturating_sub(4).min(total_pages - visible);
            let total_w = (visible as u8 - 1) * 5 + 8;
            let mut x = 64u8 - (total_w >> 1);
            for d in 0..visible {
                let p = first + d;
                let is_edge =
                    (d == 0 && first > 0) || (d + 1 == visible && first + visible < total_pages);
                let w = if p == page {
                    8u8
                } else if is_edge {
                    1u8
                } else {
                    2u8
                };
                canvas.fill_rect(x, 61, w, 2, Color::Fill);
                x += w + 3;
            }
        }
    }

    #[inline(never)]
    fn render_list(&self, canvas: &mut Canvas) {
        let total = self.total_len();
        if total == 0 {
            return;
        }
        let scroll_y = self.scroller.current();
        let start = self.scroll_top as usize;
        let end = (start + 5).min(total);
        let torch_on = is_torch_on();

        #[cfg(all(target_arch = "arm", feature = "radio"))]
        let active_freq_hz = crate::services::radio::radio_view().active_freq_hz;
        #[cfg(not(all(target_arch = "arm", feature = "radio")))]
        let active_freq_hz = 0u32;

        let mut freq_buf = [0u8; 12];
        let freq_str: &str = if active_freq_hz >= 1_000_000 {
            gfx::text::format_int_fixed(
                utils::math::div1000_u32(active_freq_hz) as i32,
                3,
                "",
                "",
                &mut freq_buf,
            )
        } else {
            ""
        };

        for i in start..end {
            let Some(item) = self.target_at(i) else {
                continue;
            };
            let row_top = 9 + (i as i16 * 13) - scroll_y;
            if row_top <= -5 || row_top >= 64 {
                continue;
            }
            let is_sel = i == self.selected_idx as usize;
            let has_num = self.show_numbers && i < 9;
            let title = if self.show_labels { item.title() } else { "" };
            let mut spec = gfx::elements::ListRowSpec::new(2, row_top, 120, 13, title);
            spec.clip_top = 8;
            spec.prefix_icon = has_num.then_some(&gfx::icons::ICON_NONE);
            spec.icon = Some(item.icon_8());
            if matches!(item, LauncherTarget::Shortcut(Shortcut::Flashlight)) && torch_on {
                spec.value = "ON";
            } else if i == 0 && !freq_str.is_empty() {
                spec.value = freq_str;
            }
            if is_sel {
                let phase = ((self.tick_counter >> 2) & 3) as i8;
                spec.flags = gfx::elements::ROW_SELECTED
                    | gfx::elements::ROW_CHEVRON
                    | if self.is_pressed {
                        gfx::elements::ROW_OUTLINE
                    } else {
                        0
                    };
                spec.chevron_dx = (if phase == 3 { 1 } else { phase }) - 2;
            }
            gfx::elements::draw_list_row(canvas, &spec);

            if has_num && row_top >= 6 && row_top + 10 <= 64 {
                let d = [b'1' + i as u8];
                let key_str = unsafe { core::str::from_utf8_unchecked(&d) };
                gfx::elements::draw_key_badge_box(
                    canvas,
                    5,
                    row_top + 3,
                    key_str,
                    is_sel && !self.is_pressed,
                );
            }
        }

        canvas.fill_rect(0, 0, 128, 8, Color::Clear);
        if total > 4 {
            gfx::elements::draw_scrollbar(
                canvas,
                125,
                9,
                52,
                scroll_y.max(0) as usize,
                total * 13,
                52,
            );
        }
    }

    fn selected_is_user_pkg(&self) -> Option<u16> {
        let LauncherTarget::Package(global_idx) = self.target_at(self.selected_idx as usize)? else {
            return None;
        };
        let cat = catalog::get_catalog();
        let rel = global_idx.checked_sub(cat.win_start)? as usize;
        let target_name = cat.entries.get(rel)?.filename();
        #[cfg(feature = "filesystem")]
        {
            let mut dir_off = 0u16;
            let mut found = None;
            let _ = crate::services::storage_mut().list_dir("/apps", 0, &mut |name, _, _, _, _| {
                if catalog::extract_filename(name) == target_name {
                    found = Some(dir_off);
                    return false;
                }
                dir_off = dir_off.saturating_add(1);
                true
            });
            found
        }
        #[cfg(not(feature = "filesystem"))]
        {
            let _ = target_name;
            None
        }
    }

    fn open_action_sheet(&mut self) {
        if let Some(dir_off) = self.selected_is_user_pkg() {
            let _ = crate::orchestrator::launch_krx_shortcut_arg(
                "/apps/pkgman.mod",
                (dir_off as u32) | 0x8000_0000,
            );
        } else if self.target_at(self.selected_idx as usize).is_some() {
            crate::orchestrator::compositor::active_modal_mut().show_toast("Built-in OS App", 1200);
        }
    }

    pub fn on_modal_result(&mut self, _result: &kernel::app::ModalResult<'_>) -> EventResult {
        EventResult::Ignored
    }

    pub fn render(&self, canvas: &mut Canvas) {
        if self.is_list_mode {
            self.render_list(canvas);
        } else {
            self.render_grid(canvas);
        }
    }

    pub fn render_with_status(&self, canvas: &mut Canvas, sb_cfg: &mut StatusBarConfig<'_>) {
        self.render(canvas);
        sb_cfg.visible = true;
        sb_cfg.context = ::abi::StatusBarContext::IconicHome;
        sb_cfg.title = Some(home_left_label());
        sb_cfg.left_badge = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static CATALOG_TEST_LOCK: core::sync::atomic::AtomicBool =
        core::sync::atomic::AtomicBool::new(false);

    struct CatalogTestGuard;
    impl CatalogTestGuard {
        fn lock() -> Self {
            while CATALOG_TEST_LOCK
                .compare_exchange_weak(
                    false,
                    true,
                    core::sync::atomic::Ordering::Acquire,
                    core::sync::atomic::Ordering::Relaxed,
                )
                .is_err()
            {
                core::hint::spin_loop();
            }
            Self
        }
    }
    impl Drop for CatalogTestGuard {
        fn drop(&mut self) {
            CATALOG_TEST_LOCK.store(false, core::sync::atomic::Ordering::Release);
        }
    }

    #[test]
    fn launcher_entries_and_targets_are_compact() {
        let _guard = CatalogTestGuard::lock();
        assert!(core::mem::size_of::<LauncherTarget>() <= 4);
        let cat = catalog::get_catalog();
        cat.entries.clear();
        cat.total_apps = 0;
        cat.win_start = 0;
        cat.has_vfo_krx = false;
        cat.has_settings_krx = false;

        let mut slot = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(slot.as_mut_ptr()) };
        let app = unsafe { slot.assume_init_mut() };

        assert_eq!(app.total_len(), 3);
        let e0 = app.target_at(0).unwrap();
        let e1 = app.target_at(1).unwrap();
        let e2 = app.target_at(2).unwrap();
        assert_eq!(e0.title(), "Radio");
        assert_eq!(e1.title(), "Settings");
        assert_eq!(e1, LauncherTarget::App(APP_ID_SETTINGS as u8));

        crate::data::arena::transient_arena_bytes_mut()[..1024].fill(0xAA);
        assert_eq!(e0.title(), "Radio");
        assert_eq!(e1.title(), "Settings");
        assert_eq!(e2.title(), "Torch");
        assert_eq!(e0.icon_16(0xFF), gfx::icons::ICON_16_RADIO);
    }

    #[test]
    fn unbounded_launcher_supports_over_24_apps_and_multi_digit_pages() {
        let _guard = crate::orchestrator::compositor::test_guard::UiTestGuard::lock();
        let _guard = CatalogTestGuard::lock();
        let cat = catalog::get_catalog();
        cat.entries.clear();
        cat.total_apps = 64;
        cat.win_start = 24;
        cat.has_vfo_krx = true;
        cat.has_settings_krx = true;
        let _ = cat.entries.push(catalog::PackageCatalogEntry {
            exec_type: kernel::runtime::KrxExecType::App,
            is_valid: true,
            icon_id: ::abi::icon::APPS as u16,
            icon_16_off: 0,
            icon_8: *gfx::icons::ICON_APPS,
            title: utils::format::InlineStr::from_str("App 25"),
            path: utils::format::InlineStr::from_str("/apps/app25.pkg"),
        });

        let mut slot = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(slot.as_mut_ptr()) };
        let app = unsafe { slot.assume_init_mut() };

        // 2 builtins + 64 user apps + 1 Torch = 67 entries (12 grid pages!)
        assert_eq!(app.total_len(), 67);
        assert_eq!(LauncherApp::div6(66), 11);
        assert_eq!(LauncherApp::div6(67 + 5), 12);

        // Slot 26 = user app global index 24 -> resolved from sliding window at win_start=24
        let e26 = app.target_at(26).unwrap();
        assert_eq!(e26, LauncherTarget::Package(24));
        assert_eq!(e26.title(), "App 25");

        // Last slot = Torch
        assert_eq!(
            app.target_at(66).unwrap(),
            LauncherTarget::Shortcut(Shortcut::Flashlight)
        );

        // Rendering grid on page 11 (selected_idx = 66) does not panic or overflow dots
        app.selected_idx = 66;
        let mut canvas = Canvas::new();
        app.render(&mut canvas);

        // Home status bar top-left shows synced RTC HH:MM when set, otherwise model/tag/Home
        let lbl = home_left_label();
        assert!(!lbl.is_empty());
        let dt = kernel::service::rtc::CivilDateTime {
            year: 2026,
            month: 12,
            day: 15,
            hour: 9,
            min: 7,
            sec: 0,
            weekday: 2,
        };
        assert!(crate::services::rtc::set_civil_time(&dt, 0));
        assert_eq!(home_left_label(), "09:07");

        cat.entries.clear();
        cat.total_apps = 0;
        cat.win_start = 0;
        cat.has_vfo_krx = false;
        cat.has_settings_krx = false;
    }

    #[test]
    fn launcher_preserves_selection_and_scroll_across_exit_and_style_toggle() {
        let _guard = CatalogTestGuard::lock();
        let cat = catalog::get_catalog();
        cat.entries.clear();
        cat.total_apps = 0;
        cat.win_start = 0;
        let mut app = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(app.as_mut_ptr()) };
        let app = unsafe { app.assume_init_mut() };
        app.selected_idx = 2;
        app.adjust_scroll(false);
        assert_eq!(app.selected_idx, 2);
        let saved_scroll = app.scroll_top;

        let mut canvas = Canvas::new();
        app.render(&mut canvas);
        assert_eq!(
            app.on_event(&Event::Key {
                code: KeyCode::Star,
                state: KeyState::Pressed,
            }),
            EventResult::Consumed
        );
        assert!(app.is_list_mode);
        assert_eq!(app.selected_idx, 2);
        canvas.clear();
        app.render(&mut canvas);

        app.refresh_after_reload();
        app.adjust_scroll(false);
        assert_eq!(app.selected_idx, 2);
        assert_eq!(app.scroll_top, saved_scroll);

        // V/M toggles back to Grid preserving selection, A/B cycles page/wrap, Band launches entry 0.
        assert_eq!(
            app.on_event(&Event::Key {
                code: KeyCode::Vm,
                state: KeyState::Pressed,
            }),
            EventResult::Consumed
        );
        assert!(!app.is_list_mode);
        assert_eq!(app.selected_idx, 2);

        assert_eq!(
            app.on_event(&Event::Key {
                code: KeyCode::Ab,
                state: KeyState::Pressed,
            }),
            EventResult::Consumed
        );
        assert_eq!(app.selected_idx, 0);

        while crate::system::dequeue_event().is_some() {}
        assert_eq!(
            app.on_event(&Event::Key {
                code: KeyCode::Band,
                state: KeyState::Pressed,
            }),
            EventResult::Consumed
        );
        assert!(crate::system::dequeue_event().is_some());

        let _ = crate::master_config().prop_set(::abi::prop::LAUNCHER_STYLE, 0);
    }

    #[test]
    fn encoder_accelerates_on_fast_spins_and_stops_at_edges() {
        let _guard = CatalogTestGuard::lock();
        let cat = catalog::get_catalog();
        cat.entries.clear();
        cat.total_apps = 0;
        cat.win_start = 0;
        let mut slot = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(slot.as_mut_ptr()) };
        let app = unsafe { slot.assume_init_mut() };
        // A full in-memory window (<= MAX_CATALOG_PACKAGES) never re-lists `/apps` in tests.
        cat.total_apps = catalog::MAX_CATALOG_PACKAGES as u16;
        let total = app.total_len();

        // Slow detents (ticks apart) move exactly one tile each.
        app.tick_counter = 100;
        app.enc_tick = 0;
        assert_eq!(app.on_event(&Event::Encoder(1)), EventResult::Consumed);
        assert_eq!(app.selected_idx, 1);
        app.tick_counter = 120;
        app.on_event(&Event::Encoder(1));
        assert_eq!(app.selected_idx, 2);

        // A fast burst (same tick) builds a streak and sweeps further per detent.
        for _ in 0..3 {
            app.on_event(&Event::Encoder(1));
        }
        assert!(app.selected_idx as usize > 2 + 3);
        assert!((app.selected_idx as usize) < total);

        // Spinning fast past the end stops at the last tile instead of wrapping mid-spin.
        for _ in 0..20 {
            app.on_event(&Event::Encoder(8));
        }
        assert_eq!(app.selected_idx as usize, total - 1);

        // A fresh, slow detent at the edge still wraps (deliberate single click).
        app.tick_counter = app.tick_counter.wrapping_add(40);
        app.on_event(&Event::Encoder(1));
        assert_eq!(app.selected_idx, 0);
        assert!(!app.is_pressed);

        // Backward spin from 0 wraps once to the end, then walks back without wrapping again.
        app.tick_counter = app.tick_counter.wrapping_add(40);
        app.on_event(&Event::Encoder(-3));
        assert_eq!(app.selected_idx as usize, total - 3);

        cat.total_apps = 0;
    }

    #[test]
    fn catalog_drops_non_app_entries_without_disturbing_neighbours() {
        let _guard = CatalogTestGuard::lock();
        let cat = catalog::get_catalog();
        cat.entries.clear();
        cat.actions.clear();
        for (title, path) in [("Clock", "/apps/clock.pkg"), ("Info", "/apps/sysinfo.pkg")] {
            let _ = cat.entries.push(catalog::PackageCatalogEntry {
                exec_type: kernel::runtime::KrxExecType::App,
                is_valid: true,
                icon_id: ::abi::icon::APPS as u16,
                icon_16_off: 0,
                icon_8: [0; 8],
                title: utils::format::InlineStr::from_str(title),
                path: utils::format::InlineStr::from_str(path),
            });
        }
        cat.total_apps = 2;
        cat.win_start = 0;
        cat.hydrated_len = 2;

        // `sysinfo` hydrates as a module -> removed from both window and global count.
        cat.remove_entry(1);
        assert_eq!(cat.entries.len(), 1);
        assert_eq!(cat.total_apps, 1);
        assert_eq!(cat.hydrated_len, 1);
        assert!(!cat.needs_hydration());
        assert_eq!(cat.entries[0].title.as_str(), "Clock");

        let mut slot = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(slot.as_mut_ptr()) };
        let app = unsafe { slot.assume_init_mut() };
        app.selected_idx = 2;
        app.refresh_after_reload();
        assert_eq!(app.selected_idx, 2);
        assert_eq!(app.target_at(2).unwrap().title(), "Clock");
        assert_ne!(app.target_at(3), Some(LauncherTarget::Package(1)));

        cat.entries.clear();
        cat.total_apps = 0;
        cat.hydrated_len = 0;
    }

    #[test]
    fn trailing_held_and_released_without_press_never_launches_radio() {
        let mut app = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(app.as_mut_ptr()) };
        let app = unsafe { app.assume_init_mut() };
        assert_eq!(app.selected_idx, 0);
        assert!(!app.is_pressed);

        while crate::system::dequeue_event().is_some() {}

        let held_res = app.on_event(&Event::Key {
            code: KeyCode::Menu,
            state: KeyState::Held,
        });
        assert_eq!(held_res, EventResult::Ignored);
        assert!(!app.is_pressed);

        let rel_res = app.on_event(&Event::Key {
            code: KeyCode::Menu,
            state: KeyState::Released,
        });
        assert_eq!(rel_res, EventResult::Ignored);
        assert!(crate::system::dequeue_event().is_none());
    }

    #[test]
    fn long_press_menu_opens_action_sheet_and_exit_preserves_selection() {
        let _guard = crate::orchestrator::compositor::test_guard::UiTestGuard::lock();
        let mut slot = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(slot.as_mut_ptr()) };
        let app = unsafe { slot.assume_init_mut() };
        app.selected_idx = 1;
        let modal = crate::orchestrator::compositor::active_modal_mut();
        modal.dismiss();

        assert_eq!(
            app.on_event(&Event::Key {
                code: KeyCode::Menu,
                state: KeyState::Pressed,
            }),
            EventResult::Consumed
        );
        assert_eq!(
            app.on_event(&Event::Key {
                code: KeyCode::Menu,
                state: KeyState::Held,
            }),
            EventResult::Consumed
        );
        assert!(modal.is_active());
        assert!(modal.toast.is_active);

        modal.toast.is_active = false;
        assert!(!modal.is_active());
        assert_eq!(app.selected_idx, 1);
    }

    #[test]
    fn monkey_test_launcher_grid_list_and_sheets() {
        let _guard = crate::orchestrator::compositor::test_guard::UiTestGuard::lock();
        const KEYS: [KeyCode; 12] = [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Menu,
            KeyCode::Exit,
            KeyCode::Star,
            KeyCode::Key0,
            KeyCode::Key1,
            KeyCode::Key2,
            KeyCode::Key5,
            KeyCode::KeyF,
            KeyCode::Hash,
            KeyCode::Side1,
        ];

        let mut slot = core::mem::MaybeUninit::<LauncherApp>::zeroed();
        unsafe { LauncherApp::init_at(slot.as_mut_ptr()) };
        let app = unsafe { slot.assume_init_mut() };
        app.on_start();

        let mut canvas = Canvas::new();
        let mut rng: u32 = 0x1A0C_BEEF;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        for step in 0..2500usize {
            let r = next_u32();
            match r % 14 {
                0..=4 => {
                    let _ = app.on_event(&Event::Tick);
                }
                5..=9 => {
                    let code = KEYS[((r >> 8) as usize) % KEYS.len()];
                    let state = match (r >> 16) % 3 {
                        0 => KeyState::Pressed,
                        1 => KeyState::Held,
                        _ => KeyState::Released,
                    };
                    let _ = app.on_event(&Event::Key { code, state });
                }
                10 => {
                    let delta = if (r & 0x100) == 0 { 1 } else { -1 };
                    let _ = app.on_event(&Event::Encoder(delta));
                }
                11 => {
                    crate::master_config().apps.launcher_style = ((r >> 8) & 1) as u8;
                }
                12 => {
                    let modal = crate::orchestrator::compositor::active_modal_mut();
                    if modal.is_active() {
                        modal.dismiss();
                    }
                    let res = match (r >> 8) % 3 {
                        0 => kernel::app::ModalResult::Dismissed(1),
                        1 => kernel::app::ModalResult::SheetSelected {
                            tag: 1,
                            index: ((r >> 16) % 4) as usize,
                        },
                        _ => kernel::app::ModalResult::Confirmed(1),
                    };
                    app.on_modal_result(&res);
                }
                _ => {
                    app.on_start();
                }
            }

            let count = app.total_len();
            if count > 0 {
                assert!(
                    (app.selected_idx as usize) < count,
                    "selected_idx {} out of bounds (count={count}) at step {step}",
                    app.selected_idx
                );
            }
            if (step & 31) == 0 {
                canvas.clear();
                app.render(&mut canvas);
            }
        }

        crate::orchestrator::compositor::active_modal_mut().dismiss();
        while crate::system::dequeue_event().is_some() {}
    }
}
