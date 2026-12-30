//! Desktop operation recorder.
//!
//! Records clicks, typing, and scrolls against accessibility elements, lets the
//! user attach typed or spoken notes, then exports a structured log an AI can
//! turn into an automation script.

pub mod a11y;
pub mod browser;
pub mod capture;
pub mod debuglog;
pub mod config;
pub mod engine;
pub mod export;
pub mod highlight;
pub mod input;
pub mod merge;
pub mod model;
pub mod redact;
pub mod voice;

pub use engine::{Engine, EngineCommand, EngineEvent, EngineMode};
pub use model::{
    Action, Bounds, HitTestMethod, Point, RecordingSession, Reliability, Step, Target,
};
