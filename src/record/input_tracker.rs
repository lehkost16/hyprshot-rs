//! Cross-platform input overlay state machine, chord/trail formatting, keycode mapping,
//! and overlay geometry placement shared between Linux `evdev` and macOS `CGEventTap`.

use hyshot_editor::{
    INPUT_OVERLAY_LOGICAL_HEIGHT, InputOverlayFrame, KeyOverlayPosition, KeycapItem,
    MouseOverlayState, MouseScrollDir,
};
use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};

pub(crate) const EV_KEY: u16 = 0x01;
pub(crate) const EV_REL: u16 = 0x02;
pub(crate) const REL_HWHEEL: u16 = 0x06;
pub(crate) const REL_WHEEL: u16 = 0x08;

pub(crate) const BTN_LEFT: u16 = 0x110;
pub(crate) const BTN_RIGHT: u16 = 0x111;
pub(crate) const BTN_MIDDLE: u16 = 0x112;
pub(crate) const BTN_SIDE: u16 = 0x113;
pub(crate) const BTN_EXTRA: u16 = 0x114;

pub(crate) const KEY_A: u16 = 30;
pub(crate) const KEY_ENTER: u16 = 28;
pub(crate) const KEY_SPACE: u16 = 57;

pub(crate) const HOLD_DURATION: Duration = Duration::from_millis(1350);
pub(crate) const FADE_DURATION: Duration = Duration::from_millis(350);
const REPEAT_WINDOW: Duration = Duration::from_millis(900);
const SCROLL_HOLD: Duration = Duration::from_millis(700);
const MAX_TRAIL_KEYS: usize = 5;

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
/// shares identical chord/trail logic across Linux and macOS.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputSignal {
    KeyPress(u16),
    KeyRelease(u16),
    MousePress(MouseButtonKind),
    MouseRelease(MouseButtonKind),
    MouseScroll(MouseScrollDir),
}

impl InputSignal {
    pub(crate) fn from_raw_evdev(type_: u16, code: u16, value: i32) -> Option<Self> {
        match type_ {
            EV_KEY => {
                if let Some(btn) = MouseButtonKind::from_keycode(code) {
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
                REL_WHEEL if value > 0 => Some(Self::MouseScroll(MouseScrollDir::Up)),
                REL_WHEEL if value < 0 => Some(Self::MouseScroll(MouseScrollDir::Down)),
                REL_HWHEEL if value > 0 => Some(Self::MouseScroll(MouseScrollDir::Right)),
                REL_HWHEEL if value < 0 => Some(Self::MouseScroll(MouseScrollDir::Left)),
                _ => None,
            },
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

pub(crate) struct InputStateTracker {
    held_mod_codes: HashSet<u16>,
    held_keys: HashSet<u16>,
    held_mouse: HashSet<MouseButtonKind>,
    key_display: KeyDisplay,
    last_key_activity: Option<Instant>,
    last_mouse_button: Option<(MouseButtonKind, Instant)>,
    last_mouse_click_count: u32,
    last_scroll: Option<(MouseScrollDir, Instant)>,
    last_activity: Option<Instant>,
    align: KeyOverlayPosition,
}

impl InputStateTracker {
    pub(crate) fn new(align: KeyOverlayPosition) -> Self {
        Self {
            held_mod_codes: HashSet::new(),
            held_keys: HashSet::new(),
            held_mouse: HashSet::new(),
            key_display: KeyDisplay::None,
            last_key_activity: None,
            last_mouse_button: None,
            last_mouse_click_count: 0,
            last_scroll: None,
            last_activity: None,
            align,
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

    fn any_held(&self) -> bool {
        !self.held_mod_codes.is_empty() || !self.held_keys.is_empty() || !self.held_mouse.is_empty()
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
                    self.last_activity = Some(now);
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
                self.last_activity = Some(now);
            }
            InputSignal::KeyRelease(code) => {
                if Modifier::from_keycode(code).is_some() {
                    if self.held_mod_codes.remove(&code) {
                        self.last_activity = Some(now);
                    }
                } else if self.held_keys.remove(&code) {
                    self.last_activity = Some(now);
                }
            }
            InputSignal::MousePress(btn) => {
                self.held_mouse.insert(btn);
                let repeat_click = self.last_mouse_button.is_some_and(|(prev, t)| {
                    prev == btn && now.saturating_duration_since(t) <= REPEAT_WINDOW
                });
                self.last_mouse_click_count = if repeat_click {
                    self.last_mouse_click_count.saturating_add(1)
                } else {
                    1
                };
                self.last_mouse_button = Some((btn, now));
                self.last_activity = Some(now);
            }
            InputSignal::MouseRelease(btn) => {
                if self.held_mouse.remove(&btn) {
                    self.last_activity = Some(now);
                }
            }
            InputSignal::MouseScroll(dir) => {
                self.last_scroll = Some((dir, now));
                self.last_activity = Some(now);
            }
        }
    }

    fn opacity_at(&self, now: Instant) -> f32 {
        if self.any_held() {
            return 1.0;
        }
        let Some(last) = self.last_activity else {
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
        let opacity = self.opacity_at(now);
        if opacity <= 0.005 {
            self.key_display = KeyDisplay::None;
            self.last_key_activity = None;
            self.last_mouse_button = None;
            self.last_mouse_click_count = 0;
            self.last_scroll = None;
            return InputOverlayFrame {
                keycaps: Vec::new(),
                mouse: None,
                opacity: 0.0,
                align: self.align,
            };
        }

        let active_mods = self.active_modifiers();
        let show_keys = !active_mods.is_empty()
            || !self.held_keys.is_empty()
            || self
                .last_key_activity
                .is_some_and(|t| now.saturating_duration_since(t) < HOLD_DURATION + FADE_DURATION);

        let mut keycaps = Vec::new();
        if show_keys {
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

        let scroll = self
            .last_scroll
            .and_then(|(dir, t)| (now.saturating_duration_since(t) < SCROLL_HOLD).then_some(dir));
        let recent_btn = self.last_mouse_button.and_then(|(btn, t)| {
            (now.saturating_duration_since(t) < HOLD_DURATION + FADE_DURATION).then_some(btn)
        });
        let mouse_visible = !self.held_mouse.is_empty() || scroll.is_some() || recent_btn.is_some();
        let mouse = if mouse_visible {
            let mut m = MouseOverlayState {
                left: self.held_mouse.contains(&MouseButtonKind::Left)
                    || recent_btn == Some(MouseButtonKind::Left),
                right: self.held_mouse.contains(&MouseButtonKind::Right)
                    || recent_btn == Some(MouseButtonKind::Right),
                middle: self.held_mouse.contains(&MouseButtonKind::Middle)
                    || recent_btn == Some(MouseButtonKind::Middle),
                side_back: self.held_mouse.contains(&MouseButtonKind::SideBack)
                    || recent_btn == Some(MouseButtonKind::SideBack),
                side_fwd: self.held_mouse.contains(&MouseButtonKind::SideFwd)
                    || recent_btn == Some(MouseButtonKind::SideFwd),
                scroll,
                click_count: if recent_btn.is_some() {
                    self.last_mouse_click_count
                } else {
                    0
                },
            };
            if !m.has_any_highlight() {
                m.left = false;
            }
            Some(m)
        } else {
            None
        };

        InputOverlayFrame {
            keycaps,
            mouse,
            opacity,
            align: self.align,
        }
    }

    pub(crate) fn next_poll_timeout_ms(&self, now: Instant) -> i32 {
        let mut min_wait: Option<Duration> = None;
        let mut consider = |d: Duration| {
            min_wait = Some(match min_wait {
                Some(cur) => cur.min(d),
                None => d,
            });
        };

        if let Some((_, t)) = self.last_scroll {
            let elapsed = now.saturating_duration_since(t);
            if elapsed < SCROLL_HOLD {
                consider(SCROLL_HOLD - elapsed);
            }
        }

        if !self.any_held()
            && let Some(last) = self.last_activity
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

/// Computes monitor-local `(margin_left, margin_top, logical_w, logical_h)` placing the
/// overlay strip strictly inside the recording selection rectangle.
pub(crate) fn compute_overlay_box(
    sel_local_x: i32,
    sel_local_y: i32,
    sel_w: i32,
    sel_h: i32,
    position: KeyOverlayPosition,
) -> (i32, i32, i32, i32) {
    let sel_w = sel_w.max(64);
    let sel_h = sel_h.max(48);
    let max_inner_w = (sel_w - 24).max(sel_w.min(160));
    let logical_w = max_inner_w.clamp(160.min(sel_w), 620);
    let logical_h = (INPUT_OVERLAY_LOGICAL_HEIGHT as i32).min(sel_h);
    let inset_x = 12.min(((sel_w - logical_w) / 2).max(0));
    let inset_y = 14.min((sel_h - logical_h).max(0));

    let margin_left = match position {
        KeyOverlayPosition::BottomLeft => sel_local_x + inset_x,
        KeyOverlayPosition::BottomCenter => sel_local_x + (sel_w - logical_w) / 2,
        KeyOverlayPosition::BottomRight => sel_local_x + sel_w - logical_w - inset_x,
    }
    .max(0);
    let margin_top = (sel_local_y + sel_h - logical_h - inset_y)
        .max(sel_local_y)
        .max(0);
    (margin_left, margin_top, logical_w, logical_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_builds_modifier_chords_repeat_counts_mouse_and_fade() {
        let mut tracker = InputStateTracker::new(KeyOverlayPosition::BottomCenter);
        let t0 = Instant::now();

        // Ctrl + Shift + P chord
        tracker.handle(InputSignal::KeyPress(29), t0);
        tracker.handle(InputSignal::KeyPress(42), t0 + Duration::from_millis(10));
        tracker.handle(InputSignal::KeyPress(25), t0 + Duration::from_millis(20));

        let f1 = tracker.build_frame(t0 + Duration::from_millis(25));
        assert_eq!(f1.opacity, 1.0);
        assert_eq!(
            f1.keycaps
                .iter()
                .map(|k| (k.label.as_str(), k.active, k.join_plus_after))
                .collect::<Vec<_>>(),
            vec![
                ("Ctrl", true, true),
                ("Shift", true, true),
                ("P", true, false),
            ]
        );

        let t_rel = t0 + Duration::from_millis(100);
        tracker.handle(InputSignal::KeyRelease(25), t_rel);
        tracker.handle(InputSignal::KeyRelease(42), t_rel);
        tracker.handle(InputSignal::KeyRelease(29), t_rel);

        let f_hold = tracker.build_frame(t_rel + Duration::from_millis(500));
        assert_eq!(f_hold.opacity, 1.0);
        assert_eq!(f_hold.keycaps.len(), 3);
        assert!(f_hold.keycaps.iter().all(|k| !k.active));

        let f_mid_fade = tracker.build_frame(t_rel + HOLD_DURATION + Duration::from_millis(175));
        assert!(f_mid_fade.opacity > 0.35 && f_mid_fade.opacity < 0.65);

        let f_gone =
            tracker.build_frame(t_rel + HOLD_DURATION + FADE_DURATION + Duration::from_millis(50));
        assert_eq!(f_gone.opacity, 0.0);
        assert!(f_gone.keycaps.is_empty());

        let t2 = t_rel + Duration::from_secs(3);
        tracker.handle(InputSignal::KeyPress(14), t2);
        tracker.handle(InputSignal::KeyRelease(14), t2 + Duration::from_millis(20));
        tracker.handle(InputSignal::KeyPress(14), t2 + Duration::from_millis(80));
        tracker.handle(InputSignal::KeyRelease(14), t2 + Duration::from_millis(100));
        tracker.handle(
            InputSignal::MousePress(MouseButtonKind::Left),
            t2 + Duration::from_millis(120),
        );
        tracker.handle(
            InputSignal::MouseScroll(MouseScrollDir::Up),
            t2 + Duration::from_millis(140),
        );

        let f_mix = tracker.build_frame(t2 + Duration::from_millis(150));
        assert_eq!(f_mix.keycaps.len(), 1);
        assert_eq!(f_mix.keycaps[0].label, "⌫");
        assert_eq!(f_mix.keycaps[0].count, 2);
        let mouse = f_mix.mouse.expect("mouse active");
        assert!(mouse.left);
        assert_eq!(mouse.scroll, Some(MouseScrollDir::Up));
    }

    #[test]
    fn compute_overlay_box_stays_inside_selection_for_all_alignments() {
        let (lx, ty, w, h) =
            compute_overlay_box(100, 200, 800, 500, KeyOverlayPosition::BottomCenter);
        assert!(lx >= 100 && lx + w <= 900);
        assert!(ty >= 200 && ty + h <= 700);

        let (lx_l, _, w_l, _) =
            compute_overlay_box(100, 200, 800, 500, KeyOverlayPosition::BottomLeft);
        let (lx_r, _, w_r, _) =
            compute_overlay_box(100, 200, 800, 500, KeyOverlayPosition::BottomRight);
        assert!(lx_l < lx && lx < lx_r);
        assert_eq!(w_l, w_r);
        assert!(lx_r + w_r <= 900);
    }
}
