pub mod control_pill;
pub mod input_overlay;
pub mod overlay;
pub mod session_hud;
pub mod voice_pill;

pub use control_pill::{ControlPillOptions, PillKind, run_control_pill};
pub use input_overlay::{
    ClickFeedbackKind, ClickRipple, CursorHighlight, CursorTrailPoint,
    INPUT_OVERLAY_LOGICAL_HEIGHT, InputOverlayFrame, KeyOverlayPosition, KeycapItem,
    MouseScrollDir, render_input_overlay_frame,
};
pub use overlay::{
    CaptureMode, CaptureMonitorOverlay, CaptureOutcome, CaptureOverlayOptions, GlobalRect,
    SnapHitFn, SnapSource, WindowCandidate, run_capture_overlay,
};
pub use session_hud::{
    HUD_PILL_H, HUD_PILL_LONGSHOT_W, HUD_PILL_PAD, HUD_PILL_RECORD_W, HudPillKind, HudPillLayout,
    HudPillState, PillHitZone, VIEWFINDER_OUTER_GAP, VIEWFINDER_OUTER_PAD, ViewfinderBorderSpec,
    compute_tight_viewfinder_box, render_hud_pill_argb8888, render_viewfinder_border_argb8888,
};
pub use slate_core::color_history::{ColorFormat, format_color};
pub use voice_pill::{
    VOICE_PILL_HEIGHT, VOICE_PILL_WIDTH, VoiceAction, VoicePhase, VoicePillOptions, VoicePillState,
    run_voice_pill,
};
