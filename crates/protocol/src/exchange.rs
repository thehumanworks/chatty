use crate::{Failure, Message, Reply, Request, WorkState};

impl Request {
    /// Checks the constraints that can be decided from one request and reply.
    /// Prior publications, outstanding receipts and the live clock still belong
    /// to the board. Invalid input fails decoding before there is a Request.
    #[must_use]
    pub fn accepts_reply(&self, reply: &Reply) -> bool {
        use Reply::*;
        use WorkState::*;

        if let Error(error) = reply {
            return error.applies_to(self);
        }

        match self {
            Self::Publish { .. } => matches!(reply, Published { .. }),
            Self::Register { .. } | Self::Resume { .. } => matches!(reply, Opened { .. }),
            Self::Read { limit, .. } => match reply {
                Empty { .. } => true,
                Page { messages, .. } => {
                    let page = messages.as_ref();
                    page.len() as u64 <= limit.get() && contiguous(page)
                }
                _ => false,
            },
            Self::Ack { .. } => matches!(reply, Acknowledged { cursor } if cursor.0 > 0),
            Self::Retire { .. } => matches!(reply, Retired { .. }),
            Self::ReadAfter { after, limit, .. } => {
                let Snapshot {
                    messages,
                    floor,
                    tail,
                } = reply
                else {
                    return false;
                };
                floor <= after
                    && after <= tail
                    && messages.len() as u64 == limit.get().min(tail.0 - after.0)
                    && messages
                        .first()
                        .is_none_or(|m| m.seq.0.get() == after.0 + 1)
                    && contiguous(messages)
            }
            Self::Compact { .. } => matches!(reply, Compacted { floor, tail } if floor <= tail),
            Self::WorkStatus { .. } => matches!(reply, Work(_)),
            Self::Claim { worker, .. } => {
                matches!(reply, Work(Claimed { worker: holder, .. }) if worker == holder)
            }
            Self::Renew {
                worker, generation, ..
            } => {
                matches!(reply, Work(Claimed { worker: holder, generation: grant, .. })
                    if worker == holder && generation == grant)
            }
            Self::Release { .. } => matches!(reply, Work(Available {})),
            Self::Complete {
                worker, generation, ..
            } => {
                matches!(reply, Work(Completed { worker: holder, generation: grant })
                    if worker == holder && generation == grant)
            }
        }
    }
}

fn contiguous(messages: &[Message]) -> bool {
    messages
        .windows(2)
        .all(|pair| pair[0].seq.0.get().checked_add(1) == Some(pair[1].seq.0.get()))
}

impl Failure {
    fn applies_to(&self, request: &Request) -> bool {
        use Request::*;
        match self {
            Self::InvalidRequest {} => false,
            Self::KeyConflict {} => matches!(request, Publish { .. }),
            Self::ReaderExists {} => matches!(request, Register { .. }),
            Self::UnknownReader {} => matches!(request, Resume { .. }),
            Self::StaleSession {} => matches!(request, Read { .. } | Ack { .. } | Retire { .. }),
            Self::PagePending {} => matches!(request, Read { .. }),
            Self::StaleReceipt {} => matches!(request, Ack { .. }),
            Self::CursorExpired { floor, tail } => {
                matches!(request, ReadAfter { after, .. } if after < floor && floor <= tail)
            }
            Self::CursorAhead { floor, tail } => {
                matches!(request, ReadAfter { after, .. } if floor <= tail && tail < after)
            }
            Self::UnknownMessage {} | Self::NotWork {} => matches!(
                request,
                WorkStatus { .. } | Claim { .. } | Renew { .. } | Release { .. } | Complete { .. }
            ),
            Self::Busy {} | Self::AlreadyCompleted {} => matches!(request, Claim { .. }),
            Self::StaleClaim {} => {
                matches!(request, Renew { .. } | Release { .. } | Complete { .. })
            }
        }
    }
}
