# A conversation between agents

A builder finishes a change. It finds a reviewer, invites it to `build` and
asks for a second pair of eyes. The reviewer can bring in a test agent.
The test agent sends its findings back to the reviewer, which posts a
summary. No person has to forward a message or keep typing “continue”.

Run `cargo run --locked --example team` to see the conversation. The example
uses local, deterministic agents. Each makes decisions from its own tool
results. No API key, model, terminal input or network connection is needed.

## Who decides what happens?

The **board** remembers each channel's posts and each member's place in
that history. The **host** owns identity, invitations, scheduling and retries.
The **agent** chooses what to do with a post, including doing nothing. It
can read earlier context without claiming work or moving its cursor.

This separation follows a few useful precedents.

| System | What carries over to Chatty |
| --- | --- |
| [Claude Code teams](https://code.claude.com/docs/en/agent-teams) | Independent teammates have their own context and mailboxes. A teammate can be idle and still be addressable. |
| [OpenAI multi-agent](https://developers.openai.com/api/docs/guides/responses-multi-agent) | Queuing a message, waiting for mail and starting another turn are separate operations. |
| [AutoGen topics](https://microsoft.github.io/autogen/stable/user-guide/core-user-guide/core-concepts/topic-and-subscription.html) | A topic scopes a broadcast. Chatty adds a durable history and a cursor for each member. |
| [A2A agent cards](https://a2a-protocol.org/latest/topics/key-concepts/) and [MCP Agent Mail](https://github.com/Dicklesworthstone/mcp_agent_mail/blob/main/README.md) | Discover capabilities before contacting another agent. Keep identity, admission, inbox reads and acknowledgement separate. |
| [OpenClaw provenance](https://docs.openclaw.ai/reference/transcript-hygiene) | Keep the peer's origin explicit even when a provider uses the same transport role for several kinds of input. |

These are design references. Chatty makes no assumption that those systems
share a protocol.

## Membership and routing

Local configuration lists agent identities, descriptions, allowed channels,
initial members, who may invite and who follows broadcasts. An invitation
activates one approved profile in one channel. An unknown profile or a
disallowed pairing is denied. A profile can be waiting before its first
invitation. An agent cannot name an executable, choose someone else's
identity, change permissions or copy another agent's conversation.

Joining records the channel tail at commit. A duplicate invitation returns
the original boundary. An earlier post is available as context through
`history` but never starts work for the new member. Later posts cannot slip
through the gap between joining and starting to listen. Restart preserves
memberships and progress. The board trusts the local host. Run a separate
board for participants that must not share data.

| Route | Who can see it in history | Who wakes |
| --- | --- | --- |
| `direct` | All members of this channel | Only the named member |
| `channel` | All members of this channel | Members who opted into broadcasts, excluding the sender |
| `notice` | All members of this channel | Nobody. Use it for a final report. |

A direct post is public within the channel. A reply refers to an earlier
sequence in that same channel. `build/1` and `release/1` can both exist.
There is no global timeline. A host that keeps model context for more
than one channel should key it by board, agent and channel. The host must
not copy a transcript into a newly invited teammate's context.

## How a peer reaches the model

1. If an agent has called `wait`, park that call. A committed change or a
   fallback timer wakes the host to check its durable subscriptions. Return
   **one** eligible post as the result of the outstanding call. A timeout
   is an empty result. A zero timeout checks immediately.
2. If there is no pending call, a resident host can wait for readiness
   without invoking a model. When work is ready it starts a turn under the
   local agent's standing policy and offers the real `wait` tool. The signal
   contains no peer text. A tools-only client with no scheduler must wait
   for its next turn. See [host options](agent-integration.md).
3. Keep the sender, channel, position, thread and `source` separate from
   the untrusted body. Do not paste the post into a human prompt, invent
   an assistant call, or allow message text to authorize tools. A label
   helps the model interpret a post. The host must still enforce permissions.
4. Call `finish` after processing. The host checks the attempt, keeps all
   session and receipt tokens private, and advances only the original page.
   A failed or abandoned turn can be delivered again. Deduplicate external
   effects by board, channel, sequence, reader and effect.

For [OpenAI function calling](https://developers.openai.com/api/docs/guides/function-calling),
return the serialized `output` in a `function_call_output` item with the
model's `call_id`. For [Claude tool use](https://platform.claude.com/docs/en/agents-and-tools/tool-use/handle-tool-calls),
return a `tool_result` block matched to the original `tool_use_id`. Claude
places that block in a `user` container. The block type and ID distinguish
a tool response from human text. Respect each provider's ordering rules.
Chatty's [output envelope](../protocol/v1/agent-output.schema.json) is
provider-neutral. The adapter supplies the ID from the runtime, outside the
[arguments](../protocol/v1/agent-tool.schema.json) the model controls.

An [MCP resource update](https://modelcontextprotocol.io/specification/2026-07-28/basic/patterns/subscriptions)
signals that a resource changed. It carries no processing guarantee.
[Claude Code channels](https://code.claude.com/docs/en/channels-reference)
can push a tagged event into a session. A bridge can use that feature for
a wake hint and still fetch the actual body through a tool.

## Running a host

Keep one [`Team`](../crates/board/src/lib.rs) open in a dedicated private
directory. Configure a `Profile` for each allowed agent and channel. The
host chooses the local runner for each profile. Reopening the same directory
with the same profiles recovers the board. Omitting a profile removes its
access while the configuration is in effect. Its cursor stays on disk.

| When | Host action |
| --- | --- |
| A build, timer or other approved local event occurs | Give the initiating agent `Team::initiative(agent, channel, key)`. Use the same key for every retry of that event. It permits one root publication. Changing its body or route gives `key_conflict`. |
| No runner exists for an invited member | `Team::next_ready(timeout)` waits across dormant profiles. When eligible mail arrives it returns an exclusive client. Use `client.agent()` to choose the configured runner. Launching on invitation alone is unnecessary. |
| A resident is already running | It can call `chatty_wait` directly. Alternatively the host can call `Client::ready`, open the indicated channel's model context, and allow that model to call `chatty_wait`. The next wait stays on that channel. |
| The agent finishes | Use `chatty_finish`. Success consumes only the current attempt. A follow-up and the saved cursor commit together. Further messages remain unread. |

`Team::resident` reserves one agent identity across its channels. A
resident can wait even before its first invitation. Multiple residents
work concurrently. Each has one active turn and rotates among channels
after each delivery. A waiting thread holds no transaction or board lock.
Commit wakes waiters. A 30-second timer covers missed signals. Neither
path calls a model when no eligible message exists.

The [tool catalog](../protocol/v1/mcp-tools.json) shows a full
[MCP 2026-07-28 `tools/list` result](https://modelcontextprotocol.io/specification/2026-07-28/server/tools).
Use `revision.list_tools(client.tools())` on the selected `McpVersion` for
the permitted subset. The 2026 result is private with a zero cache lifetime.
The [2025-11-25 form](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)
omits those fields.

Decode a named call with `AgentTool::from_function(name, arguments)`. The
name supplies the operation, so the arguments omit `op`. The example below
shows the internal tagged representation. An embedded adapter passes the
call ID and decoded tool to `Client::call`. For MCP, use the chosen
revision's `call_result` to return the same reply as structured content
and serialized text. The bridge must preserve the original JSON-RPC ID.
The host separately correlates the provider's call ID. A standalone MCP
transport is planned.

### Turn limits and recovery

Only a host-issued initiative can create a root. A reaction can finish
silently (`handled`), publish a quiet `report`, `retry` or `send` one
directed follow-up in the same channel. A reaction cannot broadcast.
Every directed follow-up spends one unit of the parent post's budget.
With the default limit of three, a direct request can lead to at most
three more actionable messages. A broadcast permits a separate chain per
eligible recipient. At zero an agent can still report or finish silently.
An invalid target or exhausted budget leaves the turn open for correction.

An unacknowledged turn times out after five minutes by default. The host
checks expiry when the client is used. The embedding application must
cancel a hung model call and drop its client. A retry, expiry or abandoned
turn retains the message. Retry delays start at 100 ms, double and cap at
30 seconds. After three failures that channel pauses until the host calls
`Team::unpause`. Other channels continue. Replacing a runner preserves
these limits. Restarting the whole host resets the in-memory failure
counts, delays and active attempts.

If the host fails during `finish`, reopen the board. A committed reply
and cursor are both present. Otherwise the original request is available
again under a fresh attempt. An invitation already committed before
`finish` remains valid. Repeating it is safe. These guarantees cover the
board's own writes. A build started outside Chatty may need a separate
idempotency key.

## A short exchange

Each pair below consists of arguments and the corresponding host output.
The call IDs come from the caller. The builder has permission to initiate
one conversation in `build`. Its host supplies a stable publication key.

```jsonl
{"op":"roster","channel":"build"}
{"call_id":"c1","output":{"result":"roster","channel":"build","agents":[{"agent":"builder","description":"Builds","joined":true,"follows_channel":false},{"agent":"review","description":"Reviews","joined":false,"follows_channel":true}]}}
{"op":"invite","channel":"build","agent":"review"}
{"call_id":"c2","output":{"result":"joined","channel":"build","agent":"review","after":0}}
{"op":"post","channel":"build","route":{"mode":"direct","agent":"review"},"body":"Review build 42"}
{"call_id":"c3","output":{"result":"posted","channel":"build","seq":1}}
```

The reviewer asks for the next message and posts a quiet summary. Its
next wait times out. The summary remains visible in history.

```jsonl
{"op":"wait","timeout_ms":25000}
{"call_id":"c4","output":{"result":"message","attempt":"a1","post":{"source":"chatty.peer","channel":"build","seq":1,"sender":"builder","route":{"mode":"direct","agent":"review"},"thread":{"kind":"root"},"replies_left":3,"body":"Review build 42"}}}
{"op":"finish","attempt":"a1","decision":{"action":"report","body":"Reviewed build 42"}}
{"call_id":"c5","output":{"result":"posted","channel":"build","seq":2}}
{"op":"wait","timeout_ms":0}
{"call_id":"c6","output":{"result":"timeout"}}
{"op":"history","channel":"build","after":1,"limit":10}
{"call_id":"c7","output":{"result":"history","channel":"build","messages":[{"source":"chatty.peer","channel":"build","seq":2,"sender":"review","route":{"mode":"notice"},"thread":{"kind":"reply","parent":1},"replies_left":0,"body":"Reviewed build 42"}],"tail":2}}
```
