//! Package manifest identifiers: built-in icon glyphs and declared-action scopes.
//!
//! A package names these in its `krx.toml`; `./kern abi` mirrors them into
//! `sdk/c/krx_ops.h` as `KRX_ICON_*` and `KRX_SCOPE_*`.

/// Declares `u8` identifiers plus their names for host-side generators.
macro_rules! ids {
    ( $( $(#[$doc:meta])* $name:ident = $val:literal ),* $(,)? ) => {
        $( $(#[$doc])* pub const $name: u8 = $val; )*

        /// `(name, value)` of every identifier in this namespace.
        #[cfg(feature = "describe")]
        pub const NAMES: &[(&str, u8)] = &[ $( (stringify!($name), $val) ),* ];
    };
}

/// Built-in monochrome glyphs addressable by `icon_id`.
pub mod icon {
    ids! {
        ANTENNA = 0,
        LOCK = 1,
        UNLOCK = 2,
        SPEAKER = 3,
        SHIELD = 4,
        KEYPAD = 5,
        FLASHLIGHT = 6,
        MESH = 7,
        FUNCTION = 8,
        PLUG = 9,
        SERIAL_ACTIVE = 10,
        BOLT = 11,
        BROADCAST = 12,
        STORAGE = 13,
        SCAN = 14,
        BEACON = 15,
        MONITOR = 16,
        CONVERTER = 17,
        ROGER = 18,
        BEEP = 19,
        NO_LISTEN = 20,
        MOON = 21,
        FOLDER = 22,
        CH = 23,
        VFO = 24,
        APP_RADIO = 25,
        APP_SETTINGS = 26,
        APP_EXPLORER = 27,
        APP_TORCH = 28,
        APP_DIAG = 29,
        APP_ABOUT = 30,
        CHECKBOX_OFF = 31,
        CHECKBOX_ON = 32,
        RADIO_OFF = 33,
        RADIO_ON = 34,
        ARROW_RIGHT = 35,
        ARROW_LEFT = 36,
        SELECT_ARROWS = 37,
        GEAR = 38,
        FILE_DOC = 39,
        FILE_FOLDER = 40,
        DISPLAY = 41,
        BUTTONS = 42,
        AUDIO = 43,
        BATTERY = 44,
        DEVICE = 45,
        APPS = 46,
        SECURITY = 47,
        SYSTEM = 48,
        UPLOAD = 49,
        HOME = 50,
        SLEEP = 51,
        BEACON_TOWER = 52,
        FILE_BIN = 53,
        FILE_CONTACTS = 54,
        FILE_BANDPLAN = 55,
        FILE_FM = 56,
        FILE_IMAGE = 57,
        FILE_ZONES = 58,
        FILE_HITS = 59,
        FILE_TONES = 60,
        FILE_CALIB = 61,
        VOLUME_MUTE = 62,
        VOLUME_LOW = 63,
        VOLUME_HIGH = 64,
        LEVELS = 65,
        SIGNAL = 66,
        MIC = 67,
        HEADPHONES = 68,
        MESSAGE = 69,
        CHAT = 70,
        BULLETIN = 71,
        CELL_BROADCAST = 72,
        TOWER = 73,
        GPS = 74,
        SATELLITE = 75,
        BLUETOOTH = 76,
        CLOCK = 77,
        BELL = 78,
        STAR = 79,
        KEY = 80,
        TRASH = 81,
        SEARCH = 82,
        EDIT = 83,
        DOWNLOAD = 84,
        SYNC = 85,
        POWER = 86,
        CHECK = 87,
        CROSS = 88,
        WARNING = 89,
        PLAY = 90,
        PAUSE = 91,
        STOP = 92,
        RECORD = 93,
        BRIGHTNESS = 94,
        CONTRAST = 95,
        FONT = 96,
        FILE_LOG = 97,
        FILE_KEY = 98,
        FILE_FONT = 99,
        FILE_SCRIPT = 100,
        FILE_UNKNOWN = 101,
        FILE_MSG = 102,
        FILE_CFG = 103,
        FILE_FW = 104,
        FILE_AUDIO = 105,
        FILE_TABLE = 106,
        FILE_CERT = 107,
        FILE_ARCHIVE = 108,
        FILE_MAP = 109,
        FILE_TEXT = 110,
        USB = 111,
        SERIAL = 112,
        SPECTRUM = 113,
        MORSE = 114,
        REPEATER = 115,
        THERMOMETER = 116,
        COMPASS = 117,
        MEMORY = 118,
        WIFI = 119,
        BATTERY_LOW = 120,
        BATTERY_CHG = 121,
        LOCK_OPEN = 122,
        EYE = 123,
        TERMINAL = 124,
        BOOKMARK = 125,
        FOLDER_UP = 126,
        MISSING = 127,
        // 0x80 (128) = KRX_ICON_CUSTOM_0, 0x81 (129) = KRX_ICON_CUSTOM_1
        STATUS_TX = 130,
        STATUS_RX = 131,
        STATUS_DUAL_WATCH = 132,
        STATUS_CROSS_BAND = 133,
        STATUS_VOX = 134,
        STATUS_BLUETOOTH = 135,
        STATUS_GPS = 136,
        STATUS_WIFI = 137,
        STATUS_ALARM = 138,
        STATUS_RECORD = 139,
        STATUS_HEADPHONES = 140,
        STATUS_WARNING = 141,
        STATUS_MAIL = 142,
        STATUS_CLOCK = 143,
        STATUS_TONE = 144,
        STATUS_REVERSE = 145,
        STATUS_ENCRYPT = 146,
        STATUS_PACKET = 147,
        GLOBE = 148,
        DATABASE = 149,
    }

    /// First 8x8 system glyph; identifiers below it are primary 5px status glyphs.
    pub const SYSTEM_BASE: u8 = FOLDER;
    /// Number of 8x8 system glyphs (`SYSTEM_BASE..=MISSING`).
    pub const SYSTEM_COUNT: usize = (MISSING - SYSTEM_BASE) as usize + 1;
    /// First extended 5px status glyph (placed above `KRX_ICON_CUSTOM_1 = 0x81`).
    pub const STATUS_EXT_BASE: u8 = STATUS_TX;
    /// Number of extended 5px status glyphs (`STATUS_TX..=STATUS_PACKET`).
    pub const STATUS_EXT_COUNT: usize = (STATUS_PACKET - STATUS_TX) as usize + 1;

    const _: () = assert!(
        (SYSTEM_BASE as usize + SYSTEM_COUNT) <= 0x80,
        "built-in system icon identifiers must stay below KRX_ICON_CUSTOM_0 (0x80)"
    );
    const _: () = assert!(
        STATUS_EXT_BASE == 0x82 && (STATUS_EXT_BASE as usize + STATUS_EXT_COUNT) < 0xFF,
        "extended status icon identifiers must sit in 0x82..0xFF"
    );
}

/// Canonical 15-bit FNV-1a shortcut target ID for a KRX app path and optional declared action.
///
/// Always sets bit 15 (`>= 0x8000`) to distinguish dynamic package targets from built-in OS
/// shortcuts (`1..=5`). Shared by firmware shortcut resolution, `kern-sdk`, and Settings.
#[inline(always)]
pub const fn hash_app_action(path: &[u8], action_id: u16) -> u16 {
    let mut h = 2_166_136_261u32;
    let mut i = 0usize;
    let ptr = path.as_ptr();
    while i < path.len() {
        h ^= unsafe { *ptr.add(i) } as u32;
        h = h.wrapping_mul(16_777_619);
        i += 1;
    }
    if action_id != 0 {
        h ^= action_id as u32;
        h = h.wrapping_mul(16_777_619);
    }
    ((h ^ (h >> 15)) as u16) | 0x8000
}

/// Canonical 16-bit FNV-1a extension-point identifier for generic inter-app hooks
/// (`scope::HOOK`).
///
/// Any app defines its own extension points purely by name (e.g. `"settings.battery"`,
/// `"vfo.menu"`, `"explorer.open"`) with zero central registry and zero resident Flash overhead.
/// Stored in `KrxActionDecl.action_id` when `scope_mask` includes `scope::HOOK`.
#[inline(always)]
pub const fn hook_id(point: &[u8]) -> u16 {
    let mut h = 2_166_136_261u32;
    let mut i = 0usize;
    let ptr = point.as_ptr();
    while i < point.len() {
        h ^= unsafe { *ptr.add(i) } as u32;
        h = h.wrapping_mul(16_777_619);
        i += 1;
    }
    let folded = (h ^ (h >> 16)) as u16;
    if folded == 0 { 1 } else { folded }
}

/// Where a declared action (`SECTION_ACTIONS`) is surfaced by the OS or host apps.
pub mod scope {
    ids! {
        /// Bindable to a programmable key.
        SHORTCUT = 1,
        /// Listed in the `[F]` drawer.
        DRAWER = 2,
        /// Opens as a page from Settings -> System.
        SYSTEM_PAGE = 4,
        /// Runs in place as a Settings -> System maintenance button.
        SYSTEM_ACTION = 8,
        /// Generic inter-app extension hook (`action_id = hook_id(point)`, `flags = arg/slot`).
        HOOK = 16,
    }
}

/// Canonical 16-bit system intent identifiers (`hook_id("os.*")`) for declarative launch
/// without hardcoded `/apps/*.krx` paths in the kernel or orchestrator.
pub mod intent {
    use super::hook_id;

    pub const OS_HOME: u16 = hook_id(b"os.home");
    pub const OS_RADIO: u16 = hook_id(b"os.radio");
    pub const OS_SETTINGS: u16 = hook_id(b"os.settings");
    pub const OS_TEXTINPUT: u16 = hook_id(b"os.textinput");
    pub const OS_PKGMAN: u16 = hook_id(b"os.pkgman");
    pub const OS_DFU: u16 = hook_id(b"os.dfu");
    pub const OS_RECOVERY: u16 = hook_id(b"os.recovery");
    pub const OS_PANIC: u16 = hook_id(b"os.panic");
    pub const OS_CALIB: u16 = hook_id(b"os.calib");
    pub const OS_VIEW_CHAN: u16 = hook_id(b"os.view.CHAN");
    pub const OS_VIEW_HITS: u16 = hook_id(b"os.view.HITS");
    pub const OS_VIEW_BIN: u16 = hook_id(b"os.view.BIN ");

    /// Compute a typed file/table viewer intent ID for any 4-byte FourCC (`os.view.<fourcc>`).
    #[inline(always)]
    pub const fn for_fourcc(fourcc: [u8; 4]) -> u16 {
        hook_id(&[
            b'o', b's', b'.', b'v', b'i', b'e', b'w', b'.', fourcc[0], fourcc[1], fourcc[2],
            fourcc[3],
        ])
    }
}

/// Canonical 16-bit Farad kernel hook identifiers (`hook_id("farad.*")`) published through
/// `Op::ProcCtl(SVC_REG)` on the unified `ServiceRegistry` (`0 B` resident Flash overhead).
///
/// Resident driver/service `.mod`s register a Thumb-1 handler for any hook point; the kernel
/// invokes it directly on the caller's stack with the module's GOT (`r9`) and `CapabilitySet`
/// bound, and automatically unbinds it on exit or fault.
pub mod hook {
    use super::hook_id;

    /// RigWire `OP_HANDLE_STREAM` extension (e.g. IMA ADPCM/u-law/PCM16 serial audio on `FACET_SYS_AUDIO`).
    pub const WIRE_STREAM: u16 = hook_id(b"farad.wire.stream");
    /// RigWire `CH_CONTROL` fallback extension for custom domains/facets (`GET`/`SET`/`INVOKE`).
    pub const WIRE_CONTROL: u16 = hook_id(b"farad.wire.control");
    /// RigWire custom channel handler (`CH >= 0x04`, e.g. real-time audio/telemetry channels).
    pub const WIRE_CHANNEL: u16 = hook_id(b"farad.wire.channel");
    /// Pluggable baseband audio codec (`IMA ADPCM` / `u-law` / `Codec2`).
    pub const AUDIO_CODEC: u16 = hook_id(b"farad.audio.codec");
    /// Secondary/external RF receiver driver (`Si4732` HF/SSB, `BK1080` FM).
    pub const RF_EXT_TUNER: u16 = hook_id(b"farad.rf.tuner");
    /// Sleep/wake/soft-off power policy hook (`op = 0` pre-sleep, `1` post-wake, `2` pre-soft-off).
    pub const POWER_POLICY: u16 = hook_id(b"farad.power.policy");
    /// Global keypad / F-key drawer / shortcut filter hook.
    pub const INPUT_FILTER: u16 = hook_id(b"farad.input.filter");
    /// Custom boot splash / animation module hook.
    pub const BOOT_SPLASH: u16 = hook_id(b"farad.boot.splash");
    /// Composite USB class driver hook (`MSC` / `UAC1` / `HID`).
    pub const USB_CLASS: u16 = hook_id(b"farad.usb.class");

    /// `(name, id)` of every canonical Farad kernel hook point for host-side SDK generators.
    #[cfg(feature = "describe")]
    pub const NAMES: &[(&str, u16)] = &[
        ("WIRE_STREAM", WIRE_STREAM),
        ("WIRE_CONTROL", WIRE_CONTROL),
        ("WIRE_CHANNEL", WIRE_CHANNEL),
        ("AUDIO_CODEC", AUDIO_CODEC),
        ("RF_EXT_TUNER", RF_EXT_TUNER),
        ("POWER_POLICY", POWER_POLICY),
        ("INPUT_FILTER", INPUT_FILTER),
        ("BOOT_SPLASH", BOOT_SPLASH),
        ("USB_CLASS", USB_CLASS),
    ];

    // Compile-time collision guard across all canonical Farad kernel hook IDs.
    const _: () = {
        let ids = [
            WIRE_STREAM,
            WIRE_CONTROL,
            WIRE_CHANNEL,
            AUDIO_CODEC,
            RF_EXT_TUNER,
            POWER_POLICY,
            INPUT_FILTER,
            BOOT_SPLASH,
            USB_CLASS,
        ];
        let mut i = 0;
        while i < ids.len() {
            assert!(ids[i] != 0, "hook ID must be non-zero");
            let mut j = i + 1;
            while j < ids.len() {
                assert!(ids[i] != ids[j], "duplicate Farad kernel hook ID");
                j += 1;
            }
            i += 1;
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_app_action_sets_msb_and_distinguishes_actions() {
        let base = hash_app_action(b"/apps/vfo.krx", 0);
        let act1 = hash_app_action(b"/apps/vfo.krx", 1);
        let other = hash_app_action(b"/apps/beacon.krx", 0);
        assert_ne!(base & 0x8000, 0);
        assert_ne!(act1 & 0x8000, 0);
        assert_ne!(base, act1);
        assert_ne!(base, other);
    }

    #[test]
    fn hook_id_is_nonzero_and_distinct() {
        let batt = hook_id(b"settings.battery");
        let sys = hook_id(b"settings.system");
        let vfo = hook_id(b"vfo.menu");
        assert_ne!(batt, 0);
        assert_ne!(batt, sys);
        assert_ne!(batt, vfo);
        assert_ne!(sys, vfo);
    }

    #[test]
    fn intent_ids_and_fourcc_geometry_are_valid() {
        assert_eq!(intent::for_fourcc(*b"CHAN"), intent::OS_VIEW_CHAN);
        assert_eq!(intent::for_fourcc(*b"HITS"), intent::OS_VIEW_HITS);
        assert_ne!(intent::OS_HOME, intent::OS_RADIO);
        assert_ne!(intent::OS_RADIO, intent::OS_SETTINGS);
    }
}
