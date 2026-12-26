use crate::{Generation, Message, Messages, Position, Receipt, Retired, Sequence, Session, Worker};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The wire format has no extra envelope or success tag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(remote = "Self", untagged, deny_unknown_fields)]
pub enum Reply {
    Published {
        seq: Sequence,
    },
    Opened {
        session: Session,
        cursor: Position,
    },
    Empty {
        messages: [Message; 0],
        receipt: (),
    },
    Page {
        messages: Messages,
        receipt: Receipt,
    },
    Acknowledged {
        cursor: Position,
    },
    Retired {
        retired: Retired,
    },
    Snapshot {
        messages: Vec<Message>,
        floor: Position,
        tail: Position,
    },
    Compacted {
        floor: Position,
        tail: Position,
    },
    Work(WorkState),
    Error(Failure),
}

object_only!(Reply);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkState {
    Available {},
    Claimed {
        worker: Worker,
        generation: Generation,
        #[schemars(extend("maximum" = u64::MAX))]
        expires_at_ms: u64,
    },
    Completed {
        worker: Worker,
        generation: Generation,
    },
}

// Empty struct variants keep unknown fields invalid, including on errors.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "error", rename_all = "snake_case", deny_unknown_fields)]
pub enum Failure {
    InvalidRequest {},
    KeyConflict {},
    ReaderExists {},
    UnknownReader {},
    StaleSession {},
    PagePending {},
    StaleReceipt {},
    CursorExpired { floor: Position, tail: Position },
    CursorAhead { floor: Position, tail: Position },
    UnknownMessage {},
    NotWork {},
    Busy {},
    AlreadyCompleted {},
    StaleClaim {},
}
