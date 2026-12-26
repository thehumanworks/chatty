//! Host integration. The board still owns sessions, receipts and progress.

use crate::{Attempt, Channel, Message, Position, Reader, Receipt, Reply, Request, Session};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

impl Channel {
    /// Resource identifier within the MCP bridge for a single board.
    pub fn head_uri(&self) -> String {
        const QUERY_VALUE: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'.')
            .remove(b'_')
            .remove(b'~');
        format!(
            "chatty://board/head?channel={}",
            utf8_percent_encode(self.as_ref(), QUERY_VALUE)
        )
    }
}

/// A committed channel position. Observing it never advances a reader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct ChannelHead {
    pub channel: Channel,
    pub tail: Position,
}
object_only!(ChannelHead);

/// One host invocation. The session and page receipt stay with the host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct Delivery {
    pub attempt: Attempt,
    pub channel: Channel,
    pub reader: Reader,
    pub message: Message,
}
object_only!(Delivery);

/// A handler reports the outcome of a specific invocation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum HandlerResult {
    Handled { attempt: Attempt },
    Retry { attempt: Attempt },
}

/// Host-only state for a single invocation. Drop on timeout or session loss.
/// A new attempt must have a fresh ID, even when replaying the same receipt.
pub struct PendingReaction {
    delivery: Delivery,
    session: Session,
    receipt: Receipt,
}

impl PendingReaction {
    /// Bind a single-message read to its original receipt after routing checks.
    pub fn from_read(read: &Request, reply: &Reply, attempt: Attempt) -> Option<Self> {
        let Request::Read {
            channel,
            reader,
            session,
            limit,
        } = read
        else {
            return None;
        };
        let Reply::Page { messages, receipt } = reply else {
            return None;
        };
        if limit.get() != 1 || !read.accepts_reply(reply) {
            return None;
        }
        Some(Self {
            delivery: Delivery {
                attempt,
                channel: channel.clone(),
                reader: reader.clone(),
                message: messages.as_ref().first()?.clone(),
            },
            session: session.clone(),
            receipt: receipt.clone(),
        })
    }

    pub fn delivery(&self) -> &Delivery {
        &self.delivery
    }

    /// Call once after a clean handler exit. The board must still validate
    /// the resulting acknowledgement against the live session and page.
    #[must_use]
    pub fn finish(self, result: HandlerResult) -> Option<Request> {
        match result {
            HandlerResult::Handled { attempt } if attempt == self.delivery.attempt => {
                Some(Request::Ack {
                    channel: self.delivery.channel,
                    reader: self.delivery.reader,
                    session: self.session,
                    receipt: self.receipt,
                })
            }
            _ => None,
        }
    }
}
