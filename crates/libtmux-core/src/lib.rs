#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "derive")]
extern crate self as libtmux_core;

mod capabilities;
mod command;
pub mod control;
#[cfg(feature = "serde")]
mod creation_wire;
/// Command results and classified errors shared by native clients.
pub mod driver;
mod environment_value;
mod error;
#[path = "formats/catalog.rs"]
mod format_catalog;
#[doc(hidden)]
pub mod formats;
mod framed;
pub mod hooks;
pub mod layout;
mod limits;
mod new_session;
mod new_window;
mod operand;
pub mod options;
mod ordinary_capture;
mod ordinary_creation;
mod ordinary_read;
mod pane_program;
mod pane_values;
mod placement;
#[cfg(feature = "plan")]
pub mod plan;
mod program;
#[cfg(feature = "query")]
pub mod query;
mod receipt;
mod reply;
pub mod server_types;
#[doc(hidden)]
pub mod snapshot;
mod split_pane;
#[doc(hidden)]
pub mod supervision;
mod target;
mod temporary_error;
mod text;
mod version;
mod window_link;
mod window_values;
#[cfg(feature = "serde")]
mod wire_arg;

#[cfg(feature = "derive")]
pub use libtmux_macros::Filterable;

#[doc(hidden)]
#[cfg(feature = "derive")]
pub use libtmux_macros::FacadeFilterable;

pub use capabilities::{
    CapabilityDefinition, CapabilityHandling, CapabilityStatus, CapabilitySupport,
    DaemonCapabilities, EngineCapabilities, WorkaroundDefinition, WorkaroundStatus,
};
pub use command::{Command, CommandChain, CommandSummary};
pub use environment_value::EnvironmentEntry;
pub use error::{CommandKind, Effect, Error};
#[doc(inline)]
pub use formats::FormatCodecError;
pub use hooks::{IndexedHooks, ReplaceMode, SparseValues};
pub use layout::Layout;
pub use limits::{ControlClientLimits, ControlLimits, DispatchLimits, OutputLimits};
pub use new_session::NewSession;
pub use new_window::{NewWindow, WindowPlacement};
pub use operand::{Operand, OperandKind, argv_operand};
#[doc(hidden)]
pub use ordinary_capture::OrdinaryCapturePrefix;
pub use ordinary_creation::CreationNonce;
pub use ordinary_read::{OrdinaryGenerationProbe, OrdinaryPaneObservation, OrdinaryPaneProbe};
pub use pane_program::PaneProgram;
pub use pane_values::{CaptureOptions, CapturedLine, PaneExit, PaneWait};
#[doc(hidden)]
pub use placement::assignment;
pub use placement::{OptionScope, SplitDirection};
#[doc(hidden)]
pub use program::ProgramPane;
pub use program::{ProgramOutput, ProgramOutputLimits, ProgramReport, ProgramStop};
pub use receipt::{
    Capture, CreatedPane, CreatedSession, CreatedWindow, CreationKind, CreationReceipt, ObjectKey,
    ObservePane, PaneKey, SessionKey, SessionOutcome, WindowKey,
};
pub use reply::Reply;
pub use server_types::ChannelWait;
#[doc(inline)]
pub use snapshot::list::{Snapshot, SnapshotList};
#[doc(inline)]
pub use snapshot::{
    Availability, ClientSnapshot, PaneProgressState, PaneSnapshot, SessionSnapshot, WindowSnapshot,
};
#[cfg(feature = "query")]
#[doc(inline)]
pub use snapshot::{ClientFields, PaneFields, SessionFields, WindowFields};
pub use split_pane::{PaneSize, SplitPane};
pub use target::{
    IdParseError, PaneId, PaneTarget, ServerGeneration, ServerIdentity, SessionId, SessionName,
    SessionNameError, SessionTarget, TmuxArg, WindowId, WindowTarget, escape_format,
};
pub use temporary_error::{TemporaryServerError, TemporaryServerErrorKind};
pub use text::{DebugUnredacted, DisplayLossy, TmuxText};
pub use version::{
    OrdinaryVersionProbe, ReleaseSuffix, ReleaseVersion, TmuxVersion, VersionError, since,
};
pub use window_link::WindowLinkSnapshot;
pub use window_values::{
    JoinOptions, LayoutSpec, PaneDirection, ResizeDirection, Respawn, Rotation,
};

fn parse_number<T: std::str::FromStr>(digits: &str) -> Option<T> {
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}
