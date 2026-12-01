//! Toolkit-agnostic observability: readiness milestones, debug contracts,
//! optional async debug router (feature `router`), and optional structured
//! JSONL tracing subscriber (feature `subscriber`).
//!
//! Zero GUI, renderer, windowing, or image decoder dependencies.

pub mod contract;
#[cfg(feature = "subscriber")]
pub mod logging;
pub mod milestones;
#[cfg(feature = "router")]
pub mod router;

pub use contract::{
    CapabilitySet, DebugRequest, DebugResponse, DiagnosticsReport, GuiActionRequest,
    InstanceStatusReport, ReadinessMilestones, RectBounds, ResizeUnit, ScreenshotArtifact,
    ScreenshotRequest, SemanticNode, UiTreeReport, WindowControlAction, WindowControlRequest,
    WindowGeometryReport, WindowResizeRequest,
};
pub use milestones::MilestoneTracker;

#[cfg(feature = "router")]
pub use router::{DebugRouter, GuiDebugCommand, GuiDebugReceiver};

#[cfg(feature = "subscriber")]
pub use logging::{LoggingGuard, init_jsonl_logging, latest_log_file, read_log_entries};
