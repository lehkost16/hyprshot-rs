//! Cross-platform input overlay state machine: keyboard-only bottom keycap capsule,
//! pointer motion trail, and click ripple feedback shared across Linux, macOS, and Windows.

use hyshot_editor::{
    ClickFeedbackKind, ClickRipple, CursorHighlight, CursorTrailPoint, InputOverlayFrame,
    KeyOverlayPosition, KeycapItem, MouseScrollDir,
};
use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};

pub(crate) const EV_KEY: u16 = 0x01;
pub(crate) const EV_REL: u16 = 0x02;
pub(crate) const EV_ABS: u16 = 0x03;
pub(crate) const REL_X: u16 = 0x00;
pub(crate) const REL_Y: u16 = 0x01;
pub(crate) const REL_HWHEEL: u16 = 0x06;
pub(crate) const REL_WHEEL: u16 = 0x08;

pub(crate) const BTN_LEFT: u16 = 0x110;
pub(crate) const BTN_RIGHT: u16 = 0x111;
pub(crate) const BTN_MIDDLE: u16 = 0x112;
pub(crate) const BTN_SIDE: u16 = 0x113;
pub(crate) const BTN_EXTRA: u16 = 0x114;
pub(crate) const BTN_TOUCH: u16 = 0x14a;

pub(crate) const KEY_A: u16 = 30;
pub(crate) const KEY_ENTER: u16 = 28;
pub(crate) const KEY_SPACE: u16 = 57;

pub(crate) const HOLD_DURATION: Duration = Duration::from_millis(1350);
pub(crate) const FADE_DURATION: Duration = Duration::from_millis(350);
const REPEAT_WINDOW: Duration = Duration::from_millis(900);
const MAX_TRAIL_KEYS: usize = 5;

const CURSOR_TRAIL_DURATION: Duration = Duration::from_millis(380);
const CLICK_RIPPLE_DURATION: Duration = Duration::from_millis(560);
const TOUCH_TAP_MAX_DURATION: Duration = Duration::from_millis(180);
const MAX_CURSOR_TRAIL_POINTS: usize = 34;
const MAX_ACTIVE_RIPPLES: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Modifier {
    Super,
    Ctrl,
    Alt,
    Shift,
}

impl Modifier {
    pub(crate) fn from_keycode(code: u16) -> Option<Self> {
        match code {
            125 | 126 => Some(Self::Super),
            29 | 97 => Some(Self::Ctrl),
            56 | 100 => Some(Self::Alt),
            42 | 54 => Some(Self::Shift),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        if cfg!(target_os = "macos") {
            match self {
                Self::Super => "⌘",
                Self::Ctrl => "⌃",
                Self::Alt => "⌥",
                Self::Shift => "⇧",
            }
        } else {
            match self {
                Self::Super => "Super",
                Self::Ctrl => "Ctrl",
                Self::Alt => "Alt",
                Self::Shift => "Shift",
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MouseButtonKind {
    Left,
    Right,
    Middle,
    SideBack,
    SideFwd,
}

impl MouseButtonKind {
    pub(crate) fn from_keycode(code: u16) -> Option<Self> {
        match code {
            BTN_LEFT => Some(Self::Left),
            BTN_RIGHT => Some(Self::Right),
            BTN_MIDDLE => Some(Self::Middle),
            BTN_SIDE => Some(Self::SideBack),
            BTN_EXTRA => Some(Self::SideFwd),
            _ => None,
        }
    }

    pub(crate) fn feedback_kind(self) -> ClickFeedbackKind {
        match self {
            Self::Left => ClickFeedbackKind::Left,
            Self::Right => ClickFeedbackKind::Right,
            Self::Middle | Self::SideBack | Self::SideFwd => ClickFeedbackKind::Middle,
        }
    }
}

pub(crate) fn keycode_label(code: u16) -> Option<&'static str> {
    Some(match code {
        1 => "Esc",
        2 => "1",
        3 => "2",
        4 => "3",
        5 => "4",
        6 => "5",
        7 => "6",
        8 => "7",
        9 => "8",
        10 => "9",
        11 => "0",
        12 => "-",
        13 => "=",
        14 => "⌫",
        15 => "Tab",
        16 => "Q",
        17 => "W",
        18 => "E",
        19 => "R",
        20 => "T",
        21 => "Y",
        22 => "U",
        23 => "I",
        24 => "O",
        25 => "P",
        26 => "[",
        27 => "]",
        28 | 96 => "↵",
        30 => "A",
        31 => "S",
        32 => "D",
        33 => "F",
        34 => "G",
        35 => "H",
        36 => "J",
        37 => "K",
        38 => "L",
        39 => ";",
        40 => "'",
        41 => "`",
        43 => "\\",
        44 => "Z",
        45 => "X",
        46 => "C",
        47 => "V",
        48 => "B",
        49 => "N",
        50 => "M",
        51 => ",",
        52 => ".",
        53 => "/",
        55 => "*",
        57 => "Space",
        58 => "Caps",
        59 => "F1",
        60 => "F2",
        61 => "F3",
        62 => "F4",
        63 => "F5",
        64 => "F6",
        65 => "F7",
        66 => "F8",
        67 => "F9",
        68 => "F10",
        71 => "7",
        72 => "8",
        73 => "9",
        74 => "-",
        75 => "4",
        76 => "5",
        77 => "6",
        78 => "+",
        79 => "1",
        80 => "2",
        81 => "3",
        82 => "0",
        83 => ".",
        87 => "F11",
        88 => "F12",
        98 => "/",
        99 => "PrtSc",
        102 => "Home",
        103 => "↑",
        104 => "PgUp",
        105 => "←",
        106 => "→",
        107 => "End",
        108 => "↓",
        109 => "PgDn",
        110 => "Ins",
        111 => "Del",
        113 => "Mute",
        114 => "Vol-",
        115 => "Vol+",
        164 => "Play",
        _ => return None,
    })
}

/// Maps macOS virtual keycodes (`kVK_*`) to canonical evdev keycodes so `InputStateTracker`
/// shares identical chord/trail logic across Linux, macOS, and Windows.
pub(crate) fn mac_vk_to_evdev(vk: u16) -> Option<u16> {
    Some(match vk {
        0 => 30,        // A
        1 => 31,        // S
        2 => 32,        // D
        3 => 33,        // F
        4 => 35,        // H
        5 => 34,        // G
        6 => 44,        // Z
        7 => 45,        // X
        8 => 46,        // C
        9 => 47,        // V
        11 => 48,       // B
        12 => 16,       // Q
        13 => 17,       // W
        14 => 18,       // E
        15 => 19,       // R
        16 => 21,       // Y
        17 => 20,       // T
        18 => 2,        // 1
        19 => 3,        // 2
        20 => 4,        // 3
        21 => 5,        // 4
        22 => 7,        // 6
        23 => 6,        // 5
        24 => 13,       // =
        25 => 10,       // 9
        26 => 8,        // 7
        27 => 12,       // -
        28 => 9,        // 8
        29 => 11,       // 0
        30 => 27,       // ]
        31 => 24,       // O
        32 => 22,       // U
        33 => 26,       // [
        34 => 23,       // I
        35 => 25,       // P
        36 => 28,       // Return
        37 => 38,       // L
        38 => 36,       // J
        39 => 40,       // '
        40 => 37,       // K
        41 => 39,       // ;
        42 => 43,       // \
        43 => 51,       // ,
        44 => 53,       // /
        45 => 49,       // N
        46 => 50,       // M
        47 => 52,       // .
        48 => 15,       // Tab
        49 => 57,       // Space
        50 => 41,       // `
        51 => 14,       // Delete/Backspace
        53 => 1,        // Escape
        54 | 55 => 125, // Command
        56 | 60 => 42,  // Shift
        57 => 58,       // CapsLock
        58 | 61 => 56,  // Option/Alt
        59 | 62 => 29,  // Control
        96 => 63,       // F5
        97 => 64,       // F6
        98 => 65,       // F7
        99 => 61,       // F3
        100 => 66,      // F8
        101 => 67,      // F9
        103 => 87,      // F11
        109 => 68,      // F10
        111 => 88,      // F12
        115 => 102,     // Home
        116 => 104,     // PageUp
        117 => 111,     // ForwardDelete
        118 => 62,      // F4
        119 => 107,     // End
        120 => 60,      // F2
        121 => 109,     // PageDown
        122 => 59,      // F1
        123 => 105,     // Left
        124 => 106,     // Right
        125 => 108,     // Down
        126 => 103,     // Up
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum InputSignal {
    KeyPress(u16),
    KeyRelease(u16),
    MousePress(MouseButtonKind),
    MouseRelease(MouseButtonKind),
    MouseScroll(MouseScrollDir),
    /// Pointer position in recording-region local logical pixels.
    CursorMove {
        x: f32,
        y: f32,
    },
    /// Relative pointer delta fallback when absolute compositor coordinates are unavailable.
    CursorMoveRel {
        dx: f32,
        dy: f32,
    },
    /// Touchpad/tablet `EV_ABS` activity hint prompting compositor cursor sync.
    PointerActivityHint,
    /// Touchpad finger down/up (`BTN_TOUCH`) for tap-to-click ripple detection without false drag halos.
    TouchDown,
    TouchUp,
    /// Pointer left the captured output (`ext_image_copy_capture_cursor_session_v1::leave`).
    CursorLeave,
}

impl InputSignal {
    pub(crate) fn from_raw_evdev(type_: u16, code: u16, value: i32) -> Option<Self> {
        match type_ {
            EV_KEY => {
                if code == BTN_TOUCH {
                    match value {
                        1 => Some(Self::TouchDown),
                        0 => Some(Self::TouchUp),
                        _ => None,
                    }
                } else if let Some(btn) = MouseButtonKind::from_keycode(code) {
                    match value {
                        1 => Some(Self::MousePress(btn)),
                        0 => Some(Self::MouseRelease(btn)),
                        _ => None,
                    }
                } else {
                    match value {
                        1 | 2 => Some(Self::KeyPress(code)),
                        0 => Some(Self::KeyRelease(code)),
                        _ => None,
                    }
                }
            }
            EV_REL => match code {
                REL_X if value != 0 => Some(Self::CursorMoveRel {
                    dx: value as f32,
                    dy: 0.0,
                }),
                REL_Y if value != 0 => Some(Self::CursorMoveRel {
                    dx: 0.0,
                    dy: value as f32,
                }),
                REL_WHEEL if value > 0 => Some(Self::MouseScroll(MouseScrollDir::Up)),
                REL_WHEEL if value < 0 => Some(Self::MouseScroll(MouseScrollDir::Down)),
                REL_HWHEEL if value > 0 => Some(Self::MouseScroll(MouseScrollDir::Right)),
                REL_HWHEEL if value < 0 => Some(Self::MouseScroll(MouseScrollDir::Left)),
                _ => None,
            },
            EV_ABS => Some(Self::PointerActivityHint),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
struct TrailEntry {
    code: u16,
    label: String,
    count: u32,
    at: Instant,
}

#[derive(Debug, Clone)]
struct ChordSnapshot {
    mods: Vec<Modifier>,
    main_code: Option<u16>,
    main_label: Option<String>,
    count: u32,
    at: Instant,
}

#[derive(Debug, Clone)]
enum KeyDisplay {
    None,
    Chord(ChordSnapshot),
    Trail(Vec<TrailEntry>),
}

#[derive(Debug, Clone, Copy)]
struct ActiveRipple {
    x: f32,
    y: f32,
    kind: ClickFeedbackKind,
    at: Instant,
}

pub(crate) struct InputStateTracker {
    held_mod_codes: HashSet<u16>,
    held_keys: HashSet<u16>,
    held_mouse: Vec<MouseButtonKind>,
    key_display: KeyDisplay,
    last_key_activity: Option<Instant>,
    align: KeyOverlayPosition,
    region_w: f32,
    region_h: f32,
    cursor_pos: Option<(f32, f32)>,
    cursor_trail: Vec<(f32, f32, Instant)>,
    ripples: Vec<ActiveRipple>,
    touch_down: Option<(f32, f32, Instant)>,
}

impl InputStateTracker {
    pub(crate) fn new(align: KeyOverlayPosition) -> Self {
        Self::new_with_bounds(align, 1920.0, 1080.0)
    }

    pub(crate) fn new_with_bounds(align: KeyOverlayPosition, region_w: f32, region_h: f32) -> Self {
        Self {
            held_mod_codes: HashSet::new(),
            held_keys: HashSet::new(),
            held_mouse: Vec::new(),
            key_display: KeyDisplay::None,
            last_key_activity: None,
            align,
            region_w: region_w.max(64.0),
            region_h: region_h.max(48.0),
            cursor_pos: None,
            cursor_trail: Vec::new(),
            ripples: Vec::new(),
            touch_down: None,
        }
    }

    fn active_modifiers(&self) -> Vec<Modifier> {
        let set: BTreeSet<Modifier> = self
            .held_mod_codes
            .iter()
            .filter_map(|&c| Modifier::from_keycode(c))
            .collect();
        set.into_iter().collect()
    }

    fn any_key_held(&self) -> bool {
        !self.held_mod_codes.is_empty() || !self.held_keys.is_empty()
    }

    fn point_in_region(&self, x: f32, y: f32) -> bool {
        const MARGIN: f32 = 36.0;
        x >= -MARGIN && x <= self.region_w + MARGIN && y >= -MARGIN && y <= self.region_h + MARGIN
    }

    fn record_cursor_sample(&mut self, x: f32, y: f32, now: Instant) {
        self.cursor_pos = Some((x, y));
        if !self.point_in_region(x, y) {
            return;
        }
        if let Some(&(lx, ly, _)) = self.cursor_trail.last() {
            let d2 = (x - lx).powi(2) + (y - ly).powi(2);
            if d2 < 6.25 {
                return;
            }
        }
        self.cursor_trail.push((x, y, now));
        if self.cursor_trail.len() > MAX_CURSOR_TRAIL_POINTS {
            let excess = self.cursor_trail.len() - MAX_CURSOR_TRAIL_POINTS;
            self.cursor_trail.drain(0..excess);
        }
    }

    pub(crate) fn handle(&mut self, sig: InputSignal, now: Instant) {
        match sig {
            InputSignal::KeyPress(code) => {
                if Modifier::from_keycode(code).is_some() {
                    let is_repeat = !self.held_mod_codes.insert(code);
                    if is_repeat {
                        return;
                    }
                    let mods = self.active_modifiers();
                    self.key_display = KeyDisplay::Chord(ChordSnapshot {
                        mods,
                        main_code: None,
                        main_label: None,
                        count: 1,
                        at: now,
                    });
                    self.last_key_activity = Some(now);
                    return;
                }

                let Some(label) = keycode_label(code) else {
                    return;
                };
                self.held_keys.insert(code);
                let mods = self.active_modifiers();
                if !mods.is_empty() {
                    let same_chord = match &mut self.key_display {
                        KeyDisplay::Chord(chord)
                            if chord.mods == mods
                                && chord.main_code == Some(code)
                                && now.saturating_duration_since(chord.at) <= REPEAT_WINDOW =>
                        {
                            chord.count = chord.count.saturating_add(1);
                            chord.at = now;
                            true
                        }
                        _ => false,
                    };
                    if !same_chord {
                        self.key_display = KeyDisplay::Chord(ChordSnapshot {
                            mods,
                            main_code: Some(code),
                            main_label: Some(label.to_string()),
                            count: 1,
                            at: now,
                        });
                    }
                } else {
                    let fresh_trail = self
                        .last_key_activity
                        .is_none_or(|t| now.saturating_duration_since(t) > HOLD_DURATION);
                    if fresh_trail || !matches!(self.key_display, KeyDisplay::Trail(_)) {
                        self.key_display = KeyDisplay::Trail(vec![TrailEntry {
                            code,
                            label: label.to_string(),
                            count: 1,
                            at: now,
                        }]);
                    } else if let KeyDisplay::Trail(entries) = &mut self.key_display {
                        if let Some(last) = entries.last_mut()
                            && last.code == code
                            && now.saturating_duration_since(last.at) <= REPEAT_WINDOW
                        {
                            last.count = last.count.saturating_add(1);
                            last.at = now;
                        } else {
                            entries.push(TrailEntry {
                                code,
                                label: label.to_string(),
                                count: 1,
                                at: now,
                            });
                            if entries.len() > MAX_TRAIL_KEYS {
                                entries.remove(0);
                            }
                        }
                    }
                }
                self.last_key_activity = Some(now);
            }
            InputSignal::KeyRelease(code) => {
                if Modifier::from_keycode(code).is_some() {
                    if self.held_mod_codes.remove(&code) {
                        self.last_key_activity = Some(now);
                    }
                } else if self.held_keys.remove(&code) {
                    self.last_key_activity = Some(now);
                }
            }
            InputSignal::CursorMove { x, y } => {
                self.record_cursor_sample(x, y, now);
            }
            InputSignal::CursorMoveRel { dx, dy } => {
                let (cx, cy) = self
                    .cursor_pos
                    .unwrap_or((self.region_w * 0.5, self.region_h * 0.5));
                let nx = (cx + dx).clamp(0.0, self.region_w);
                let ny = (cy + dy).clamp(0.0, self.region_h);
                self.record_cursor_sample(nx, ny, now);
            }
            InputSignal::MousePress(btn) => {
                // Cancel any pending touchpad tap so physical clickpad presses do not double-fire ripples.
                self.touch_down = None;
                if !self.held_mouse.contains(&btn) {
                    self.held_mouse.push(btn);
                }
                if let Some((x, y)) = self.cursor_pos
                    && self.point_in_region(x, y)
                {
                    self.ripples.push(ActiveRipple {
                        x,
                        y,
                        kind: btn.feedback_kind(),
                        at: now,
                    });
                    if self.ripples.len() > MAX_ACTIVE_RIPPLES {
                        self.ripples.remove(0);
                    }
                }
            }
            InputSignal::MouseRelease(btn) => {
                self.held_mouse.retain(|&b| b != btn);
            }
            InputSignal::TouchDown => {
                if let Some((x, y)) = self.cursor_pos {
                    self.touch_down = Some((x, y, now));
                }
            }
            InputSignal::TouchUp => {
                if let Some((dx0, dy0, t0)) = self.touch_down.take()
                    && now.saturating_duration_since(t0) <= TOUCH_TAP_MAX_DURATION
                    && let Some((x, y)) = self.cursor_pos
                    && ((x - dx0).powi(2) + (y - dy0).powi(2)) <= 64.0
                    && self.point_in_region(x, y)
                {
                    self.ripples.push(ActiveRipple {
                        x,
                        y,
                        kind: ClickFeedbackKind::Left,
                        at: now,
                    });
                    if self.ripples.len() > MAX_ACTIVE_RIPPLES {
                        self.ripples.remove(0);
                    }
                }
            }
            InputSignal::CursorLeave => {
                self.cursor_pos = None;
                self.touch_down = None;
            }
            InputSignal::MouseScroll(_) | InputSignal::PointerActivityHint => {
                // Bottom HUD shows keyboard events only; pointer hints are handled by compositor cursor sync.
            }
        }
    }

    fn key_opacity_at(&self, now: Instant) -> f32 {
        if self.any_key_held() {
            return 1.0;
        }
        let Some(last) = self.last_key_activity else {
            return 0.0;
        };
        let elapsed = now.saturating_duration_since(last);
        if elapsed < HOLD_DURATION {
            1.0
        } else if elapsed < HOLD_DURATION + FADE_DURATION {
            let fade_t = (elapsed - HOLD_DURATION).as_secs_f32() / FADE_DURATION.as_secs_f32();
            (1.0 - fade_t).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    pub(crate) fn build_frame(&mut self, now: Instant) -> InputOverlayFrame {
        // Prune expired cursor trail points and click ripples.
        self.cursor_trail
            .retain(|&(_, _, at)| now.saturating_duration_since(at) < CURSOR_TRAIL_DURATION);
        self.ripples
            .retain(|r| now.saturating_duration_since(r.at) < CLICK_RIPPLE_DURATION);

        let opacity = self.key_opacity_at(now);
        let mut keycaps = Vec::new();
        if opacity <= 0.005 {
            self.key_display = KeyDisplay::None;
            self.last_key_activity = None;
        } else {
            let active_mods = self.active_modifiers();
            match &self.key_display {
                KeyDisplay::None => {}
                KeyDisplay::Chord(chord) => {
                    let has_main = chord.main_label.is_some();
                    for (idx, &m) in chord.mods.iter().enumerate() {
                        keycaps.push(KeycapItem {
                            label: m.label().to_string(),
                            active: active_mods.contains(&m),
                            count: 1,
                            join_plus_after: has_main || idx + 1 < chord.mods.len(),
                        });
                    }
                    if let (Some(code), Some(label)) = (chord.main_code, &chord.main_label) {
                        keycaps.push(KeycapItem {
                            label: label.clone(),
                            active: self.held_keys.contains(&code),
                            count: chord.count,
                            join_plus_after: false,
                        });
                    }
                }
                KeyDisplay::Trail(entries) => {
                    for entry in entries {
                        keycaps.push(KeycapItem {
                            label: entry.label.clone(),
                            active: self.held_keys.contains(&entry.code),
                            count: entry.count,
                            join_plus_after: false,
                        });
                    }
                }
            }
        }

        let trail_secs = CURSOR_TRAIL_DURATION.as_secs_f32();
        let trail: Vec<CursorTrailPoint> = self
            .cursor_trail
            .iter()
            .map(|&(x, y, at)| CursorTrailPoint {
                x,
                y,
                age: (now.saturating_duration_since(at).as_secs_f32() / trail_secs).clamp(0.0, 1.0),
            })
            .collect();

        let ripple_secs = CLICK_RIPPLE_DURATION.as_secs_f32();
        let ripples: Vec<ClickRipple> = self
            .ripples
            .iter()
            .map(|r| ClickRipple {
                x: r.x,
                y: r.y,
                kind: r.kind,
                progress: (now.saturating_duration_since(r.at).as_secs_f32() / ripple_secs)
                    .clamp(0.0, 1.0),
            })
            .collect();

        let cursor_hold = self.held_mouse.last().and_then(|btn| {
            let (x, y) = self.cursor_pos?;
            self.point_in_region(x, y).then_some(CursorHighlight {
                x,
                y,
                kind: btn.feedback_kind(),
            })
        });

        InputOverlayFrame {
            keycaps,
            opacity,
            align: self.align,
            trail,
            ripples,
            cursor_hold,
        }
    }

    pub(crate) fn next_poll_timeout_ms(&self, now: Instant) -> i32 {
        // Animate smoothly at ~60Hz while any pointer trail or click ripple is visible.
        if !self.cursor_trail.is_empty() || !self.ripples.is_empty() {
            return 16;
        }

        let mut min_wait: Option<Duration> = None;
        let mut consider = |d: Duration| {
            min_wait = Some(match min_wait {
                Some(cur) => cur.min(d),
                None => d,
            });
        };

        if !self.any_key_held()
            && let Some(last) = self.last_key_activity
        {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < HOLD_DURATION {
                consider(HOLD_DURATION - elapsed);
            } else if elapsed < HOLD_DURATION + FADE_DURATION {
                consider(Duration::from_millis(16));
            }
        }

        match min_wait {
            Some(d) => d.as_millis().clamp(1, 2000) as i32,
            None => 2000,
        }
    }
}

pub struct InputOverlayOptions {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    #[allow(dead_code)]
    pub scale: f64,
    #[allow(dead_code)]
    pub monitor: String,
    #[allow(dead_code)]
    pub output_x: i32,
    #[allow(dead_code)]
    pub output_y: i32,
    pub position: KeyOverlayPosition,
    #[allow(dead_code)]
    pub debug: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_shows_keyboard_only_in_bottom_bar_and_tracks_cursor_trail_and_ripples() {
        let mut tracker =
            InputStateTracker::new_with_bounds(KeyOverlayPosition::BottomCenter, 800.0, 600.0);
        let t0 = Instant::now();

        // Mouse movement + clicks must NOT trigger keyboard bottom bar, only trail & ripples.
        tracker.handle(InputSignal::CursorMove { x: 100.0, y: 120.0 }, t0);
        tracker.handle(
            InputSignal::CursorMove { x: 140.0, y: 150.0 },
            t0 + Duration::from_millis(20),
        );
        tracker.handle(
            InputSignal::MousePress(MouseButtonKind::Right),
            t0 + Duration::from_millis(30),
        );
        let fm = tracker.build_frame(t0 + Duration::from_millis(40));
        assert!(fm.keycaps.is_empty());
        assert_eq!(fm.opacity, 0.0);
        assert_eq!(fm.trail.len(), 2);
        assert_eq!(fm.ripples.len(), 1);
        assert_eq!(fm.ripples[0].kind, ClickFeedbackKind::Right);
        assert!(fm.cursor_hold.is_some());

        tracker.handle(
            InputSignal::MouseRelease(MouseButtonKind::Right),
            t0 + Duration::from_millis(60),
        );
        // After ripple & trail durations elapse, cursor effects expire cleanly.
        let fm_gone = tracker.build_frame(t0 + Duration::from_millis(700));
        assert!(fm_gone.is_empty());

        // Ctrl + Shift + P keyboard chord
        let t1 = t0 + Duration::from_secs(1);
        tracker.handle(InputSignal::KeyPress(29), t1);
        tracker.handle(InputSignal::KeyPress(42), t1 + Duration::from_millis(10));
        tracker.handle(InputSignal::KeyPress(25), t1 + Duration::from_millis(20));

        let f1 = tracker.build_frame(t1 + Duration::from_millis(25));
        assert_eq!(f1.opacity, 1.0);
        let (ctrl_label, shift_label) = if cfg!(target_os = "macos") {
            ("⌃", "⇧")
        } else {
            ("Ctrl", "Shift")
        };
        assert_eq!(
            f1.keycaps
                .iter()
                .map(|k| (k.label.as_str(), k.active, k.join_plus_after))
                .collect::<Vec<_>>(),
            vec![
                (ctrl_label, true, true),
                (shift_label, true, true),
                ("P", true, false),
            ]
        );

        let t_rel = t1 + Duration::from_millis(100);
        tracker.handle(InputSignal::KeyRelease(25), t_rel);
        tracker.handle(InputSignal::KeyRelease(42), t_rel);
        tracker.handle(InputSignal::KeyRelease(29), t_rel);

        let f_mid_fade = tracker.build_frame(t_rel + HOLD_DURATION + Duration::from_millis(175));
        assert!(f_mid_fade.opacity > 0.35 && f_mid_fade.opacity < 0.65);

        let f_gone =
            tracker.build_frame(t_rel + HOLD_DURATION + FADE_DURATION + Duration::from_millis(50));
        assert_eq!(f_gone.opacity, 0.0);
        assert!(f_gone.keycaps.is_empty());
    }

    #[test]
    fn ev_abs_and_touchpad_tap_generate_click_ripples_without_double_firing() {
        assert_eq!(
            InputSignal::from_raw_evdev(EV_ABS, 0, 500),
            Some(InputSignal::PointerActivityHint)
        );
        assert_eq!(
            InputSignal::from_raw_evdev(EV_KEY, BTN_TOUCH, 1),
            Some(InputSignal::TouchDown)
        );
        assert_eq!(
            InputSignal::from_raw_evdev(EV_KEY, BTN_TOUCH, 0),
            Some(InputSignal::TouchUp)
        );

        let mut tracker =
            InputStateTracker::new_with_bounds(KeyOverlayPosition::BottomCenter, 800.0, 600.0);
        let t0 = Instant::now();
        tracker.handle(InputSignal::CursorMove { x: 200.0, y: 200.0 }, t0);

        // Quick tap -> 1 left click ripple
        tracker.handle(InputSignal::TouchDown, t0 + Duration::from_millis(10));
        tracker.handle(InputSignal::TouchUp, t0 + Duration::from_millis(80));
        let f_tap = tracker.build_frame(t0 + Duration::from_millis(90));
        assert_eq!(f_tap.ripples.len(), 1);
        assert_eq!(f_tap.ripples[0].kind, ClickFeedbackKind::Left);

        // Finger slide (travel > 8px) -> no tap ripple
        let t1 = t0 + Duration::from_secs(1);
        tracker.handle(InputSignal::TouchDown, t1);
        tracker.handle(
            InputSignal::CursorMove { x: 250.0, y: 200.0 },
            t1 + Duration::from_millis(40),
        );
        tracker.handle(InputSignal::TouchUp, t1 + Duration::from_millis(70));
        let f_slide = tracker.build_frame(t1 + Duration::from_millis(80));
        assert!(f_slide.ripples.is_empty());

        // Physical clickpad press (TouchDown + MousePress + MouseRelease + TouchUp) -> 1 ripple only
        let t2 = t1 + Duration::from_secs(1);
        tracker.handle(InputSignal::TouchDown, t2);
        tracker.handle(
            InputSignal::MousePress(MouseButtonKind::Left),
            t2 + Duration::from_millis(15),
        );
        tracker.handle(
            InputSignal::MouseRelease(MouseButtonKind::Left),
            t2 + Duration::from_millis(60),
        );
        tracker.handle(InputSignal::TouchUp, t2 + Duration::from_millis(80));
        let f_clickpad = tracker.build_frame(t2 + Duration::from_millis(90));
        assert_eq!(f_clickpad.ripples.len(), 1);
    }
}
