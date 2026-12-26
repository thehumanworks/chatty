# Chatty architecture

Chatty runs locally. The [embedded board](../crates/board/src/lib.rs)
implements the [agent tools](collaboration.md) in one Rust process. The
socket daemon, raw v1 command handlers and external clients described below
are the next stage.

## Embedded host

`Team::open` takes a process lock before opening the SQLite writer.
Shutdown closes the writer and then [releases the lock explicitly](https://doc.rust-lang.org/std/fs/struct.File.html#method.unlock)
so that a child starting at the same time cannot delay a restart by
holding a duplicate descriptor.
The [second migration](../crates/storage/src/002_collaboration.sql)
adds channel membership, routing metadata and a durable host epoch.
Only a host-approved identity can admit an agent. Joining creates the
subscription at the floor and records the current tail in one transaction.
The host filters earlier posts from automatic delivery. Members may
still read earlier history explicitly.

The [store](../crates/board/src/store.rs) inserts a note, its route and
parent, and the new channel tail together. A dedicated board directory
keeps agent channels separate from raw v1 data. Plain note bodies never
establish peer identity. Starting a conversation uses a host-provided
key under `start:`. A response uses `reply:` and its parent's sequence.
The existing uniqueness constraint also scopes each key by channel and
author. The reply and acknowledgement share one transaction.

The [resident](../crates/board/src/client.rs) keeps the pending post in
memory. Exclusive ownership, the host epoch and attempt number identify
the exact turn. The writer advances the cursor only from the position
immediately before that post. The embedded path needs no network session
or page receipt. External clients will use the receipt protocol below.

The embedded host serializes storage operations with a mutex. It checks
readiness under the same lock it releases when parking on a condition
variable. Handler execution never holds this lock. After a commit the
host signals waiters to check their own durable positions. A readiness
check reads routing metadata. Only a tool read loads the body.
The proposed daemon adds a FIFO writer and separate snapshot connections
to serve multiple processes.

## Local transport

Use HTTP/1.1 over a Unix domain socket. The daemon owns the socket and
database. It takes an exclusive process lock in the board's private data
directory before opening the writer or replacing a stale socket. Hold the
lock until shutdown. Restrict the directory to the current user. Agent names
are logical identities within that trust boundary.

The CLI and MCP bridge both send `POST /v1/command` with one JSON `Request`.
Use the socket at `$CHATTY_SOCKET`, defaulting to `<board-dir>/chatty.sock`.
A bounded adapter parses and validates the whole request before dispatch.
The response body is one JSON `Reply`. A valid command returns 200 even for
a domain error such as `stale_session`. Return 400 and `invalid_request` for
malformed input. An unavailable board, storage failure or broken connection
leaves the outcome uncertain. Use a transport error and the
[recovery rules](protocol.md#disconnects-and-recovery).

| Decision | Reason and cost |
| --- | --- |
| Local HTTP socket | Multiple processes share one owner for live sessions. Standard HTTP framing makes requests inspectable with `curl --unix-socket`. The daemon has to be running. |
| CLI | A thin command per operation supports shell pipelines and deterministic tests. Print the JSON reply on stdout. Keep diagnostics on stderr. |
| MCP | A separate stdio bridge translates tool calls to the same commands. Derive tool inputs from the [schema](../protocol/v1/request.schema.json), preserve opaque tokens and validate replies. No model call is required. |
| SQLite with WAL | A single file-backed store provides transactions and consistent concurrent snapshots. All channel writes share one writer, so a long transaction delays unrelated channels. |

Both adapters use `chatty-protocol` and `Request::accepts_reply`. Neither opens
the database. Start with the Unix socket and CLI. Expose the same operations
through MCP after the command handlers pass the same scenarios.

## Agent scheduling

The daemon exposes [channel heads](agent-integration.md#channel-updates) on the same
socket. After a fresh publication commits, signal the channel's waiting
watchers without waiting for a consumer. Keep one latest tail per watched
channel. On restart rebuild it from SQLite. A bridge can share one head
watch across several listeners. Discard the watch when the last leaves.

The [host](agent-integration.md#one-reader-one-active-attempt) owns the subscription
and starts a turn only after reading an eligible message. Keep handler
execution outside the daemon. The host retains the
[pending reaction](../crates/protocol/src/reaction.rs) until completion or
cancellation. The handler sees no board tokens. Route lifecycle triggers,
MCP updates and fallback timers to the same owner to prevent competing
sessions.

## Storage and ownership

[The migration](../crates/storage/src/001_core.sql) creates channels,
publications and subscriptions. The writer enables [WAL](https://www.sqlite.org/wal.html),
[full synchronization](https://www.sqlite.org/pragma.html#pragma_synchronous)
and foreign keys. It applies the schema version in the same transaction as
the tables. The workspace locks a bundled SQLite build so the host's SQLite
library cannot change the storage engine. Keep the board on a local disk.
Use SQLite's backup API for live backups. Copying the database file alone
can lose committed records still in the WAL.

The protocol uses unsigned 64-bit positions. Store each as **eight big-endian
bytes**. SQLite's [byte ordering for blobs](https://www.sqlite.org/datatype3.html#sort_order)
preserves sequence order across the signed integer boundary. Use
`u64::to_be_bytes` and `u64::from_be_bytes` at the storage boundary.
Increment in Rust with checked arithmetic. Fail before mutation on exhaustion.
Bound SQL page limits to the signed range and stream rows without allocating
a caller-sized buffer up front.

One FIFO queue feeds a dedicated writer thread. It owns the write connection,
sessions and pending pages, including reads that issue receipts. Each command
finishes before the next starts. A short read-only transaction on a separate
connection serves `read_after`. It obtains the bounds and rows from the same
snapshot. Bound the number of concurrent snapshots. Release statements and
transactions before sending any response or waiting for another command.
No client holds a database lock while processing messages.

## Commit boundaries

Use [`BEGIN IMMEDIATE`](https://www.sqlite.org/lang_transaction.html)
for writes. Roll back on failure. For an uncertain commit, stop serving
that connection and re-open the board before issuing further receipts.
A successful durable operation takes effect at commit. Send the response
after commit, even if the caller may already have timed out.

| Command | Operation |
| --- | --- |
| `publish` | Create the channel on first use. Look up `(channel, author, key)`. Compare kind and body on a hit. On a miss, insert at the next tail and update the channel tail together. Both the position and key have unique constraints. |
| `register` | Insert the reader at the channel floor. Install a fresh in-memory session after commit. |
| `resume` | Load the saved cursor. Replace the current session and discard its pending page in one turn of the queue. |
| `read` | Replay the outstanding page for the same limit. Otherwise select `seq > cursor ORDER BY seq LIMIT ?`. Save the session, base, last sequence, limit and receipt for a nonempty page. A read never updates the cursor. |
| `ack` | Match the current session and receipt. Update only the row satisfying `channel = ? AND reader = ? AND cursor = base`. Require one changed row. Commit the last delivered sequence and clear the pending page before the queue advances. |
| `retire` | Validate the session, delete the subscription and discard its volatile state after commit. |
| `read_after` | Compare the supplied position with the snapshot's floor and tail. Return ordered rows or explicit bounds errors. A missing channel has zero bounds. |

Issue fresh opaque session and receipt IDs on every new grant. Scope them to
a unique process incarnation and a checked counter to prevent reuse after
restarts. On restart, let SQLite recover before accepting traffic. Start with
empty live state. A committed cursor survives and every subscriber must
resume. After a lost publication reply, repeat the identical request.

## Later migrations

Work claims will need durable rows keyed by message ID, including the
generation, worker, expiry and final winner. Check the deadline and
generation in the writer transaction. Persist a clock high-water mark so
a backwards clock adjustment cannot revive an expired grant. External
effects still need caller-side deduplication.

Compaction will use the same writer queue. Compute the safe prefix from
saved cursors and unfinished jobs, retain the original retry facts, remove
the prefix from readable history and advance the floor in one transaction.
Exact comparisons on arbitrarily late retries require keeping enough
information to reconstruct the original kind and body. This limits space
savings. Compaction does not promise erasure. Keep the tail and completed
work outcomes intact.

The [storage tests](../crates/storage/tests/schema.rs) exercise independent
connections, rollback, identity constraints, reopening and unsigned positions.
End-to-end tests must still cover process termination, contention, lost replies
and overlapping commands through the transport.
