"""Built-in Boot & Audio Studio plugin: 128x64 ST7565 splash pixel editor, KT v1 jingle/roger composer & RigWire provisioner."""

from __future__ import annotations

import threading
from pathlib import Path
from typing import Any

from ...device.media import (
    ANIM_MAX_FRAMES,
    AUDIO_CFG_PATH,
    BUILTIN_JINGLE_PRESETS,
    BUILTIN_ROGER_PRESETS,
    BUILTIN_SPLASH_PRESETS,
    DISPLAY_CFG_PATH,
    DITHER_MODES,
    FIT_MODES,
    JINGLE_DIR,
    NOTE_FREQS_HZ,
    ROGER_DIR,
    SPLASH_ANIM_NAMES,
    SPLASH_DIR,
    SPLASH_DUR_NAMES,
    SPLASH_FORMATS,
    SPLASH_H,
    SPLASH_RAW_LEN,
    SPLASH_W,
    apply_boot_transition,
    decode_kt_ton,
    decode_splash_blob,
    draw_line,
    draw_rect,
    encode_kt_ton,
    encode_splash_blob,
    export_splash_png,
    flip_h_raw,
    flip_v_raw,
    flood_fill,
    get_pixel,
    import_media_frames,
    invert_raw,
    packbits_decompress,
    parse_audio_cfg,
    parse_display_cfg,
    patch_audio_cfg,
    patch_display_cfg,
    provision_media_pack,
    render_text_banner,
)
from ..api import PluginContext, PluginManifest


class BootMediaPlugin:
    """First-party studio for boot splashes, boot jingles, roger beeps & RigWire media provisioning."""

    manifest = PluginManifest(
        id="farad.boot-media",
        name="Boot & Audio Studio",
        version="1.0.0",
        description="Draw or import 128x64 boot splashes, compose & audition KT v1 jingles/rogers, and provision over RigWire.",
        capabilities=("events.subscribe", "ui.page", "ui.action", "radio.read", "fs.read", "fs.write"),
        icon="preferences-desktop-theme-symbolic",
        builtin=True,
    )

    def __init__(self) -> None:
        self._ctx: PluginContext | None = None
        self._page: _BootMediaPage | None = None

    def activate(self, ctx: PluginContext) -> None:
        self._ctx = ctx
        ctx.register_page(
            "studio",
            "Boot & Audio",
            "preferences-desktop-theme-symbolic",
            self._build_page,
            section="Content & Code",
            order=32,
            subtitle="Boot splash editor, jingles, roger beeps & RigWire provisioning",
        )
        ctx.register_action(
            "provision-all",
            "Boot & Audio: Provision All Media via RigWire",
            self._provision_all_action,
            subtitle="Push curated boot splashes, jingles & roger tones to radio KernFS",
            mutates=True,
        )
        ctx.subscribe("link.connected", lambda _e: self._refresh(), main_thread=True)
        ctx.subscribe("link.disconnected", lambda _e: self._refresh(), main_thread=True)

    def deactivate(self) -> None:
        self._page = None
        self._ctx = None

    def _provision_all_action(self) -> None:
        assert self._ctx is not None
        if self._page is not None:
            self._page.provision_selected(splashes=True, jingles=True, rogers=True, set_defaults=False)
        else:
            be = self._ctx.link.fs_backend
            if be is None:
                self._ctx.toast("Connect a radio or emulator first")
                return
            counts = provision_media_pack(be, splashes=True, jingles=True, rogers=True)
            self._ctx.toast(
                f"Provisioned {counts['splashes']} splashes, {counts['jingles']} jingles, {counts['rogers']} rogers"
            )

    def _refresh(self) -> None:
        if self._page is not None:
            self._page.refresh_from_radio()

    def _build_page(self) -> Any:
        assert self._ctx is not None
        self._page = _BootMediaPage(self._ctx)
        return self._page.widget


class _BootMediaPage:
    """Clean, 3-tab Libadwaita studio for Boot Splashes, Jingles/Rogers, and RigWire Media Provisioning."""

    def __init__(self, ctx: PluginContext) -> None:
        import gi

        gi.require_version("Gtk", "4.0")
        gi.require_version("Adw", "1")
        from gi.repository import Adw, Gdk, GLib, Gtk

        self._Adw = Adw
        self._Gdk = Gdk
        self._GLib = GLib
        self._Gtk = Gtk
        self._ctx = ctx
        self._syncing = False

        # Splash & ANIM v1 editor state
        self._frames: list[bytearray] = [packbits_decompress(BUILTIN_SPLASH_PRESETS[0][2])]
        self._frame_idx: int = 0
        self._frame_ms: int = 80
        self._anim_loop: bool = True
        self._splash_fmt: str = "auto"  # auto | rle | img | anm
        self._undo: list[bytearray] = []
        self._redo: list[bytearray] = []
        self._tool = "pencil"  # pencil | brush | line | rect | fill
        self._px_aspect = 1.35  # Authentic ST7565 rectangular pixel height/width ratio
        self._drag_origin: tuple[int, int] | None = None
        self._drag_cur: tuple[int, int] | None = None
        self._drag_ink = True
        self._last_pt: tuple[int, int] | None = None
        self._import_path: Path | None = None
        self._active_splash_path = f"{SPLASH_DIR}/01_quansheng.rle"
        self._preview_timer: int = 0
        self._preview_step: int = 0
        self._preview_buf: bytearray | None = None

        # Audio composer state
        self._audio_kind = "jingle"  # jingle | roger
        self._notes: list[tuple[int, int]] = list(BUILTIN_JINGLE_PRESETS[0][2])
        self._active_jingle_path = f"{JINGLE_DIR}/01_chime.ton"
        self._active_roger_path = f"{ROGER_DIR}/01_classic.ton"

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self.refresh_from_radio())
        self.widget.connect("unmap", lambda _w: self._stop_preview())
        self._update_splash_stats()
        self._rebuild_note_rows()

    @property
    def _raw(self) -> bytearray:
        return self._frames[self._frame_idx]

    @_raw.setter
    def _raw(self, value: bytearray) -> None:
        self._frames[self._frame_idx] = value

    # ------------------------------------------------------------------ UI Build
    def _build(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk

        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.view_stack = Adw.ViewStack(vexpand=True)
        switcher = Adw.ViewSwitcher(stack=self.view_stack, policy=Adw.ViewSwitcherPolicy.WIDE)
        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, halign=Gtk.Align.CENTER)
        bar.add_css_class("emu-tab-bar")
        bar.append(switcher)
        root.append(bar)

        self.view_stack.add_titled_with_icon(
            self._build_tab_splash(), "splash", "Boot Splash", "image-x-generic-symbolic"
        )
        self.view_stack.add_titled_with_icon(
            self._build_tab_audio(), "audio", "Jingles & Rogers", "audio-x-generic-symbolic"
        )
        self.view_stack.add_titled_with_icon(
            self._build_tab_provision(), "provision", "Provision", "emblem-synchronizing-symbolic"
        )
        root.append(self.view_stack)
        return root

    # --------------------------------------------------------- Tab 1: Boot Splash
    def _build_tab_splash(self) -> Any:
        Adw, Gtk, Gio = self._Adw, self._Gtk, __import__("gi.repository.Gio", fromlist=["Gio"])

        page = Adw.PreferencesPage()

        # ── 1. Canvas Card (quiet GNOME HIG toolbar + authentic ST7565 bezel + timeline bar) ──
        grp_canvas = Adw.PreferencesGroup(
            title="Boot Splash &amp; Animation",
            description="128×64 ST7565 · Left-drag draws, right-drag erases",
        )

        # Clean top-right actions: Import… + Overflow Menu (Presets, Transform, Banner, Aspect)
        hdr_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        btn_import = Gtk.Button(label="Import…", tooltip_text="Import PNG, JPG, WebP, GIF, APNG, .rle, .img, or .anm")
        btn_import.connect("clicked", lambda _b: self._pick_import_image())
        hdr_box.append(btn_import)

        # Callsign Banner Popover (launched cleanly from menu or button)
        pop_banner = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        for m in ("top", "bottom", "start", "end"):
            getattr(pop_banner, f"set_margin_{m}")(12)
        pop_banner.set_size_request(240, -1)
        lbl_b = Gtk.Label(label="Callsign Banner", xalign=0)
        lbl_b.add_css_class("heading")
        e_title = Gtk.Entry(placeholder_text="Callsign (e.g. K7DRW)", text="FARAD")
        e_sub = Gtk.Entry(placeholder_text="Subtitle", text="MICROKERNEL OS")
        chk_border = Gtk.CheckButton(label="Double frame border", active=True)
        banner_pop = Gtk.Popover(child=pop_banner)
        b_gen = Gtk.Button(label="Generate")
        b_gen.add_css_class("suggested-action")
        b_gen.connect(
            "clicked",
            lambda _b: (
                self._stop_preview(),
                self._push_undo(),
                self._set_raw(render_text_banner(e_title.get_text(), e_sub.get_text(), border=chk_border.get_active())),
                banner_pop.popdown(),
            ),
        )
        for w in (lbl_b, e_title, e_sub, chk_border, b_gen):
            pop_banner.append(w)
        btn_banner = Gtk.MenuButton(label="Banner", popover=banner_pop, tooltip_text="Generate crisp 128×64 callsign banner")
        hdr_box.append(btn_banner)

        # Native Gio.Menu overflow for Presets, Transforms, and Display Aspect
        ag = Gio.SimpleActionGroup()
        for idx, (fname, _lbl, rle) in enumerate(BUILTIN_SPLASH_PRESETS):
            act = Gio.SimpleAction.new(f"preset-{idx}", None)
            act.connect("activate", lambda _a, _p, fn=fname, d=rle: self._load_splash_preset(fn, d))
            ag.add_action(act)
        for name, cb in (
            ("flip-h", self._splash_flip_h),
            ("flip-v", self._splash_flip_v),
            ("invert", self._splash_invert),
            ("clear", self._splash_clear),
            ("aspect", self._toggle_pixel_aspect),
        ):
            act = Gio.SimpleAction.new(name, None)
            act.connect("activate", lambda _a, _p, f=cb: f())
            ag.add_action(act)

        menu = Gio.Menu()
        sec_pre = Gio.Menu()
        for idx, (_fname, lbl, _rle) in enumerate(BUILTIN_SPLASH_PRESETS):
            sec_pre.append(lbl, f"splash.preset-{idx}")
        menu.append_submenu("Presets", sec_pre)

        sec_tr = Gio.Menu()
        sec_tr.append("Flip Horizontal", "splash.flip-h")
        sec_tr.append("Flip Vertical", "splash.flip-v")
        sec_tr.append("Invert Pixels", "splash.invert")
        sec_tr.append("Clear Frame", "splash.clear")
        menu.append_section(None, sec_tr)

        sec_disp = Gio.Menu()
        sec_disp.append("Toggle 1.35× LCD / 1:1 Aspect", "splash.aspect")
        menu.append_section(None, sec_disp)

        btn_more = Gtk.MenuButton(icon_name="view-more-symbolic", menu_model=menu, tooltip_text="Presets & frame actions")
        btn_more.add_css_class("flat")
        hdr_box.append(btn_more)
        grp_canvas.set_header_suffix(hdr_box)

        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        card.add_css_class("card")
        card.insert_action_group("splash", ag)
        for m in ("top", "bottom", "start", "end"):
            getattr(card, f"set_margin_{m}")(0)

        # Quiet drawing toolbar (centered linked tools + undo/redo)
        tb_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        tb_row.set_margin_top(10)
        tb_row.set_margin_start(12)
        tb_row.set_margin_end(12)

        tool_seg = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        tool_seg.add_css_class("linked")
        self._tool_btns: dict[str, Any] = {}
        for tid, lbl in (("pencil", "1px"), ("brush", "2px"), ("line", "Line"), ("rect", "Rect"), ("fill", "Fill")):
            tb = Gtk.ToggleButton(label=lbl, active=(tid == self._tool))
            tb.connect("toggled", self._on_tool_toggled, tid)
            tool_seg.append(tb)
            self._tool_btns[tid] = tb
        tb_row.append(tool_seg)

        spacer = Gtk.Box(hexpand=True)
        tb_row.append(spacer)

        for icon, tip, fn in (
            ("edit-undo-symbolic", "Undo", self._splash_undo),
            ("edit-redo-symbolic", "Redo", self._splash_redo),
        ):
            ob = Gtk.Button(icon_name=icon, tooltip_text=tip)
            ob.add_css_class("flat")
            ob.connect("clicked", lambda _b, f=fn: f())
            tb_row.append(ob)
        card.append(tb_row)

        # Authentic 128x64 ST7565 LCD Canvas
        bezel = Gtk.Box(hexpand=True, halign=Gtk.Align.FILL)
        bezel.add_css_class("splash-bezel")
        bezel.set_margin_start(12)
        bezel.set_margin_end(12)
        self.canvas_frame = Gtk.AspectFrame(
            xalign=0.5,
            yalign=0.5,
            ratio=float(SPLASH_W) / (float(SPLASH_H) * self._px_aspect),
            obey_child=False,
            hexpand=True,
            halign=Gtk.Align.FILL,
        )
        self.canvas = Gtk.DrawingArea(content_width=240, content_height=162, hexpand=True, vexpand=True)
        self.canvas.set_draw_func(self._draw_splash_canvas)

        drag_l = Gtk.GestureDrag(button=1)
        drag_l.connect("drag-begin", lambda _g, x, y: self._canvas_down(x, y, True))
        drag_l.connect("drag-update", lambda _g, dx, dy: self._canvas_move(dx, dy))
        drag_l.connect("drag-end", lambda _g, dx, dy: self._canvas_up(dx, dy))
        self.canvas.add_controller(drag_l)

        drag_r = Gtk.GestureDrag(button=3)
        drag_r.connect("drag-begin", lambda _g, x, y: self._canvas_down(x, y, False))
        drag_r.connect("drag-update", lambda _g, dx, dy: self._canvas_move(dx, dy))
        drag_r.connect("drag-end", lambda _g, dx, dy: self._canvas_up(dx, dy))
        self.canvas.add_controller(drag_r)

        self.canvas_frame.set_child(self.canvas)
        bezel.append(self.canvas_frame)
        card.append(bezel)

        # Bottom Playback & Frame Timeline Bar
        tl_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        tl_row.set_margin_bottom(10)
        tl_row.set_margin_start(12)
        tl_row.set_margin_end(12)

        self.btn_preview = Gtk.ToggleButton(
            icon_name="media-playback-start-symbolic",
            tooltip_text="Preview animation or boot transition live on canvas",
        )
        self.btn_preview.connect("toggled", self._on_preview_toggled)
        tl_row.append(self.btn_preview)

        nav_seg = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        nav_seg.add_css_class("linked")
        self.btn_prev_frame = Gtk.Button(icon_name="go-previous-symbolic", tooltip_text="Previous frame")
        self.btn_prev_frame.connect("clicked", lambda _b: self._step_frame(-1))
        self.lbl_frame_pos = Gtk.Label(label="1 / 1")
        self.lbl_frame_pos.add_css_class("numeric")
        self.lbl_frame_pos.add_css_class("dim-label")
        self.lbl_frame_pos.set_margin_start(8)
        self.lbl_frame_pos.set_margin_end(8)
        self.btn_next_frame = Gtk.Button(icon_name="go-next-symbolic", tooltip_text="Next frame")
        self.btn_next_frame.connect("clicked", lambda _b: self._step_frame(1))
        nav_seg.append(self.btn_prev_frame)
        nav_seg.append(self.btn_next_frame)
        tl_row.append(nav_seg)
        tl_row.append(self.lbl_frame_pos)

        tl_row.append(Gtk.Box(hexpand=True))

        self.splash_size_label = Gtk.Label(label="—")
        self.splash_size_label.add_css_class("caption")
        self.splash_size_label.add_css_class("numeric")
        self.splash_size_label.add_css_class("dim-label")
        tl_row.append(self.splash_size_label)

        for icon, tip, cb in (
            ("list-add-symbolic", "Add blank frame", lambda: self._add_frame(duplicate=False)),
            ("edit-copy-symbolic", "Duplicate current frame", lambda: self._add_frame(duplicate=True)),
            ("list-remove-symbolic", "Delete current frame", self._delete_frame),
        ):
            fb = Gtk.Button(icon_name=icon, tooltip_text=tip)
            fb.add_css_class("flat")
            fb.connect("clicked", lambda _b, f=cb: f())
            tl_row.append(fb)
        card.append(tl_row)

        grp_canvas.add(card)
        page.add(grp_canvas)

        # ── 2. Import & Quantization (shown automatically after importing an image or GIF) ──
        self.grp_import = Adw.PreferencesGroup(title="Image &amp; GIF Quantization")
        self.grp_import.set_visible(False)

        self.combo_dither = Adw.ComboRow(
            title="Dithering",
            subtitle="Ordered Bayer 4×4 gives cleanest LCD gradients &amp; smallest RLE/ANIM files",
            model=Gtk.StringList.new([lbl for _k, lbl in DITHER_MODES]),
        )
        self.combo_dither.set_selected(0)
        self.combo_dither.connect("notify::selected", lambda *_a: self._reapply_import())
        self.grp_import.add(self.combo_dither)

        self.combo_fit = Adw.ComboRow(
            title="Scaling",
            model=Gtk.StringList.new([lbl for _k, lbl in FIT_MODES]),
        )
        self.combo_fit.set_selected(0)
        self.combo_fit.connect("notify::selected", lambda *_a: self._reapply_import())
        self.grp_import.add(self.combo_fit)

        self.spin_thresh = Adw.SpinRow.new_with_range(16, 240, 8)
        self.spin_thresh.set_title("Threshold")
        self.spin_thresh.set_value(128)
        self.spin_thresh.connect("notify::value", lambda *_a: self._reapply_import())
        self.grp_import.add(self.spin_thresh)

        self.sw_inv_imp = Adw.SwitchRow(title="Invert Source", active=False)
        self.sw_inv_imp.connect("notify::active", lambda *_a: self._reapply_import())
        self.grp_import.add(self.sw_inv_imp)
        page.add(self.grp_import)

        # ── 3. Format & Deploy (native Libadwaita rows) ──
        grp_deploy = Adw.PreferencesGroup(title="Format &amp; Deploy")

        self.splash_name_entry = Adw.EntryRow(title="Filename")
        self.splash_name_entry.set_text("custom.rle")
        grp_deploy.add(self.splash_name_entry)

        self.combo_fmt = Adw.ComboRow(
            title="Format",
            subtitle="Auto selects smallest encoding (.rle / .img / ANIM v1 .anm)",
            model=Gtk.StringList.new([lbl for _k, lbl in SPLASH_FORMATS]),
        )
        self.combo_fmt.set_selected(0)
        self.combo_fmt.connect("notify::selected", self._on_format_changed)
        grp_deploy.add(self.combo_fmt)

        self.spin_frame_ms = Adw.SpinRow.new_with_range(30, 1000, 10)
        self.spin_frame_ms.set_title("Frame Delay (ms)")
        self.spin_frame_ms.set_value(self._frame_ms)
        self.spin_frame_ms.set_visible(False)
        self.spin_frame_ms.connect("notify::value", self._on_anim_timing_changed)
        grp_deploy.add(self.spin_frame_ms)

        self.sw_anim_loop = Adw.SwitchRow(title="Loop Animation", active=True)
        self.sw_anim_loop.set_visible(False)
        self.sw_anim_loop.connect("notify::active", self._on_anim_timing_changed)
        grp_deploy.add(self.sw_anim_loop)

        deploy_row = Adw.ActionRow(title="Target Actions", subtitle="Save locally or stream directly to /user/splash/ over RigWire")
        deploy_btns = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        b_export = Gtk.Button(label="Export…", tooltip_text="Save .rle, .anm, .img, or .png to disk")
        b_export.connect("clicked", lambda _b: self._pick_export_splash())
        b_save_only = Gtk.Button(label="Save")
        b_save_only.connect("clicked", lambda _b: self._push_current_splash(activate=False))
        b_save_push = Gtk.Button(label="Push & Activate")
        b_save_push.add_css_class("suggested-action")
        b_save_push.connect("clicked", lambda _b: self._push_current_splash(activate=True))
        for w in (b_export, b_save_only, b_save_push):
            deploy_btns.append(w)
        deploy_row.add_suffix(deploy_btns)
        grp_deploy.add(deploy_row)
        page.add(grp_deploy)

        # ── 4. Boot Splash Behavior (/pref/display.cfg) ──
        grp_cfg = Adw.PreferencesGroup(title="Boot Behavior (/pref/display.cfg)")
        self.sw_splash_on = Adw.SwitchRow(title="Show Boot Splash", subtitle="Render active splash on power-on")
        self.sw_splash_on.connect("notify::active", self._on_display_cfg_changed)
        grp_cfg.add(self.sw_splash_on)

        self.combo_anim = Adw.ComboRow(title="Transition Animation", model=Gtk.StringList.new(list(SPLASH_ANIM_NAMES)))
        self.combo_anim.set_selected(1)
        self.combo_anim.connect("notify::selected", self._on_display_cfg_changed)
        grp_cfg.add(self.combo_anim)

        self.combo_dur = Adw.ComboRow(title="Hold Duration", model=Gtk.StringList.new(list(SPLASH_DUR_NAMES)))
        self.combo_dur.set_selected(2)
        self.combo_dur.connect("notify::selected", self._on_display_cfg_changed)
        grp_cfg.add(self.combo_dur)

        boot_row = Adw.ActionRow(title="Emulator Cold Boot", subtitle="Reboot farad-emu to verify live splash &amp; jingle")
        self.btn_test_boot = Gtk.Button(label="Test Boot", valign=Gtk.Align.CENTER)
        self.btn_test_boot.connect("clicked", lambda _b: self._test_boot_on_emu())
        boot_row.add_suffix(self.btn_test_boot)
        grp_cfg.add(boot_row)
        page.add(grp_cfg)

        # ── 5. On-Radio Splashes (/user/splash/) ──
        grp_list = Adw.PreferencesGroup(title="On-Radio Splashes (/user/splash/)")
        b_ref = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Refresh from radio")
        b_ref.add_css_class("flat")
        b_ref.connect("clicked", lambda _b: self.refresh_from_radio())
        grp_list.set_header_suffix(b_ref)
        self.radio_splash_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.radio_splash_list.add_css_class("boxed-list")
        grp_list.add(self.radio_splash_list)
        page.add(grp_list)

        return page

    # ------------------------------------------------------ Tab 2: Jingles & Rogers
    def _build_tab_audio(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk
        from ...ui.widgets.util import wrap_actions

        page = Adw.PreferencesPage()

        # Mode Switcher + Piano-Roll Card
        grp_comp = Adw.PreferencesGroup(
            title="KT v1 Melody Composer",
            description="Compose, audition through PC speakers, and deploy boot jingles or TX roger beeps over RigWire",
        )
        mode_seg = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        mode_seg.add_css_class("linked")
        self.btn_mode_jingle = Gtk.ToggleButton(label="Boot Jingles", active=True)
        self.btn_mode_roger = Gtk.ToggleButton(label="Roger Beeps", group=self.btn_mode_jingle)
        self.btn_mode_jingle.connect("toggled", lambda b: self._set_audio_kind("jingle") if b.get_active() else None)
        self.btn_mode_roger.connect("toggled", lambda b: self._set_audio_kind("roger") if b.get_active() else None)
        mode_seg.append(self.btn_mode_jingle)
        mode_seg.append(self.btn_mode_roger)
        grp_comp.set_header_suffix(mode_seg)

        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        card.add_css_class("card")
        card.add_css_class("device-hero")

        # Visual Piano-Roll Strip
        self.melody_canvas = Gtk.DrawingArea(content_height=84, hexpand=True)
        self.melody_canvas.add_css_class("console-frame")
        self.melody_canvas.set_draw_func(self._draw_melody_roll)
        card.append(self.melody_canvas)

        # Quick Preset Chips (responsive wrap)
        self.audio_preset_box = wrap_actions(align=0.0)
        card.append(self.audio_preset_box)

        # Quick Pitch Tap Bar (responsive wrap)
        tap_row = wrap_actions(align=0.0)
        tap_lbl = Gtk.Label(label="Add:", xalign=0)
        tap_lbl.add_css_class("caption")
        tap_lbl.add_css_class("dim-label")
        tap_row.append(tap_lbl)
        for name, hz in (("Rest", 0), ("C5", 523), ("E5", 659), ("G5", 784), ("A5", 880), ("C6", 1046), ("E6", 1318), ("2475", 2475)):
            nb = Gtk.Button(label=name)
            nb.add_css_class("quick-chip")
            nb.connect("clicked", lambda _b, f=hz: self._append_note(f, 80 if f else 30))
            tap_row.append(nb)
        b_clr_notes = Gtk.Button(icon_name="edit-clear-symbolic", tooltip_text="Clear notes")
        b_clr_notes.add_css_class("flat")
        b_clr_notes.connect("clicked", lambda _b: self._clear_notes())
        tap_row.append(b_clr_notes)
        card.append(tap_row)

        # Audition + Save Bar (responsive wrap)
        act_row = wrap_actions(align=0.0)
        b_play = Gtk.Button(label="▶ Audition")
        b_play.connect("clicked", lambda _b: self._audition_notes(self._notes))
        self.ton_file_entry = Gtk.Entry(placeholder_text="custom.ton", text="custom.ton")
        self.ton_file_entry.set_width_chars(12)
        self.ton_name_entry = Gtk.Entry(placeholder_text="Display name", text="Custom")
        self.ton_name_entry.set_width_chars(10)
        b_push_ton = Gtk.Button(label="Push & Set Active")
        b_push_ton.add_css_class("suggested-action")
        b_push_ton.connect("clicked", lambda _b: self._push_current_ton(activate=True))
        for w in (b_play, self.ton_file_entry, self.ton_name_entry, b_push_ton):
            act_row.append(w)
        card.append(act_row)
        grp_comp.add(card)

        # Editable Note List
        self.notes_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.notes_list.add_css_class("boxed-list")
        grp_comp.add(self.notes_list)
        page.add(grp_comp)

        # Audio Enable Switches (/pref/audio.cfg)
        grp_acfg = Adw.PreferencesGroup(title="Boot &amp; TX Audio Settings (/pref/audio.cfg)")
        self.sw_jingle_on = Adw.SwitchRow(title="Boot Jingle Enabled", subtitle="Play active /user/jingles/*.ton on power-on")
        self.sw_jingle_on.connect("notify::active", self._on_audio_cfg_changed)
        grp_acfg.add(self.sw_jingle_on)

        self.sw_roger_on = Adw.SwitchRow(title="TX Roger Beep Enabled", subtitle="Transmit active /user/rogers/*.ton on PTT release")
        self.sw_roger_on.connect("notify::active", self._on_audio_cfg_changed)
        grp_acfg.add(self.sw_roger_on)
        page.add(grp_acfg)

        # On-Radio Audio Files List
        self.grp_radio_audio = Adw.PreferencesGroup(title="On-Radio Boot Jingles (/user/jingles/)")
        self.radio_audio_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.radio_audio_list.add_css_class("boxed-list")
        self.grp_radio_audio.add(self.radio_audio_list)
        page.add(self.grp_radio_audio)

        self._rebuild_audio_presets()
        return page

    # --------------------------------------------------------- Tab 3: Provision
    def _build_tab_provision(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk
        page = Adw.PreferencesPage()

        grp_prov = Adw.PreferencesGroup(
            title="RigWire Media Provisioning",
            description="Deploy curated boot splashes, boot jingles &amp; roger tones directly onto KernFS over RigWire",
        )
        self.prov_status_row = Adw.ActionRow(
            title="Radio Media Storage",
            subtitle="Connect a Farad radio or farad-emu to inspect &amp; provision KernFS media",
        )
        grp_prov.add(self.prov_status_row)

        self.sw_prov_splash = Adw.SwitchRow(
            title=f"Boot Splashes Pack ({len(BUILTIN_SPLASH_PRESETS)} files)",
            subtitle="Quansheng, Mini-Kong, Farad Microkernel &amp; QRV banners → /user/splash/",
            active=True,
        )
        self.sw_prov_jingle = Adw.SwitchRow(
            title=f"Boot Jingles Pack ({len(BUILTIN_JINGLE_PRESETS)} files)",
            subtitle="Chime, Nokia, Chirp, GameBoy, Starlight &amp; Cyber → /user/jingles/",
            active=True,
        )
        self.sw_prov_roger = Adw.SwitchRow(
            title=f"Roger Beeps Pack ({len(BUILTIN_ROGER_PRESETS)} files)",
            subtitle="Classic, Tiny, NASA Quindar, Apollo, Morse K, Chirper &amp; Up-Step → /user/rogers/",
            active=True,
        )
        self.sw_prov_defaults = Adw.SwitchRow(
            title="Activate Defaults in /pref/*.cfg",
            subtitle="Enable boot splash, boot jingle &amp; roger beep in display.cfg and audio.cfg",
            active=True,
        )
        for sw in (self.sw_prov_splash, self.sw_prov_jingle, self.sw_prov_roger, self.sw_prov_defaults):
            grp_prov.add(sw)

        act_row = Adw.ActionRow(title="Deploy Selected Packs", subtitle="Streams directly over RigWire KernFS with CRC verification")
        self.btn_provision = Gtk.Button(label="Provision via RigWire", valign=Gtk.Align.CENTER)
        self.btn_provision.add_css_class("suggested-action")
        self.btn_provision.add_css_class("pill")
        self.btn_provision.connect(
            "clicked",
            lambda _b: self.provision_selected(
                splashes=bool(self.sw_prov_splash.get_active()),
                jingles=bool(self.sw_prov_jingle.get_active()),
                rogers=bool(self.sw_prov_roger.get_active()),
                set_defaults=bool(self.sw_prov_defaults.get_active()),
            ),
        )
        act_row.add_suffix(self.btn_provision)
        grp_prov.add(act_row)
        page.add(grp_prov)

        return page

    # ---------------------------------------------------- Splash Canvas & Animation Logic
    def _set_raw(self, raw: bytearray) -> None:
        self._frames[self._frame_idx] = bytearray(raw[:SPLASH_RAW_LEN])
        self._update_splash_stats()
        self.canvas.queue_draw()

    def _set_frames(
        self,
        frames: list[bytearray],
        *,
        frame_ms: int = 80,
        loop: bool = True,
        reset_undo: bool = True,
    ) -> None:
        self._stop_preview()
        self._frames = [bytearray(f[:SPLASH_RAW_LEN]) for f in (frames or [bytearray(SPLASH_RAW_LEN)])][:ANIM_MAX_FRAMES]
        self._frame_idx = 0
        self._frame_ms = max(30, min(1000, int(frame_ms)))
        self._anim_loop = bool(loop)
        if reset_undo:
            self._undo.clear()
            self._redo.clear()
        self._syncing = True
        try:
            self.spin_frame_ms.set_value(self._frame_ms)
            self.sw_anim_loop.set_active(self._anim_loop)
        finally:
            self._syncing = False
        self._update_splash_stats()
        self.canvas.queue_draw()

    def _push_undo(self) -> None:
        self._undo.append(bytearray(self._raw))
        if len(self._undo) > 32:
            self._undo.pop(0)
        self._redo.clear()

    def _splash_undo(self) -> None:
        if not self._undo:
            return
        self._redo.append(bytearray(self._raw))
        self._set_raw(self._undo.pop())

    def _splash_redo(self) -> None:
        if not self._redo:
            return
        self._undo.append(bytearray(self._raw))
        self._set_raw(self._redo.pop())

    def _splash_invert(self) -> None:
        self._push_undo()
        self._set_raw(invert_raw(self._raw))

    def _splash_flip_h(self) -> None:
        self._push_undo()
        self._set_raw(flip_h_raw(self._raw))

    def _splash_flip_v(self) -> None:
        self._push_undo()
        self._set_raw(flip_v_raw(self._raw))

    def _splash_clear(self) -> None:
        self._push_undo()
        self._set_raw(bytearray(SPLASH_RAW_LEN))

    def _load_splash_preset(self, fname: str, rle: bytes) -> None:
        self._import_path = None
        self.grp_import.set_visible(False)
        self.splash_name_entry.set_text(fname)
        self._set_frames([packbits_decompress(rle)], frame_ms=80, loop=True)

    def _step_frame(self, delta: int) -> None:
        self._stop_preview()
        if len(self._frames) <= 1:
            return
        self._frame_idx = (self._frame_idx + delta) % len(self._frames)
        self._undo.clear()
        self._redo.clear()
        self._update_splash_stats()
        self.canvas.queue_draw()

    def _add_frame(self, *, duplicate: bool) -> None:
        self._stop_preview()
        if len(self._frames) >= ANIM_MAX_FRAMES:
            self._ctx.toast(f"Maximum {ANIM_MAX_FRAMES} frames per ANIM v1 file")
            return
        new_buf = bytearray(self._raw) if duplicate else bytearray(SPLASH_RAW_LEN)
        self._frames.insert(self._frame_idx + 1, new_buf)
        self._frame_idx += 1
        self._undo.clear()
        self._redo.clear()
        self._update_splash_stats()
        self.canvas.queue_draw()

    def _delete_frame(self) -> None:
        self._stop_preview()
        if len(self._frames) <= 1:
            self._splash_clear()
            return
        self._frames.pop(self._frame_idx)
        self._frame_idx = min(self._frame_idx, len(self._frames) - 1)
        self._undo.clear()
        self._redo.clear()
        self._update_splash_stats()
        self.canvas.queue_draw()

    def _on_format_changed(self, *_a: Any) -> None:
        idx = int(self.combo_fmt.get_selected())
        self._splash_fmt = SPLASH_FORMATS[idx][0] if 0 <= idx < len(SPLASH_FORMATS) else "auto"
        self._update_splash_stats()

    def _on_anim_timing_changed(self, *_a: Any) -> None:
        if self._syncing:
            return
        self._frame_ms = max(30, min(1000, int(self.spin_frame_ms.get_value())))
        self._anim_loop = bool(self.sw_anim_loop.get_active())
        self._update_splash_stats()

    def _stop_preview(self) -> None:
        if self._preview_timer:
            try:
                self._GLib.source_remove(self._preview_timer)
            except Exception:
                pass
            self._preview_timer = 0
        self._preview_buf = None
        if hasattr(self, "btn_preview") and self.btn_preview.get_active():
            self._syncing = True
            try:
                self.btn_preview.set_active(False)
                self.btn_preview.set_icon_name("media-playback-start-symbolic")
            finally:
                self._syncing = False
        if hasattr(self, "canvas"):
            self.canvas.queue_draw()

    def _on_preview_toggled(self, btn: Any) -> None:
        if self._syncing:
            return
        if not btn.get_active():
            self._stop_preview()
            return
        btn.set_icon_name("media-playback-pause-symbolic")
        self._preview_step = 0
        if len(self._frames) > 1:
            interval = max(30, self._frame_ms)
        else:
            interval = 55

        def _tick() -> bool:
            if not self.btn_preview.get_active():
                self._preview_timer = 0
                self._preview_buf = None
                return False
            if len(self._frames) > 1:
                self._frame_idx = self._preview_step % len(self._frames)
                self._preview_buf = None
                self._preview_step += 1
                self.lbl_frame_pos.set_label(f"{self._frame_idx + 1} / {len(self._frames)}")
                self.canvas.queue_draw()
                if not self._anim_loop and self._preview_step >= len(self._frames):
                    self._stop_preview()
                    return False
                return True
            anim_id = int(self.combo_anim.get_selected())
            self._preview_buf = apply_boot_transition(self._raw, anim_id, self._preview_step, 16)
            self.canvas.queue_draw()
            self._preview_step += 1
            if self._preview_step > 22:
                self._preview_step = 0
            return True

        _tick()
        self._preview_timer = self._GLib.timeout_add(interval, _tick)

    def _on_tool_toggled(self, btn: Any, tid: str) -> None:
        if btn.get_active():
            self._tool = tid
            for k, b in self._tool_btns.items():
                if k != tid and b.get_active():
                    b.set_active(False)
        elif self._tool == tid:
            btn.set_active(True)

    def _toggle_pixel_aspect(self) -> None:
        self._px_aspect = 1.0 if self._px_aspect > 1.1 else 1.35
        self.canvas_frame.set_ratio(float(SPLASH_W) / (float(SPLASH_H) * self._px_aspect))
        self.canvas.queue_draw()
        self._ctx.toast("ST7565 1.35× LCD aspect" if self._px_aspect > 1.1 else "1:1 square pixel aspect")

    def _canvas_metrics(self, w: float, h: float) -> tuple[float, float, float, float, float, float]:
        pad = max(6.0, min(w, h) * 0.045)
        avail_w = max(16.0, w - pad * 2.0)
        avail_h = max(16.0, h - pad * 2.0)
        px_w = min(avail_w / float(SPLASH_W), avail_h / (float(SPLASH_H) * self._px_aspect))
        px_h = px_w * self._px_aspect
        mat_w = SPLASH_W * px_w
        mat_h = SPLASH_H * px_h
        return (w - mat_w) * 0.5, (h - mat_h) * 0.5, mat_w, mat_h, px_w, px_h

    def _xy_to_px(self, x: float, y: float) -> tuple[int, int]:
        w = max(1.0, float(self.canvas.get_width()))
        h = max(1.0, float(self.canvas.get_height()))
        mx, my, mw, mh, _pw, _ph = self._canvas_metrics(w, h)
        px = max(0, min(SPLASH_W - 1, int((x - mx) * SPLASH_W / max(1.0, mw))))
        py = max(0, min(SPLASH_H - 1, int((y - my) * SPLASH_H / max(1.0, mh))))
        return px, py

    def _canvas_down(self, x: float, y: float, ink: bool) -> None:
        px, py = self._xy_to_px(x, y)
        self._push_undo()
        self._drag_origin = (px, py)
        self._drag_cur = (px, py)
        self._drag_ink = ink
        self._last_pt = (px, py)
        if self._tool == "fill":
            flood_fill(self._raw, px, py, ink)
            self._update_splash_stats()
            self.canvas.queue_draw()
        elif self._tool in ("pencil", "brush"):
            b = 2 if self._tool == "brush" else 1
            draw_line(self._raw, px, py, px, py, ink, brush=b)
            self._update_splash_stats()
            self.canvas.queue_draw()

    def _canvas_move(self, dx: float, dy: float) -> None:
        if self._drag_origin is None:
            return
        w = max(1.0, float(self.canvas.get_width()))
        h = max(1.0, float(self.canvas.get_height()))
        _mx, _my, mw, mh, _pw, _ph = self._canvas_metrics(w, h)
        ox, oy = self._drag_origin
        px = max(0, min(SPLASH_W - 1, int(round(ox + dx * SPLASH_W / max(1.0, mw)))))
        py = max(0, min(SPLASH_H - 1, int(round(oy + dy * SPLASH_H / max(1.0, mh)))))
        self._drag_cur = (px, py)
        if self._tool in ("pencil", "brush") and self._last_pt is not None:
            b = 2 if self._tool == "brush" else 1
            draw_line(self._raw, self._last_pt[0], self._last_pt[1], px, py, self._drag_ink, brush=b)
            self._last_pt = (px, py)
            self._update_splash_stats()
        self.canvas.queue_draw()

    def _canvas_up(self, dx: float, dy: float) -> None:
        if self._drag_origin is not None and self._drag_cur is not None:
            x0, y0 = self._drag_origin
            x1, y1 = self._drag_cur
            if self._tool == "line":
                draw_line(self._raw, x0, y0, x1, y1, self._drag_ink, brush=1)
            elif self._tool == "rect":
                draw_rect(self._raw, x0, y0, x1, y1, self._drag_ink, filled=False)
        self._drag_origin = None
        self._drag_cur = None
        self._last_pt = None
        self._update_splash_stats()
        self.canvas.queue_draw()

    def _draw_splash_canvas(self, _area: Any, cr: Any, w: int, h: int) -> None:
        # Classic ST7565 backlit glass background
        cr.set_source_rgb(0.76, 0.83, 0.72)
        cr.rectangle(0, 0, w, h)
        cr.fill()

        mx, my, mw, mh, sx, sy = self._canvas_metrics(float(w), float(h))

        # Subtle hairline frame around active 128x64 dot matrix
        cr.set_source_rgba(0.06, 0.11, 0.08, 0.20)
        cr.set_line_width(1.0)
        cr.rectangle(mx - 0.5, my - 0.5, mw + 1.0, mh + 1.0)
        cr.stroke()

        # Preview buffer for live animation / boot transition / line-rect rubber-band
        buf = self._preview_buf if self._preview_buf is not None else self._raw
        if self._preview_buf is None and self._drag_origin is not None and self._drag_cur is not None and self._tool in ("line", "rect"):
            buf = bytearray(self._raw)
            x0, y0 = self._drag_origin
            x1, y1 = self._drag_cur
            if self._tool == "line":
                draw_line(buf, x0, y0, x1, y1, self._drag_ink)
            else:
                draw_rect(buf, x0, y0, x1, y1, self._drag_ink)

        gap_x = min(0.45, sx * 0.12)
        gap_y = min(0.45, sy * 0.12)
        cr.set_source_rgb(0.08, 0.13, 0.10)
        for y in range(SPLASH_H):
            page_off = (y >> 3) * SPLASH_W
            bit = 1 << (y & 7)
            py = my + y * sy
            for x in range(SPLASH_W):
                if buf[page_off + x] & bit:
                    cr.rectangle(mx + x * sx, py, sx - gap_x, sy - gap_y)
        cr.fill()

        # Subtle 8x8 ST7565 page-block guide grid
        cr.set_source_rgba(0.05, 0.10, 0.08, 0.08)
        cr.set_line_width(0.5)
        for x in range(0, SPLASH_W + 1, 8):
            cr.move_to(mx + x * sx, my)
            cr.line_to(mx + x * sx, my + mh)
        for y in range(0, SPLASH_H + 1, 8):
            cr.move_to(mx, my + y * sy)
            cr.line_to(mx + mw, my + y * sy)
        cr.stroke()

    def _update_splash_stats(self) -> None:
        _blob, ext, summary = encode_splash_blob(
            self._frames, fmt=self._splash_fmt, frame_ms=self._frame_ms, loop=self._anim_loop
        )
        is_anim = len(self._frames) > 1 or self._splash_fmt == "anm"
        self.lbl_frame_pos.set_label(f"{self._frame_idx + 1} / {len(self._frames)}")
        self.btn_prev_frame.set_sensitive(len(self._frames) > 1)
        self.btn_next_frame.set_sensitive(len(self._frames) > 1)
        self.spin_frame_ms.set_visible(is_anim)
        self.sw_anim_loop.set_visible(is_anim)
        self.splash_size_label.set_label(summary)
        self.combo_fmt.set_subtitle(summary)
        cur_name = self.splash_name_entry.get_text().strip()
        if cur_name and not cur_name.lower().endswith(ext):
            stem = cur_name.rsplit(".", 1)[0]
            self.splash_name_entry.set_text(f"{stem}{ext}")

    def _pick_import_image(self) -> None:
        dlg = self._Gtk.FileDialog(title="Import Splash or Animation (PNG, JPG, WebP, GIF, .rle, .img, .anm)")
        win = self.widget.get_root()

        def _done(d: Any, res: Any) -> None:
            try:
                fpath = d.open_finish(res).get_path()
            except self._GLib.Error:
                return
            if not fpath:
                return
            p = Path(fpath)
            self._import_path = p
            stem = "".join(c for c in p.stem.lower() if c.isalnum() or c in "_-")[:12] or "custom"
            is_native = p.suffix.lower() in (".rle", ".img", ".anm")
            self.grp_import.set_visible(not is_native)
            self.splash_name_entry.set_text(f"{stem}{p.suffix.lower() if is_native else '.rle'}")
            self._reapply_import()

        dlg.open(win, None, _done)

    def _reapply_import(self) -> None:
        if self._import_path is None:
            return
        try:
            d_idx = int(self.combo_dither.get_selected())
            f_idx = int(self.combo_fit.get_selected())
            dither = DITHER_MODES[d_idx][0] if 0 <= d_idx < len(DITHER_MODES) else "bayer"
            fit = FIT_MODES[f_idx][0] if 0 <= f_idx < len(FIT_MODES) else "contain"
            info = import_media_frames(
                self._import_path,
                threshold=int(self.spin_thresh.get_value()),
                dither=dither,
                fit=fit,
                invert=bool(self.sw_inv_imp.get_active()),
            )
            self._set_frames(info["frames"], frame_ms=info["frame_ms"], loop=info["loop"])
        except Exception as exc:
            self._ctx.toast(f"Import failed: {exc}")

    def _pick_export_splash(self) -> None:
        blob, ext, summary = encode_splash_blob(
            self._frames, fmt=self._splash_fmt, frame_ms=self._frame_ms, loop=self._anim_loop
        )
        fname = self._sanitize_name(self.splash_name_entry.get_text(), ext)
        dlg = self._Gtk.FileDialog(title="Export Boot Splash / Animation (.rle, .anm, .img, .png)")
        dlg.set_initial_name(fname)
        win = self.widget.get_root()

        def _done(d: Any, res: Any) -> None:
            try:
                fpath = d.save_finish(res).get_path()
            except self._GLib.Error:
                return
            if not fpath:
                return
            dest = Path(fpath)
            try:
                if dest.suffix.lower() == ".png":
                    export_splash_png(self._raw, dest, scale=4)
                    self._ctx.toast(f"Exported PNG → {dest.name}")
                else:
                    dest.write_bytes(blob)
                    self._ctx.toast(f"Exported {dest.name} ({summary})")
            except Exception as exc:
                self._ctx.toast(f"Export failed: {exc}")

        dlg.save(win, None, _done)

    # ---------------------------------------------------- Audio Composer Logic
    def _set_audio_kind(self, kind: str) -> None:
        self._audio_kind = kind
        presets = BUILTIN_JINGLE_PRESETS if kind == "jingle" else BUILTIN_ROGER_PRESETS
        self._load_audio_preset(*presets[0])
        self._rebuild_audio_presets()
        self.grp_radio_audio.set_title(
            "On-Radio Boot Jingles (/user/jingles/)" if kind == "jingle" else "On-Radio Roger Beeps (/user/rogers/)"
        )
        self.refresh_from_radio()

    def _rebuild_audio_presets(self) -> None:
        Gtk = self._Gtk
        while (c := self.audio_preset_box.get_first_child()) is not None:
            self.audio_preset_box.remove(c)
        presets = BUILTIN_JINGLE_PRESETS if self._audio_kind == "jingle" else BUILTIN_ROGER_PRESETS
        for fname, label, notes in presets:
            b = Gtk.Button(label=label)
            b.add_css_class("quick-chip")
            b.connect("clicked", lambda _b, fn=fname, lb=label, ns=notes: (self._load_audio_preset(fn, lb, ns), self._audition_notes(ns)))
            self.audio_preset_box.append(b)

    def _load_audio_preset(self, fname: str, label: str, notes: tuple[tuple[int, int], ...] | list[tuple[int, int]]) -> None:
        self._notes = [(int(f), int(d)) for f, d in notes]
        self.ton_file_entry.set_text(fname)
        self.ton_name_entry.set_text(label)
        self._rebuild_note_rows()

    def _append_note(self, freq_hz: int, dur_ms: int) -> None:
        if len(self._notes) >= 32:
            self._ctx.toast("Maximum 32 notes per KT v1 melody")
            return
        self._notes.append((freq_hz, dur_ms))
        self._rebuild_note_rows()
        if freq_hz > 0:
            self._audition_notes([(freq_hz, dur_ms)])

    def _clear_notes(self) -> None:
        self._notes.clear()
        self._rebuild_note_rows()

    def _audition_notes(self, notes: list[tuple[int, int]] | tuple[tuple[int, int], ...]) -> None:
        if notes:
            self._ctx.play_notes(list(notes))

    def _draw_melody_roll(self, _area: Any, cr: Any, w: int, h: int) -> None:
        cr.set_source_rgb(0.06, 0.08, 0.11)
        cr.rectangle(0, 0, w, h)
        cr.fill()
        if not self._notes:
            return
        total_ms = max(1, sum(d for _, d in self._notes))
        pad = 8.0
        usable_w = max(10.0, w - 2 * pad)
        usable_h = max(10.0, h - 2 * pad)
        x = pad
        for freq, dur in self._notes:
            bw = max(4.0, (dur / total_ms) * usable_w - 2.0)
            if freq > 0:
                norm = max(0.0, min(1.0, (freq - 220.0) / 2200.0))
                bh = 10.0
                by = pad + (1.0 - norm) * (usable_h - bh)
                cr.set_source_rgb(0.22, 0.74, 0.97)
                cr.rectangle(x, by, bw, bh)
                cr.fill()
            else:
                cr.set_source_rgba(0.6, 0.65, 0.75, 0.25)
                cr.rectangle(x, h / 2.0 - 1.5, bw, 3.0)
                cr.fill()
            x += (dur / total_ms) * usable_w

    def _rebuild_note_rows(self) -> None:
        Adw, Gtk = self._Adw, self._Gtk
        while (c := self.notes_list.get_first_child()) is not None:
            self.notes_list.remove(c)
        self.melody_canvas.queue_draw()
        if not self._notes:
            self.notes_list.append(Adw.ActionRow(title="Empty Melody", subtitle="Tap a pitch chip or preset above to compose"))
            return
        freq_names = {hz: nm for nm, hz in NOTE_FREQS_HZ}
        for idx, (freq, dur) in enumerate(self._notes):
            tag = freq_names.get(freq, f"{freq} Hz") if freq > 0 else "Rest"
            row = Adw.ActionRow(title=f"#{idx + 1:02d}  {tag}", subtitle=f"{freq} Hz · {dur} ms")
            box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, valign=Gtk.Align.CENTER)
            sp_f = Gtk.SpinButton.new_with_range(0, 6000, 10)
            sp_f.set_value(freq)
            sp_f.set_width_chars(5)
            sp_f.set_tooltip_text("Frequency (Hz, 0 = rest)")
            sp_f.connect("value-changed", self._on_note_edit, idx, 0)
            sp_d = Gtk.SpinButton.new_with_range(10, 2000, 10)
            sp_d.set_value(dur)
            sp_d.set_width_chars(4)
            sp_d.set_tooltip_text("Duration (ms)")
            sp_d.connect("value-changed", self._on_note_edit, idx, 1)
            b_del = Gtk.Button(icon_name="window-close-symbolic", tooltip_text="Remove note")
            b_del.add_css_class("flat")
            b_del.connect("clicked", lambda _b, i=idx: self._remove_note(i))
            for w in (sp_f, sp_d, b_del):
                box.append(w)
            row.add_suffix(box)
            self.notes_list.append(row)

    def _on_note_edit(self, sp: Any, idx: int, field: int) -> None:
        if 0 <= idx < len(self._notes):
            f, d = self._notes[idx]
            val = int(sp.get_value())
            self._notes[idx] = (val, d) if field == 0 else (f, val)
            self.melody_canvas.queue_draw()

    def _remove_note(self, idx: int) -> None:
        if 0 <= idx < len(self._notes):
            self._notes.pop(idx)
            self._rebuild_note_rows()

    # ---------------------------------------------- RigWire KernFS Sync & Push
    def _sanitize_name(self, raw_name: str, ext: str) -> str:
        clean = "".join(c for c in raw_name.strip().lower() if c.isalnum() or c in "_-.")
        if not clean:
            clean = f"custom{ext}"
        if not clean.endswith(ext):
            clean = clean.rsplit(".", 1)[0] + ext
        return clean[:16]

    def _push_current_splash(self, *, activate: bool) -> None:
        if self._ctx.link.fs_backend is None:
            self._ctx.toast("Connect a radio or emulator first")
            return
        blob, ext, summary = encode_splash_blob(
            self._frames, fmt=self._splash_fmt, frame_ms=self._frame_ms, loop=self._anim_loop
        )
        fname = self._sanitize_name(self.splash_name_entry.get_text(), ext)
        self.splash_name_entry.set_text(fname)
        path = f"{SPLASH_DIR}/{fname}"
        try:
            self._ctx.mkdir_kernfs("/user")
            self._ctx.mkdir_kernfs(SPLASH_DIR)
            self._ctx.link.push_curated(path, blob, kind="splash", label=fname)
            if activate:
                self._activate_splash_path(path, silent=True)
                self._ctx.toast(f"Pushed & activated {path} ({summary})")
            else:
                self._ctx.toast(f"Saved {path} ({summary})")
            self.refresh_from_radio()
        except Exception as exc:
            self._ctx.toast(f"Splash push failed: {exc}")

    def _activate_splash_path(self, path: str, *, silent: bool = False) -> None:
        try:
            try:
                cur = self._ctx.read_kernfs(DISPLAY_CFG_PATH)
            except Exception:
                cur = None
            patched = patch_display_cfg(
                cur,
                boot_splash_mode=1,
                boot_splash_anim=int(self.combo_anim.get_selected()),
                boot_splash_duration=int(self.combo_dur.get_selected()),
                splash_path=path,
            )
            self._ctx.mkdir_kernfs("/pref")
            self._ctx.write_kernfs(DISPLAY_CFG_PATH, patched)
            self._active_splash_path = path
            if not silent:
                self._ctx.toast(f"Active boot splash → {path}")
                self.refresh_from_radio()
        except Exception as exc:
            self._ctx.toast(f"Failed updating display.cfg: {exc}")

    def _on_display_cfg_changed(self, *_a: Any) -> None:
        if self._syncing or self._ctx.link.fs_backend is None:
            return
        try:
            try:
                cur = self._ctx.read_kernfs(DISPLAY_CFG_PATH)
            except Exception:
                cur = None
            patched = patch_display_cfg(
                cur,
                boot_splash_mode=1 if self.sw_splash_on.get_active() else 0,
                boot_splash_anim=int(self.combo_anim.get_selected()),
                boot_splash_duration=int(self.combo_dur.get_selected()),
            )
            self._ctx.mkdir_kernfs("/pref")
            self._ctx.write_kernfs(DISPLAY_CFG_PATH, patched)
        except Exception as exc:
            self._ctx.toast(f"display.cfg update failed: {exc}")

    def _push_current_ton(self, *, activate: bool) -> None:
        if self._ctx.link.fs_backend is None:
            self._ctx.toast("Connect a radio or emulator first")
            return
        if not self._notes:
            self._ctx.toast("Add at least one note first")
            return
        fname = self._sanitize_name(self.ton_file_entry.get_text(), ".ton")
        self.ton_file_entry.set_text(fname)
        target_dir = JINGLE_DIR if self._audio_kind == "jingle" else ROGER_DIR
        path = f"{target_dir}/{fname}"
        blob = encode_kt_ton(self._notes, self.ton_name_entry.get_text().strip() or fname[:-4])
        try:
            self._ctx.mkdir_kernfs("/user")
            self._ctx.mkdir_kernfs(target_dir)
            self._ctx.link.push_curated(path, blob, kind=self._audio_kind, label=fname)
            if activate:
                self._activate_ton_path(path, self._audio_kind, silent=True)
                self._ctx.toast(f"Pushed & activated {path} ({len(blob)} B)")
            else:
                self._ctx.toast(f"Saved {path} ({len(blob)} B)")
            self.refresh_from_radio()
        except Exception as exc:
            self._ctx.toast(f"Melody push failed: {exc}")

    def _activate_ton_path(self, path: str, kind: str, *, silent: bool = False) -> None:
        try:
            try:
                cur = self._ctx.read_kernfs(AUDIO_CFG_PATH)
            except Exception:
                cur = None
            updates = (
                {"boot_jingle": 1, "jingle_path": path}
                if kind == "jingle"
                else {"roger_beep": 1, "roger_path": path}
            )
            patched = patch_audio_cfg(cur, **updates)
            self._ctx.mkdir_kernfs("/pref")
            self._ctx.write_kernfs(AUDIO_CFG_PATH, patched)
            if kind == "jingle":
                self._active_jingle_path = path
            else:
                self._active_roger_path = path
            if not silent:
                self._ctx.toast(f"Active {kind} → {path}")
                self.refresh_from_radio()
        except Exception as exc:
            self._ctx.toast(f"Failed updating audio.cfg: {exc}")

    def _on_audio_cfg_changed(self, *_a: Any) -> None:
        if self._syncing or self._ctx.link.fs_backend is None:
            return
        try:
            try:
                cur = self._ctx.read_kernfs(AUDIO_CFG_PATH)
            except Exception:
                cur = None
            patched = patch_audio_cfg(
                cur,
                boot_jingle=1 if self.sw_jingle_on.get_active() else 0,
                roger_beep=1 if self.sw_roger_on.get_active() else 0,
            )
            self._ctx.mkdir_kernfs("/pref")
            self._ctx.write_kernfs(AUDIO_CFG_PATH, patched)
        except Exception as exc:
            self._ctx.toast(f"audio.cfg update failed: {exc}")

    def provision_selected(self, *, splashes: bool, jingles: bool, rogers: bool, set_defaults: bool) -> None:
        be = self._ctx.link.fs_backend
        if be is None:
            self._ctx.toast("Connect a radio or emulator first")
            return
        self.btn_provision.set_sensitive(False)
        self.btn_provision.set_label("Provisioning…")

        def _worker() -> None:
            msg = ""
            try:
                counts = provision_media_pack(
                    be,
                    splashes=splashes,
                    jingles=jingles,
                    rogers=rogers,
                    set_defaults=set_defaults,
                )
                msg = (
                    f"Provisioned {counts['splashes']} splashes, {counts['jingles']} jingles, "
                    f"{counts['rogers']} rogers via RigWire"
                )
            except Exception as exc:
                msg = f"Provisioning failed: {exc}"

            def _done() -> bool:
                self.btn_provision.set_sensitive(True)
                self.btn_provision.set_label("Provision via RigWire")
                self._ctx.toast(msg)
                self.refresh_from_radio()
                return False

            self._GLib.idle_add(_done)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-provision-media").start()

    def refresh_from_radio(self) -> None:
        Adw, Gtk = self._Adw, self._Gtk
        be = self._ctx.link.fs_backend
        online = be is not None and self._ctx.link.connected
        self.btn_provision.set_sensitive(online)
        self.btn_test_boot.set_sensitive(bool(self._ctx.link.emu_ctl_port))

        if not online:
            self.prov_status_row.set_subtitle("Offline — draw splashes &amp; compose melodies locally, then connect to deploy")
            self._populate_empty_list(self.radio_splash_list, "Radio Offline", "Connect via USB or farad-emu to browse /user/splash/")
            self._populate_empty_list(self.radio_audio_list, "Radio Offline", "Connect via USB or farad-emu to browse audio files")
            return

        # Read /pref/display.cfg & /pref/audio.cfg
        try:
            dcfg = parse_display_cfg(self._ctx.read_kernfs(DISPLAY_CFG_PATH))
        except Exception:
            dcfg = parse_display_cfg(None)
        try:
            acfg = parse_audio_cfg(self._ctx.read_kernfs(AUDIO_CFG_PATH))
        except Exception:
            acfg = parse_audio_cfg(None)

        self._active_splash_path = dcfg["splash_path"]
        self._active_jingle_path = acfg["jingle_path"]
        self._active_roger_path = acfg["roger_path"]

        self._syncing = True
        try:
            self.sw_splash_on.set_active(bool(dcfg["boot_splash_mode"]))
            self.combo_anim.set_selected(min(len(SPLASH_ANIM_NAMES) - 1, int(dcfg["boot_splash_anim"])))
            self.combo_dur.set_selected(min(len(SPLASH_DUR_NAMES) - 1, int(dcfg["boot_splash_duration"])))
            self.sw_jingle_on.set_active(bool(acfg["boot_jingle"]))
            self.sw_roger_on.set_active(bool(acfg["roger_beep"]))
        finally:
            self._syncing = False

        # List /user/splash, /user/jingles, /user/rogers
        def _safe_ls(p: str) -> list[dict[str, Any]]:
            try:
                return [e for e in self._ctx.list_kernfs(p) if not e.get("is_dir")]
            except Exception:
                return []

        sp_files = _safe_ls(SPLASH_DIR)
        jg_files = _safe_ls(JINGLE_DIR)
        rg_files = _safe_ls(ROGER_DIR)
        self.prov_status_row.set_subtitle(
            f"{len(sp_files)} splashes · {len(jg_files)} jingles · {len(rg_files)} rogers on {self._ctx.link.volume_name}"
        )

        # Populate on-radio splash list
        while (c := self.radio_splash_list.get_first_child()) is not None:
            self.radio_splash_list.remove(c)
        if not sp_files:
            self._populate_empty_list(self.radio_splash_list, "No Splashes on Radio", "Push your drawing above or use the Provision tab")
        else:
            for e in sp_files:
                name = str(e.get("name", ""))
                full = f"{SPLASH_DIR}/{name}"
                active = full == self._active_splash_path
                row = Adw.ActionRow(title=name, subtitle=f"{e.get('size', 0)} B" + (" · Active" if active else ""))
                box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, valign=Gtk.Align.CENTER)
                b_ed = Gtk.Button(label="Edit")
                b_ed.connect("clicked", lambda _b, p=full, n=name: self._load_radio_splash(p, n))
                b_use = Gtk.Button(label="Active" if active else "Set Active", sensitive=not active)
                if not active:
                    b_use.add_css_class("suggested-action")
                b_use.connect("clicked", lambda _b, p=full: self._activate_splash_path(p))
                b_del = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text="Delete from radio")
                b_del.add_css_class("flat")
                b_del.connect("clicked", lambda _b, p=full: self._delete_radio_file(p))
                for w in (b_ed, b_use, b_del):
                    box.append(w)
                row.add_suffix(box)
                self.radio_splash_list.append(row)

        # Populate on-radio audio list
        target_dir = JINGLE_DIR if self._audio_kind == "jingle" else ROGER_DIR
        active_path = self._active_jingle_path if self._audio_kind == "jingle" else self._active_roger_path
        au_files = jg_files if self._audio_kind == "jingle" else rg_files
        while (c := self.radio_audio_list.get_first_child()) is not None:
            self.radio_audio_list.remove(c)
        if not au_files:
            self._populate_empty_list(self.radio_audio_list, f"No Files in {target_dir}", "Push a melody above or use the Provision tab")
        else:
            for e in au_files:
                name = str(e.get("name", ""))
                full = f"{target_dir}/{name}"
                active = full == active_path
                row = Adw.ActionRow(title=name, subtitle=f"{e.get('size', 0)} B" + (" · Active" if active else ""))
                box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, valign=Gtk.Align.CENTER)
                b_pl = Gtk.Button(icon_name="media-playback-start-symbolic", tooltip_text="Audition on PC speakers")
                b_pl.connect("clicked", lambda _b, p=full: self._play_radio_ton(p))
                b_ed = Gtk.Button(label="Edit")
                b_ed.connect("clicked", lambda _b, p=full, n=name: self._load_radio_ton(p, n))
                b_use = Gtk.Button(label="Active" if active else "Set Active", sensitive=not active)
                if not active:
                    b_use.add_css_class("suggested-action")
                b_use.connect("clicked", lambda _b, p=full, k=self._audio_kind: self._activate_ton_path(p, k))
                b_del = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text="Delete from radio")
                b_del.add_css_class("flat")
                b_del.connect("clicked", lambda _b, p=full: self._delete_radio_file(p))
                for w in (b_pl, b_ed, b_use, b_del):
                    box.append(w)
                row.add_suffix(box)
                self.radio_audio_list.append(row)

    def _populate_empty_list(self, lb: Any, title: str, subtitle: str) -> None:
        while (c := lb.get_first_child()) is not None:
            lb.remove(c)
        lb.append(self._Adw.ActionRow(title=title, subtitle=subtitle))

    def _load_radio_splash(self, path: str, fname: str) -> None:
        try:
            data = self._ctx.read_kernfs(path)
            info = decode_splash_blob(data)
            self._import_path = None
            self.grp_import.set_visible(False)
            self.splash_name_entry.set_text(fname)
            self._set_frames(info["frames"], frame_ms=info["frame_ms"], loop=info["loop"])
            extra = f" ({len(info['frames'])} frames)" if len(info["frames"]) > 1 else ""
            self._ctx.toast(f"Loaded {path}{extra}")
        except Exception as exc:
            self._ctx.toast(f"Read failed: {exc}")

    def _play_radio_ton(self, path: str) -> None:
        try:
            _nm, notes = decode_kt_ton(self._ctx.read_kernfs(path))
            self._audition_notes(notes)
        except Exception as exc:
            self._ctx.toast(f"Play failed: {exc}")

    def _load_radio_ton(self, path: str, fname: str) -> None:
        try:
            nm, notes = decode_kt_ton(self._ctx.read_kernfs(path))
            self._load_audio_preset(fname, nm or fname[:-4], notes)
            self._ctx.toast(f"Loaded {path} ({len(notes)} notes)")
        except Exception as exc:
            self._ctx.toast(f"Read failed: {exc}")

    def _test_boot_on_emu(self) -> None:
        if not self._ctx.link.emu_ctl_port:
            self._ctx.toast("Connect to farad-emu to preview a live cold boot")
            return
        res = self._ctx.link.emu_cold_boot()
        if res and res.get("ok"):
            self._ctx.toast("Cold-booting emulator — watch the Handset Stage for your boot splash!")
        else:
            self._ctx.toast("Emulator cold boot failed")

    def _delete_radio_file(self, path: str) -> None:
        try:
            self._ctx.delete_kernfs(path)
            self._ctx.toast(f"Deleted {path}")
            self.refresh_from_radio()
        except Exception as exc:
            self._ctx.toast(f"Delete failed: {exc}")
