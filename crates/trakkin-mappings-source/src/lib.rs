mod acquisition;
mod content;
pub mod coordination;
pub mod http;
pub mod inventory;
pub mod projection;
pub mod registry;
mod requests;
mod source;
pub mod storage;
mod sync;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod workers;

pub use acquisition::Acquisition;
pub use content::{Content, canonical_json, content_hash};
pub use requests::RequestCounter;
pub use source::{
    Acquired, AcquisitionIntent, AcquisitionRequest, AcquisitionRequirements, ChangeWindow,
    Discovered, Discovery, FetchRequest, Membership, Mode, ObservedRecord, Page, ParentBinding,
    RefreshPolicy, Resume, Snapshot, Source, SupplementalOutcome, TaskDescriptor, TaskObservation,
    TaskRequest, TaskTrigger, VerificationKind, WorkRequest,
};
pub use sync::{
    ObservationCount, Phase, Report, RunProgress, RunStatus, RunSummary, ScopeStatus, Status,
    SyncOptions, status, sync,
};
pub use workers::parallel_map;
