//! Screen recording engine: FFmpeg plan construction and the live session controller.

pub mod plan;
pub mod session;

pub use plan::{
    DEFAULT_WEBCAM_MARGIN, FfmpegPlan, PlanError, RecordRequest, ResolvedCodec, WebcamOverlay, build_plan,
    overlay_xy, webcam_width, x11grab_input,
};
pub use session::{
    RecorderState, RecordingSession, RecordingStatus, RecordingSummary, assemble_segments, concat_escape,
    concat_segments,
};
