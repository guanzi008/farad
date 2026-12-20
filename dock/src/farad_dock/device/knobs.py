"""Physical rotary knob models for Farad Dock:
  • `PowerPotentiometer`: Exact 9mm RV09 / RK097 / R097 A10K rotary potentiometer with
    integrated SPST power switch (used in Quansheng UV-K5 / UV-K1 / UV-K10 Pro):
      - Total mechanical rotation: 285° (~3/4 turn; datasheet range 280°–300°).
      - Integrated switch actuation angle: 45° (datasheet range 40°–50°), corresponding to
        ~3 knurl stripes moving RIGHT -> LEFT across the front face before snapping ON.
      - Remaining resistive track: 240° continuous logarithmic A-taper audio sweep (0..100%).
  • `RotaryEncoderKnob`: Stepped quadrature rotary encoder model ready for K10 Pro dual knobs
    and future Farad global gain / encoder volume dialog integration.
"""

from __future__ import annotations

import dataclasses


@dataclasses.dataclass(frozen=True)
class KnobEvent:
    """Result of a drag or scroll step on a rotary knob."""

    clicked_on: bool = False
    clicked_off: bool = False
    volume_changed: bool = False
    strained: bool = False
    encoder_delta: int = 0


class PowerPotentiometer:
    """
    9mm R097 / RV09 A10K power-switch + analog volume potentiometer model.

    Viewed from the front of the radio, turning the top knob clockwise (OFF -> ON -> louder)
    moves the front knurled stripes from **RIGHT to LEFT**:
      • `0° .. 45°` (3 knurl stripes @ 15°/stripe): spring-loaded switch actuation travel
        with tactile breakaway resistance before the SPST cam snaps ON at `45°`.
      • `45° .. 285°` (240° sweep, total 285° ≈ 3/4 turn): smooth continuous A-taper volume.
      • Turning back from LEFT to RIGHT below `45°` hits the switch cam stop before snapping OFF.
    """

    STRIPE_PITCH_DEG = 15.0  # 24 knurl ribs around 360° -> 45° switch travel = 3 stripes
    SWITCH_ANGLE_DEG = 45.0  # Initial switch actuation travel (3 stripes left of center)
    SWEEP_ANGLE_DEG = 270.0  # Continuous resistive track (total 315° = 90+90+90+45)
    TOTAL_ROTATION_DEG = SWITCH_ANGLE_DEG + SWEEP_ANGLE_DEG

    BREAKAWAY_ON_PX = 34.0   # ~3 stripes right-to-left drag before cam snaps ON
    BREAKAWAY_OFF_PX = 26.0  # Tactile stop resistance before cam snaps OFF
    SWEEP_PX = 185.0         # Full 240° volume track drag distance

    def __init__(self, *, powered: bool = True, volume: float = 0.35) -> None:
        self.powered: bool = bool(powered)
        self.volume: float = max(0.0, min(1.0, float(volume))) if self.powered else 0.0
        self.detent_strain: float = 0.0  # 0.0 .. 1.0 across the 45° switch actuation travel
        self.dragging: bool = False
        self._accum_px: float = 0.0

    @property
    def volume_pct(self) -> int:
        return int(round(self.volume * 100.0)) if self.powered else 0

    @property
    def audio_gain(self) -> float:
        """Logarithmic analog potentiometer taper (Type A10K) for natural audio gain."""
        if not self.powered or self.volume <= 0.001:
            return 0.0
        return max(0.0, min(1.0, self.volume**1.65))

    @property
    def angle_deg(self) -> float:
        """
        Absolute clockwise rotation angle in degrees (`0.0°` = OFF stop, `45.0°` = ON click,
        `285.0°` = max volume). Increasing angle moves front knurl stripes RIGHT -> LEFT.
        """
        if not self.powered:
            # Visibly rotates ~3 stripes (0° -> 42°) right-to-left before snapping at 45°
            return self.detent_strain * (self.SWITCH_ANGLE_DEG - 3.0)
        base = self.SWITCH_ANGLE_DEG + self.volume * self.SWEEP_ANGLE_DEG
        if self.volume <= 0.001 and self.detent_strain > 0.0:
            # Pulling back into the switch cam before clicking OFF
            return max(4.0, base - self.detent_strain * (self.SWITCH_ANGLE_DEG * 0.72))
        return base

    @property
    def stripe_phase(self) -> float:
        """Number of 15° knurl stripes traveled from RIGHT -> LEFT since the OFF stop."""
        return self.angle_deg / self.STRIPE_PITCH_DEG

    def sync_external(self, *, powered: bool, volume_pct: int | None = None) -> None:
        """Synchronize model from live emulator/device state when not actively dragging."""
        if self.dragging:
            return
        self.powered = bool(powered)
        self.detent_strain = 0.0
        if not self.powered:
            self.volume = 0.0
        elif volume_pct is not None:
            self.volume = max(0.0, min(1.0, float(volume_pct) / 100.0))

    def begin_drag(self) -> None:
        self.dragging = True
        self._accum_px = 0.0
        self.detent_strain = 0.0

    def end_drag(self) -> bool:
        """Release drag: any un-snapped spring strain rebounds cleanly to its rest detent."""
        had_strain = self.detent_strain > 0.0
        self.dragging = False
        self._accum_px = 0.0
        self.detent_strain = 0.0
        return had_strain

    def drag_delta(self, delta_cw_px: float) -> KnobEvent:
        """
        Apply a clockwise rotation drag increment in logical pixels
        (positive = front face moving RIGHT -> LEFT = ON / louder;
         negative = front face moving LEFT -> RIGHT = quieter / OFF).
        """
        if abs(delta_cw_px) < 1e-4:
            return KnobEvent()

        if not self.powered:
            if delta_cw_px > 0.0:
                self._accum_px = max(0.0, self._accum_px + delta_cw_px)
                if self._accum_px >= self.BREAKAWAY_ON_PX:
                    overshoot = self._accum_px - self.BREAKAWAY_ON_PX
                    self.powered = True
                    self.detent_strain = 0.0
                    self._accum_px = 0.0
                    self.volume = max(0.06, min(1.0, 0.06 + overshoot / self.SWEEP_PX))
                    return KnobEvent(clicked_on=True, volume_changed=True)
                self.detent_strain = min(1.0, self._accum_px / self.BREAKAWAY_ON_PX)
                return KnobEvent(strained=True)
            else:
                if self._accum_px > 0.0:
                    self._accum_px = max(0.0, self._accum_px + delta_cw_px)
                    self.detent_strain = min(1.0, self._accum_px / self.BREAKAWAY_ON_PX)
                    return KnobEvent(strained=True)
                return KnobEvent()

        # Powered ON: smooth 240° continuous potentiometer sweep with mechanical OFF cam stop
        prev_vol = self.volume
        if self.volume <= 0.0001 and delta_cw_px < 0.0:
            self._accum_px += -delta_cw_px
            if self._accum_px >= self.BREAKAWAY_OFF_PX:
                self.powered = False
                self.volume = 0.0
                self.detent_strain = 0.0
                self._accum_px = 0.0
                return KnobEvent(clicked_off=True, volume_changed=True)
            self.detent_strain = min(1.0, self._accum_px / self.BREAKAWAY_OFF_PX)
            return KnobEvent(strained=True)

        if self._accum_px > 0.0 and delta_cw_px > 0.0:
            self._accum_px = max(0.0, self._accum_px - delta_cw_px)
            self.detent_strain = min(1.0, self._accum_px / self.BREAKAWAY_OFF_PX)
            return KnobEvent(strained=True)

        raw_vol = self.volume + (delta_cw_px / self.SWEEP_PX)
        if raw_vol < 0.0:
            self.volume = 0.0
            self._accum_px = min(self.BREAKAWAY_OFF_PX, -raw_vol * self.SWEEP_PX * 0.45)
            self.detent_strain = min(1.0, self._accum_px / self.BREAKAWAY_OFF_PX)
            return KnobEvent(volume_changed=(prev_vol != 0.0), strained=True)

        self.volume = min(1.0, raw_vol)
        self._accum_px = 0.0
        self.detent_strain = 0.0
        return KnobEvent(volume_changed=(abs(self.volume - prev_vol) >= 0.002))

    def scroll_step(self, steps_cw: float) -> KnobEvent:
        """Discrete wheel rotation (+1 = clockwise / right-to-left / ON / louder)."""
        if not self.powered:
            if steps_cw > 0:
                self._accum_px += steps_cw * (self.BREAKAWAY_ON_PX * 0.36)
                if self._accum_px >= self.BREAKAWAY_ON_PX:
                    self.powered = True
                    self.volume = 0.10
                    self.detent_strain = 0.0
                    self._accum_px = 0.0
                    return KnobEvent(clicked_on=True, volume_changed=True)
                self.detent_strain = min(1.0, self._accum_px / self.BREAKAWAY_ON_PX)
                return KnobEvent(strained=True)
            self._accum_px = 0.0
            self.detent_strain = 0.0
            return KnobEvent()

        if steps_cw < 0 and self.volume <= 0.001:
            self._accum_px += (-steps_cw) * (self.BREAKAWAY_OFF_PX * 0.40)
            if self._accum_px >= self.BREAKAWAY_OFF_PX:
                self.powered = False
                self.volume = 0.0
                self.detent_strain = 0.0
                self._accum_px = 0.0
                return KnobEvent(clicked_off=True, volume_changed=True)
            self.detent_strain = min(1.0, self._accum_px / self.BREAKAWAY_OFF_PX)
            return KnobEvent(strained=True)

        self._accum_px = 0.0
        self.detent_strain = 0.0
        prev_vol = self.volume
        self.volume = max(0.0, min(1.0, self.volume + steps_cw * 0.05))
        return KnobEvent(volume_changed=(abs(self.volume - prev_vol) >= 0.002))


class RotaryEncoderKnob:
    """
    Stepped mechanical rotary encoder model (detent clicks -> signed integer delta).
    Structured for future Farad global-gain / volume-dialog encoder & K10 Pro secondary knob.
    """

    STEP_PX = 14.0

    def __init__(self, *, mode: str = "tune") -> None:
        self.mode: str = mode  # "tune" | "volume_dialog"
        self.angle_deg: float = 0.0
        self._accum_px: float = 0.0

    def drag_delta(self, delta_cw_px: float) -> KnobEvent:
        self._accum_px += delta_cw_px
        steps = int(self._accum_px / self.STEP_PX)
        if steps == 0:
            return KnobEvent()
        self._accum_px -= steps * self.STEP_PX
        self.angle_deg = (self.angle_deg + steps * 18.0) % 360.0
        return KnobEvent(encoder_delta=steps)
