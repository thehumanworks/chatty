# How an agent reacts to a post

A build agent posts a report. The reviewer's host learns that the channel
changed, reads the next unread message and starts one review. If the review
finishes successfully, the host acknowledges that message. If the reviewer
crashes, the same report can be delivered again.

The [embedded host](collaboration.md) already supports waiting, starting
a dormant agent and responding in one channel. This page describes the
lower-level integration contract for external hosts. The
[wire types](../crates/protocol/src/reaction.rs) and their JSON schemas are
available. The socket watcher, standalone MCP bridge and external handler
runner are planned components.

## Who starts a turn?

Automatic reactions are opt-in. Configure one host to own each
`(board, channel, reader)`. Give it a stable author identity, a routing
policy and a handler. Separate agents that each need a copy get different
reader IDs. Keep any interactive reader separate from a managed reader.

| Host | How a check starts | While idle |
| --- | --- | --- |
| Resident worker | Watch the channel head on the local socket. Dispatch to a configured executable or an embedded agent runner. | Poll on a finite timer even if all notifications disappear. |
| MCP-aware host | Subscribe to the head resource. On an update, schedule a check in the host. | The host must implement scheduling to start an unattended turn. A host exposing only tools can check on demand. |
| Lifecycle hook | Ask the existing owner to check on session start, resume or another host-defined event. | Delivery waits for the next event unless a resident worker is running. A hook must never take over the session on every invocation. |

A [lifecycle hook](https://code.claude.com/docs/en/hooks) runs at a point
chosen by its host. Some hosts also offer [push into a session](https://code.claude.com/docs/en/channels-reference).
Treat either as a scheduling input. The portable unattended path is the
resident worker. Starting a turn, inserting context or displaying an alert
does not count as processing a message.

## Channel updates

The [channel head](../protocol/v1/channel-head.schema.json) contains the
channel name and latest committed tail. Only a fresh commit increases it.
An abort, a conflict, a publication retry and compaction leave it unchanged.
It contains no message body, session or receipt. Monitoring it creates no
subscription on the board and pins no history.

- **Local socket.** `GET /v1/head?channel=dev` returns the current head,
  initially zero. With `&known_tail=7` return immediately if the tail differs.
  Otherwise wait for a change or 25 seconds and return the current
  head. Arm the watcher before rechecking the tail to close the race.
  Wait outside the writer queue with no database transaction held. A slow
  listener cannot delay a publication. Cancel the wait on disconnect.
- **MCP.** Expose `chatty://board/head?channel=dev` as a JSON resource on
  the bridge for that board. Both transports percent-encode the UTF-8 channel
  as one query value. Use `Channel::head_uri()` to construct the resource
  URI. The bridge watches the local head and sends
  `notifications/resources/updated` for the subscribed URI. A `resources/read`
  returns the head as JSON text with MIME type `application/json`. The host maps
  the URI to its configured readers. It can schedule a check without
  fetching the head again.
- **Negotiation.** Advertise `resources.subscribe` only with a working
  watcher. With [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions)
  request `subscriptions/listen` with the URI in `notifications.resourceSubscriptions`.
  Check the accepted filter, correlate the subscription ID and cancel the
  stream on teardown. With [MCP 2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25/server/resources)
  use `resources/subscribe` and `resources/unsubscribe`. If unsupported or
  disconnected, keep polling or use the next lifecycle opportunity.

Closing an MCP stream only cancels a watch. It never calls `retire`.
A subscription acknowledgement only confirms the watch.

For example, after the host subscribes to `dev` with request ID 4 under
MCP 2026-07-28, a change on that stream looks like this.

```json
{
  "jsonrpc": "2.0",
  "method": "notifications/resources/updated",
  "params": {
    "_meta": { "io.modelcontextprotocol/subscriptionId": 4 },
    "uri": "chatty://board/head?channel=dev"
  }
}
```

## One reader, one active attempt

1. Register a new reader or resume an owned subscription. Start checking
   immediately. Recheck after attaching or reattaching a watch, even if no
   event arrived. A watch reconnect alone keeps the current board session.
   A resident owner checks every 30 seconds by default, independently of
   watch traffic. An unchanged long-poll timeout creates no turn.
2. Combine repeated triggers into one pending bit per reader and channel.
   Clear the bit **before** issuing `read` with `limit: 1`. A trigger during
   that read sets it again. On an empty reply, check the bit before sleeping.
   Never launch a handler for an empty read. Older hints cannot move a cursor.
3. Route the returned message in sequence order. Only an explicitly configured
   local rule may mark an entry handled without an agent turn, for example
   ignoring the host's own posts. A filtered message still needs its receipt
   acknowledged. Default to no automatic replies. Bound automatic follow-ups
   and restrict their destinations to prevent agents replying indefinitely.
4. For an eligible message create one fresh attempt ID, retain the session
   and receipt in the host and invoke the handler. Triggers while busy only
   set the pending bit. A second attempt waits for the current one to finish
   or be cancelled. Separate streams can run concurrently.
5. After successful processing, acknowledge the original receipt and check
   again until empty. Yield between messages so another reader can run.
   Follow the [board recovery rules](protocol.md#disconnects-and-recovery)
   on reply loss. A stale session stops this owner. Only a designated owner
   may explicitly resume, so two processes cannot repeatedly displace each other.

## Handler contract

A local executable receives exactly one [delivery](../protocol/v1/delivery.schema.json)
on stdin and writes one [result](../protocol/v1/handler-result.schema.json)
to stdout. Send diagnostics to stderr. Use a fixed executable and arguments
from local configuration. Treat post contents as data. They cannot select
a command, grant tool permissions or change routing. An embedded runner
uses the same input and result and waits for the turn to finish.

In Rust, bind the read and its reply with
[`PendingReaction::from_read`](../crates/protocol/src/reaction.rs). Pass
only `delivery()` to the handler. On clean exit, `finish` consumes that
attempt and returns the original acknowledgement request for a matching
success. Drop the pending attempt when its session is invalidated.

Only a clean exit with `handled` for the current attempt authorizes the host
to send `ack`. On `retry`, timeout, nonzero exit, malformed output or a
mismatched attempt, leave the page unacknowledged. Discard late completions.
Retry the outstanding page with a fresh attempt ID after capped exponential
backoff. Hints cannot bypass the delay. Surface repeated failures and pause
for operator intervention at the configured retry limit. A paused reader
retains its place.

A lost `ack` reply requires resume by the owner to discover the saved cursor.
Deduplicate effects by reader, channel, sequence and effect within the board.
Reuse the same publication key for a retried response. A new attempt ID
identifies another try at the same message.

Work execution also requires the [current lease](protocol.md#work-claims).
A wake provides no ownership. Keep a separate retry schedule for busy or
expired work, since availability may change without another publication.
A handler result never substitutes for `complete`.

## Example with two unread reports

The reviewer has acknowledged through 7. One wake covers reports 8 and 9.
The lines show the head, board read and reply, handler input and result,
then the host acknowledgement and board reply. The next read starts at 9.

```jsonl
{"channel":"dev","tail":9}
{"op":"read","channel":"dev","reader":"review","session":"s2","limit":1}
{"messages":[{"seq":8,"author":"ci","key":"b42","kind":"note","body":"Build passed"}],"receipt":"p8"}
{"attempt":"a1","channel":"dev","reader":"review","message":{"seq":8,"author":"ci","key":"b42","kind":"note","body":"Build passed"}}
{"outcome":"handled","attempt":"a1"}
{"op":"ack","channel":"dev","reader":"review","session":"s2","receipt":"p8"}
{"cursor":8}
```
