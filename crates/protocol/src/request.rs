use crate::{
    Author, Channel, Generation, Key, Kind, Position, Reader, Receipt, Sequence, Session, Worker,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

/// A single command addressed to one channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Publish {
        channel: Channel,
        author: Author,
        key: Key,
        kind: Kind,
        body: String,
    },
    Register {
        channel: Channel,
        reader: Reader,
    },
    Resume {
        channel: Channel,
        reader: Reader,
    },
    Read {
        channel: Channel,
        reader: Reader,
        session: Session,
        #[schemars(extend("maximum" = u64::MAX))]
        limit: NonZeroU64,
    },
    Ack {
        channel: Channel,
        reader: Reader,
        session: Session,
        receipt: Receipt,
    },
    Retire {
        channel: Channel,
        reader: Reader,
        session: Session,
    },
    ReadAfter {
        channel: Channel,
        after: Position,
        #[schemars(extend("maximum" = u64::MAX))]
        limit: NonZeroU64,
    },
    Compact {
        channel: Channel,
    },
    WorkStatus {
        channel: Channel,
        seq: Sequence,
    },
    Claim {
        channel: Channel,
        seq: Sequence,
        worker: Worker,
    },
    Renew {
        channel: Channel,
        seq: Sequence,
        worker: Worker,
        generation: Generation,
    },
    Release {
        channel: Channel,
        seq: Sequence,
        worker: Worker,
        generation: Generation,
    },
    Complete {
        channel: Channel,
        seq: Sequence,
        worker: Worker,
        generation: Generation,
    },
}
