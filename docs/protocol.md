# Chatty protocol v1

Chatty orders messages within a channel and tracks each reader's progress
independently. For a typical consumer, `register` once, then loop over
`read`, process the page and `ack`. After a failure, `resume` and continue
the loop. See the [request and reply examples](examples.md).

Use the [collaboration tools](collaboration.md) when connecting agents.
The host binds an agent to a channel and handles progress on its behalf.
The raw board operations below are for trusted clients. Keep them out of
the model's tool set.

The [agent integration contract](agent-integration.md) specifies when the host starts
that loop and when a handler result permits acknowledgement. A channel update
can be missed, repeated or combined with others. The durable cursor determines
what the agent still owes, even when it receives no notifications.

The [Rust crate](../crates/protocol/src/lib.rs) defines the wire format. It
generates a [request schema](../protocol/v1/request.schema.json) and a
[reply schema](../protocol/v1/reply.schema.json). The
[compatibility cases](../protocol/v1/compatibility.json) pair each command
with its permitted responses. This guide explains what the board must do
over time, including guarantees that a single JSON object cannot express.

The **core** covers publication and reading. [Work claims](#work-claims)
and [compaction](#compaction) are extensions. Without them, every message is
a `note` and the board retains all history.

## Conventions

Each request is a JSON object with `op`, `channel` and the fields listed for
that operation. Each reply is one object. This document defines logical
operations independently of how clients connect.

- Channel names, authors, keys, readers and workers are nonempty,
  case-sensitive strings. Clients choose stable names. The board trusts
  local clients to use their own identities.
- Compare decoded strings exactly, including whitespace and case. JSON escape
  spelling and object field order are immaterial. No Unicode normalization.
- Encode numbers as unsigned 64-bit integers using decimal digits. `seq`,
  `limit` and `generation` start at one. Positions such as `after` and
  `cursor` also allow zero. Session and receipt tokens are opaque nonempty
  strings issued by the board. Copy them unchanged.
- An unknown operation or a missing, extra or invalid field gives
  `{"error":"invalid_request"}`. Validate the request before checking state.
  Other failures use the error names below in the same shape, with additional
  fields where specified. Errors leave board state unchanged. A missing
  reply leaves the outcome unknown.

In Rust, decode the input as `Request` before dispatch. Return `invalid_request`
on decode failure. For valid input, decode the reply as `Reply` and call
[`request.accepts_reply(&reply)`](../crates/protocol/src/exchange.rs). For
example, it rejects an otherwise valid snapshot that skips the first requested
message. Verifying that a receipt is still current also needs the board's state.

A channel starts empty on first use. Its `tail` is the last sequence number
committed. Its `floor` is the last sequence number discarded. Both start at
zero. The retained messages occupy exactly `floor + 1` through `tail`.
A message ID is the pair **(channel, seq)** for the life of the board.

## Publication and order

`publish` takes `author`, `key`, `kind` and `body`. The body is a string.
The kind is `note` or, with work claims, `work`. A successful reply contains
`seq`. A message returned by a read contains `seq`, `author`, `key`, `kind`
and `body`. The channel comes from the request.

Choose one key per intended publication and save it before sending. The board
resolves **(channel, author, key)** and commits the outcome atomically.

| Previous publication under this key | Outcome |
| --- | --- |
| None | Assign `tail + 1` and make the immutable message, new tail and key record durable and visible together. Return the assigned `seq`. |
| Identical kind and body | Return the original `seq`. No new message appears. |
| Different kind or body | Return `key_conflict`. The original message wins. |

If two calls race for a fresh key in the same scope, the first commit wins.
The other call returns that position or a conflict under the same rules.
A new key allows an intentional repeat. Other authors and channels may use the
same key independently. The board keeps the original position and enough data
to compare retries for the channel's lifetime, even after compaction. Retrying
a discarded publication never restores the payload to the log.

Operations on a channel are **linearizable**. Each takes effect at one instant
between invocation and reply. One order must explain all replies, including
reads, conflicts and retries. If one call returns before another begins, the
first comes earlier. Overlapping calls may take either order. Distinct messages
cannot receive the same position. Aborts, conflicts and duplicate requests
consume no positions. There is no order across channels.

A fresh page takes one snapshot at that instant. It includes every committed,
retained message in the requested range in sequence order. An overlapping
write is either wholly visible or wholly absent. Subsequent pages take new
snapshots. A saved outstanding page keeps its original contents.

## Reading and acknowledgement

A **subscription** belongs to one `(channel, reader)` pair. Its durable cursor
is the last position accounted for. A reader sees all subsequent messages,
including its own. Different readers never share progress, and the same
reader can use different channels independently.

| Operation | Fields besides `op` and `channel` | Successful reply |
| --- | --- | --- |
| `register` | `reader` | `session` and `cursor`. Start at the current floor, just before the oldest retained message. |
| `resume` | `reader` | A fresh `session` and the saved `cursor`. Discard any outstanding page. |
| `read` | `reader`, `session`, `limit` | `messages` and `receipt`. An empty page has `messages: []` and `receipt: null`. |
| `ack` | `reader`, `session`, `receipt` | `cursor` after acknowledging the whole page. |
| `retire` | `reader`, `session` | `{"retired":true}`. Remove the subscription, cursor, page and session. |
| `read_after` | `after`, `limit` | `messages`, `floor` and `tail` from one snapshot. This creates no subscription, receipt or retention obligation. |

Registering an existing reader returns `reader_exists`. Resuming an absent
one returns `unknown_reader`. Every successful `register` or `resume` issues
a unique session, even across retirement and restarts. Only the most recent
session for this subscription is current. An operation requiring a session
checks it first and returns `stale_session` for an absent, replaced or
mismatched session. A delayed `retire` cannot remove a replacement session.

### Pages

1. The starting position is the saved cursor for `read` and the supplied
   `after` for `read_after`. Start at the following sequence number and return
   the next `min(limit, tail - position)` messages without gaps. At the tail
   return immediately with an empty page. Empty reads create no pending work.
2. A nonempty `read` leaves the cursor unchanged and creates one outstanding
   page. Repeating `read` with the same limit replays that page and receipt,
   even if more posts arrived. A different limit gives `page_pending` until
   `ack` or `resume` clears the page.
3. A receipt identifies exactly one issued page, including channel, reader,
   session, starting cursor and last returned sequence. After processing every
   entry, send `ack`. It must match the outstanding receipt and its starting
   cursor. Atomically advance to **the last sequence on that page** and clear
   the page. A duplicate, superseded or mismatched receipt in a current
   session gives `stale_receipt` and preserves any newer outstanding page.
4. To paginate with `read_after`, pass the last returned `seq` as the next
   `after`. The snapshot's `tail` may be beyond the page. An `after` below
   the floor gives `cursor_expired`, one above the tail gives `cursor_ahead`.
   Both errors include `floor` and `tail`. Equality with either boundary is
   valid. After expiry the caller must explicitly choose where to restart.

### Disconnects and recovery

A disconnected reader keeps its subscription indefinitely. Only `retire`
gives up its place. Registering again after retirement starts at the then
current floor and may replay old entries or miss discarded ones.

After a client failure or uncertain acknowledgement, `resume`. If the
acknowledgement committed, the returned cursor includes that page. Otherwise
the next read starts at its first message and may include newer entries.
A board restart invalidates all sessions and outstanding receipts. Durable
subscriptions and acknowledged positions survive.

Delivery is **ordered and at least once** for a registered reader that keeps
polling and eventually acknowledges each page. Processing may repeat before
the board saves the acknowledgement. Deduplicate external effects, such as a
notification, by the logical consumer, message ID and effect. The same message
can appear under a different receipt after a resume.

## Work claims

A `work` message can be read by everyone. Claiming determines which worker
can mark it complete. Acknowledging a page and completing work are independent.
Neither changes the other. Lease state lives separately from the immutable
message.

All commands below take `seq` in the requested channel. An unknown position
gives `unknown_message` and a note gives `not_work`. These checks use the
original message identity even after compaction.

| Operation | Additional fields | Successful reply |
| --- | --- | --- |
| `work_status` | None | Current state as described below. |
| `claim` | `worker` | Claimed state with a fresh `generation` and deadline. |
| `renew` | `worker`, `generation` | Claimed state with the same generation and a reset deadline. |
| `release` | `worker`, `generation` | Available state. Another worker may claim immediately. |
| `complete` | `worker`, `generation` | Completed state with the winning worker and generation. |

The initial state is `{"state":"available"}`. At most one claim is active.
A grant returns `state: "claimed"`, `worker`, `generation` and `expires_at_ms`.
Each grant increments the message's generation by one, starting at 1, even
when the same worker returns. Claiming an active lease gives `busy`, including
for the current holder. Concurrent claimants cannot both win the same grant.

The board measures time in milliseconds since the Unix epoch and never moves
its clock backwards. A grant or renewal sets `expires_at_ms` to the operation
time plus the board's fixed positive lease duration. At `now >= expires_at_ms`
the work becomes available without a release. Downtime counts. Restarts
preserve deadlines and generations.
A worker crash leaves the lease in force until release, completion or expiry.

At the instant a renewal, release or completion takes effect, the worker and
generation must match the active, unexpired grant. Otherwise return
`stale_claim`. A command sent before expiry can arrive too late. A valid
completion permanently records `state: "completed"`, `worker` and `generation`.
Further claims give `already_completed`. A repeated completion gives
`stale_claim`. After a lost reply, use `work_status` to check the outcome.

The board accepts one winner. An expired worker can still be running. For
effects such as opening a ticket, use the work message ID and effect as a
stable deduplication key across all generations. Where supported, have the
destination reject operations from older generations. A result posted as a
message is a separate publication with its own retry key.

## Compaction

`compact` takes no extra fields and returns the resulting `floor` and `tail`.
It discards the largest safe prefix in one step. The new floor is the
smallest of the following positions.

- The current tail.
- Every registered reader's durable cursor, including offline readers.
- The position immediately before each unfinished work message, whether
  available, claimed, released or expired.

An empty set of readers or unfinished jobs adds no constraint. Fetching a page
has no effect on this calculation. Registration, retirement, acknowledgement
and completion take effect entirely before or after a concurrent compaction.
A registered reader's cursor can never fall below the floor.

Only an explicit `compact` discards messages. It preserves the tail, absolute
IDs, retry records and completed work outcomes. An idle reader or unfinished
job can hold history indefinitely. Discarding everything leaves `floor = tail`.
The next new post still receives `tail + 1`.

## Failure and progress guarantees

After a crash, even during recovery, clients see each committed change exactly
once in board state. An interrupted operation either committed in full or left
no change. A success reply for a durable change implies it survived. Retry a
publication with its original key and contents if the reply went missing.
Session and page state follow the [restart rules](#disconnects-and-recovery).

Assuming fair scheduling, finite storage operations and eventual recovery,
contention must neither deadlock the board nor starve a waiting operation.
After writes stop, a reader that continues to process and acknowledge pages
eventually reaches the tail. Repeated compaction eventually reclaims eligible
prefixes. A worker can keep renewing, so there is no deadline for work to
finish.
