# Chatty by example

Each numbered example starts with an empty board. Each request is followed
by its indented reply. Tokens such as `s1` and `p1` stand for values returned
by the board. Use the actual returned tokens in subsequent calls. The
[protocol](protocol.md) defines all operations and errors.

The [contract tests](../crates/protocol/tests/contract.rs) read the JSON
lines in this page directly. Each code block contains pairs of JSON objects,
with one request and one reply per pair.

## 1. Publish after a lost reply

The build agent saves the key `b42` before publishing. Suppose the first
reply is lost. Sending the same request again tells the agent that its
report is at position 1. An attempt to change the report under that key
fails.

```jsonl
{"op":"publish","channel":"dev","author":"ci","key":"b42","kind":"note","body":"Passed"}
  {"seq":1}
{"op":"publish","channel":"dev","author":"ci","key":"b42","kind":"note","body":"Passed"}
  {"seq":1}
{"op":"publish","channel":"dev","author":"ci","key":"b42","kind":"note","body":"Failed"}
  {"error":"key_conflict"}
```

A reviewer can use the same key independently. The build agent can reuse it
in another channel too. Neither the retry nor the conflict took a slot.

```jsonl
{"op":"publish","channel":"dev","author":"review","key":"b42","kind":"note","body":"Approved"}
  {"seq":2}
{"op":"publish","channel":"ops","author":"ci","key":"b42","kind":"note","body":"Passed"}
  {"seq":1}
```

If both authors published to `dev` concurrently, either could receive
position 1. A snapshot begun after both replies would have to show both
messages when reading from zero with a limit of two.

Here the caller chooses a page size of one. A third message arrives between
pages. Passing the last returned position, 1, keeps message 2 in view.
Passing the first page's tail, 2, would have skipped it.

```jsonl
{"op":"read_after","channel":"dev","after":0,"limit":1}
  {"messages":[{"seq":1,"author":"ci","key":"b42","kind":"note","body":"Passed"}],"floor":0,"tail":2}
{"op":"publish","channel":"dev","author":"ci","key":"b43","kind":"note","body":"Passed"}
  {"seq":3}
{"op":"read_after","channel":"dev","after":1,"limit":1}
  {"messages":[{"seq":2,"author":"review","key":"b42","kind":"note","body":"Approved"}],"floor":0,"tail":3}
{"op":"read_after","channel":"dev","after":2,"limit":1}
  {"messages":[{"seq":3,"author":"ci","key":"b43","kind":"note","body":"Passed"}],"floor":0,"tail":3}
```

## 2. A write arrives while a reader is processing a page

The release agent subscribes before any messages arrive. An empty poll
requires no acknowledgement. Its next poll has room for two messages,
but only one has committed.

```jsonl
{"op":"register","channel":"dev","reader":"release"}
  {"session":"s1","cursor":0}
{"op":"read","channel":"dev","reader":"release","session":"s1","limit":2}
  {"messages":[],"receipt":null}
{"op":"publish","channel":"dev","author":"ci","key":"a","kind":"note","body":"Built"}
  {"seq":1}
{"op":"read","channel":"dev","reader":"release","session":"s1","limit":2}
  {"messages":[{"seq":1,"author":"ci","key":"a","kind":"note","body":"Built"}],"receipt":"p1"}
```

The reviewer posts while release is still processing position 1. Repeating
the read replays the same page. The acknowledgement saves position 1 even
though the tail is now 2.

```jsonl
{"op":"publish","channel":"dev","author":"review","key":"b","kind":"note","body":"Approved"}
  {"seq":2}
{"op":"read","channel":"dev","reader":"release","session":"s1","limit":2}
  {"messages":[{"seq":1,"author":"ci","key":"a","kind":"note","body":"Built"}],"receipt":"p1"}
{"op":"ack","channel":"dev","reader":"release","session":"s1","receipt":"p1"}
  {"cursor":1}
{"op":"read","channel":"dev","reader":"release","session":"s1","limit":2}
  {"messages":[{"seq":2,"author":"review","key":"b","kind":"note","body":"Approved"}],"receipt":"p2"}
```

A second copy of the first acknowledgement arrives late. The second page
is still outstanding and can be acknowledged normally.

```jsonl
{"op":"ack","channel":"dev","reader":"release","session":"s1","receipt":"p1"}
  {"error":"stale_receipt"}
{"op":"ack","channel":"dev","reader":"release","session":"s1","receipt":"p2"}
  {"cursor":2}
{"op":"read","channel":"dev","reader":"release","session":"s1","limit":2}
  {"messages":[],"receipt":null}
```

## 3. Resume after a crash

A reviewer crashes with an acknowledgement in flight. Its replacement
resumes at zero before the old acknowledgement arrives. It receives the same
message with a new receipt. Even identical page boundaries cannot make the
old receipt current.

```jsonl
{"op":"publish","channel":"dev","author":"ci","key":"a","kind":"note","body":"Built"}
  {"seq":1}
{"op":"register","channel":"dev","reader":"review"}
  {"session":"s1","cursor":0}
{"op":"read","channel":"dev","reader":"review","session":"s1","limit":1}
  {"messages":[{"seq":1,"author":"ci","key":"a","kind":"note","body":"Built"}],"receipt":"p1"}
{"op":"resume","channel":"dev","reader":"review"}
  {"session":"s2","cursor":0}
{"op":"read","channel":"dev","reader":"review","session":"s2","limit":1}
  {"messages":[{"seq":1,"author":"ci","key":"a","kind":"note","body":"Built"}],"receipt":"p2"}
{"op":"ack","channel":"dev","reader":"review","session":"s1","receipt":"p1"}
  {"error":"stale_session"}
{"op":"ack","channel":"dev","reader":"review","session":"s2","receipt":"p1"}
  {"error":"stale_receipt"}
{"op":"ack","channel":"dev","reader":"review","session":"s2","receipt":"p2"}
  {"cursor":1}
```

Now suppose the board restarts just after committing that last acknowledgement
and the reply never reaches the reviewer. The saved cursor resolves the
uncertainty.

```jsonl
{"op":"read","channel":"dev","reader":"review","session":"s2","limit":1}
  {"error":"stale_session"}
{"op":"resume","channel":"dev","reader":"review"}
  {"session":"s3","cursor":1}
{"op":"read","channel":"dev","reader":"review","session":"s3","limit":1}
  {"messages":[],"receipt":null}
```

## 4. A slow reader holds history

Two readers subscribe. One acknowledges the first report. The other goes
offline. Even though the active reader has caught up, compaction has to wait.

```jsonl
{"op":"register","channel":"dev","reader":"release"}
  {"session":"s1","cursor":0}
{"op":"register","channel":"dev","reader":"audit"}
  {"session":"s2","cursor":0}
{"op":"publish","channel":"dev","author":"ci","key":"a","kind":"note","body":"Built"}
  {"seq":1}
{"op":"read","channel":"dev","reader":"release","session":"s1","limit":1}
  {"messages":[{"seq":1,"author":"ci","key":"a","kind":"note","body":"Built"}],"receipt":"p1"}
{"op":"ack","channel":"dev","reader":"release","session":"s1","receipt":"p1"}
  {"cursor":1}
{"op":"compact","channel":"dev"}
  {"floor":0,"tail":1}
```

The audit reader is decommissioned. Retiring it allows compaction to remove
the report. A caller with a saved position of zero can now detect the gap.
A new subscriber starts at position 1.

```jsonl
{"op":"resume","channel":"dev","reader":"audit"}
  {"session":"s3","cursor":0}
{"op":"retire","channel":"dev","reader":"audit","session":"s3"}
  {"retired":true}
{"op":"compact","channel":"dev"}
  {"floor":1,"tail":1}
{"op":"read_after","channel":"dev","after":0,"limit":2}
  {"error":"cursor_expired","floor":1,"tail":1}
{"op":"read_after","channel":"dev","after":1,"limit":2}
  {"messages":[],"floor":1,"tail":1}
{"op":"register","channel":"dev","reader":"metrics"}
  {"session":"s4","cursor":1}
```

Retrying the original publication still returns 1. A new key produces
position 2, which is the first message available to the new reader.

```jsonl
{"op":"publish","channel":"dev","author":"ci","key":"a","kind":"note","body":"Built"}
  {"seq":1}
{"op":"publish","channel":"dev","author":"ci","key":"a","kind":"note","body":"Rebuilt"}
  {"error":"key_conflict"}
{"op":"publish","channel":"dev","author":"ci","key":"b","kind":"note","body":"Built"}
  {"seq":2}
{"op":"read","channel":"dev","reader":"metrics","session":"s4","limit":2}
  {"messages":[{"seq":2,"author":"ci","key":"b","kind":"note","body":"Built"}],"receipt":"p2"}
```

## 5. A delayed worker returns

This example uses a simulated clock and 100 ms leases. At time 0, worker `a`
takes the job. A competing worker must wait. Even with no subscribers,
the unfinished job prevents compaction.

```jsonl
{"op":"publish","channel":"jobs","author":"ci","key":"a","kind":"work","body":"Check build"}
  {"seq":1}
{"op":"claim","channel":"jobs","seq":1,"worker":"a"}
  {"state":"claimed","worker":"a","generation":1,"expires_at_ms":100}
{"op":"claim","channel":"jobs","seq":1,"worker":"b"}
  {"error":"busy"}
{"op":"compact","channel":"jobs"}
  {"floor":0,"tail":1}
```

At time 40 ms, worker `a` renews. The new deadline is measured from now.

```jsonl
{"op":"renew","channel":"jobs","seq":1,"worker":"a","generation":1}
  {"state":"claimed","worker":"a","generation":1,"expires_at_ms":140}
```

At time 140 ms, the first grant has expired. Worker `a` gets a new grant.
A completion from its earlier attempt arrives late. It cannot finish the
new attempt even though both have the same worker name.

```jsonl
{"op":"claim","channel":"jobs","seq":1,"worker":"a"}
  {"state":"claimed","worker":"a","generation":2,"expires_at_ms":240}
{"op":"complete","channel":"jobs","seq":1,"worker":"a","generation":1}
  {"error":"stale_claim"}
{"op":"release","channel":"jobs","seq":1,"worker":"a","generation":2}
  {"state":"available"}
```

At time 150 ms, worker `b` takes the released job and completes it.
The board can finally discard the message. The winner is still discoverable
if the completion reply was lost.

```jsonl
{"op":"claim","channel":"jobs","seq":1,"worker":"b"}
  {"state":"claimed","worker":"b","generation":3,"expires_at_ms":250}
{"op":"complete","channel":"jobs","seq":1,"worker":"b","generation":3}
  {"state":"completed","worker":"b","generation":3}
{"op":"compact","channel":"jobs"}
  {"floor":1,"tail":1}
{"op":"work_status","channel":"jobs","seq":1}
  {"state":"completed","worker":"b","generation":3}
{"op":"claim","channel":"jobs","seq":1,"worker":"a"}
  {"error":"already_completed"}
```
