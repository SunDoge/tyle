use super::*;
#[derive(Debug, PartialEq, Eq, Clone, Copy, snafu::Snafu)]
pub enum Trap {
    UnknownFunction,
    SignatureMismatch,
    OutOfFuel,
    SlotLimit,
    StackLimit,
    TaskLimit,
    DeferLimit,
    WouldBlock,
    DivisionByZero,
    Overflow,
    InvalidVariant,
    InvalidHandle,
    HeapLimit,
    AtomLimit,
    PermissionDenied,
    Bounds,
    Decode,
    HostError,
    OutOfMemory,
    Deadlock,
    ChannelClosed,
    Cancelled,
}
impl Trap {
    /// Stable diagnostic identifier shared by the CLI and language bindings.
    pub fn code(self) -> &'static str {
        match self {
            Trap::OutOfFuel => "T001",
            Trap::StackLimit => "T002",
            Trap::SlotLimit => "T003",
            Trap::SignatureMismatch => "T004",
            Trap::UnknownFunction => "T005",
            Trap::DivisionByZero => "T006",
            Trap::InvalidVariant => "T008",
            Trap::HeapLimit => "T009",
            Trap::AtomLimit => "T010",
            Trap::InvalidHandle => "T011",
            Trap::Bounds => "T012",
            Trap::PermissionDenied => "T013",
            Trap::Decode => "T014",
            Trap::WouldBlock => "T018",
            Trap::TaskLimit => "T017",
            Trap::DeferLimit => "T019",
            Trap::OutOfMemory => "T016",
            Trap::HostError => "T015",
            Trap::Deadlock => "T020",
            Trap::ChannelClosed => "T021",
            Trap::Cancelled => "T022",
            Trap::Overflow => "T007",
        }
    }
}
#[derive(Debug, PartialEq, Eq, Clone, Copy, snafu::Snafu)]
#[snafu(display("{trap} at bytes {}..{}", span.start, span.end))]
pub struct Failure {
    #[snafu(source)]
    pub trap: Trap,
    pub span: Span,
}
