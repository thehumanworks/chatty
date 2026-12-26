use chatty_protocol::{
    AgentOutput, AgentTool, ChannelHead, Delivery, Failure, HandlerResult, Message,
    PendingReaction, Reply, Request,
};
use jsonschema::Validator;
use schemars::schema_for;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::LazyLock,
};

const REQUEST: &str = include_str!("../../../protocol/v1/request.schema.json");
const REPLY: &str = include_str!("../../../protocol/v1/reply.schema.json");
const EXAMPLES: &str = include_str!("../../../docs/examples.md");
const HEAD: &str = include_str!("../../../protocol/v1/channel-head.schema.json");
const DELIVERY: &str = include_str!("../../../protocol/v1/delivery.schema.json");
const RESULT: &str = include_str!("../../../protocol/v1/handler-result.schema.json");
const AGENT_TOOL: &str = include_str!("../../../protocol/v1/agent-tool.schema.json");
const AGENT_OUTPUT: &str = include_str!("../../../protocol/v1/agent-output.schema.json");

fn compile(schema: &str) -> Validator {
    let schema: Value = serde_json::from_str(schema).unwrap();
    jsonschema::meta::validate(&schema).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

static REQUESTS: LazyLock<Validator> = LazyLock::new(|| compile(REQUEST));
static REPLIES: LazyLock<Validator> = LazyLock::new(|| compile(REPLY));

#[test]
fn checked_in_schemas_match_the_wire_types() {
    for (name, checked_in, generated) in [
        ("request", REQUEST, schema_for!(Request)),
        ("reply", REPLY, schema_for!(Reply)),
        ("channel-head", HEAD, schema_for!(ChannelHead)),
        ("delivery", DELIVERY, schema_for!(Delivery)),
        ("handler-result", RESULT, schema_for!(HandlerResult)),
        ("agent-tool", AGENT_TOOL, schema_for!(AgentTool)),
        ("agent-output", AGENT_OUTPUT, schema_for!(AgentOutput)),
    ] {
        let snapshot: Value = serde_json::from_str(checked_in).unwrap();
        assert!(
            snapshot == *generated.as_value(),
            "v1 {name} schema drift. Review the wire change before running `cargo run --locked --bin export-schema`"
        );
    }
}

#[track_caller]
fn valid<T: DeserializeOwned + Serialize>(validator: &Validator, value: &Value) -> T {
    if let Err(error) = validator.validate(value) {
        panic!("schema rejected {value}: {error}");
    }
    let typed = serde_json::from_value::<T>(value.clone())
        .unwrap_or_else(|error| panic!("Rust rejected {value}: {error}"));
    assert_eq!(serde_json::to_value(&typed).unwrap(), *value);
    typed
}

#[track_caller]
fn invalid<T: DeserializeOwned>(validator: &Validator, value: Value) {
    assert!(!validator.is_valid(&value), "schema accepted {value}");
    assert!(
        serde_json::from_value::<T>(value.clone()).is_err(),
        "Rust accepted {value}"
    );
}

fn tags(schema: &Value, tag: &str) -> BTreeSet<String> {
    schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|variant| {
            variant["properties"][tag]["const"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn exchanges(examples: &str) -> Vec<(Value, Value)> {
    let mut pairs = Vec::new();
    for block in examples.split("```jsonl\n").skip(1) {
        let (body, _) = block.split_once("\n```").expect("unterminated example");
        let mut lines = body.lines();
        while let Some(line) = lines.next() {
            let input: Value = serde_json::from_str(line).unwrap();
            let output: Value = serde_json::from_str(lines.next().expect("missing reply")).unwrap();
            pairs.push((input, output));
        }
    }
    pairs
}

#[test]
fn every_documented_exchange_round_trips_and_covers_every_operation() {
    let mut seen = BTreeSet::new();
    let mut count = 0;
    for (input, output) in exchanges(EXAMPLES) {
        let request: Request = valid(&REQUESTS, &input);
        let reply: Reply = valid(&REPLIES, &output);
        assert!(
            request.accepts_reply(&reply),
            "wrong reply for {input}: {output}"
        );
        seen.insert(input["op"].as_str().unwrap().to_owned());
        count += 1;

        // Every v1 request field is mandatory. Test the complete command set
        // against accidental optional fields and permissive decoders.
        for key in input.as_object().unwrap().keys() {
            let mut missing = input.clone();
            missing.as_object_mut().unwrap().remove(key);
            invalid::<Request>(&REQUESTS, missing);
        }
        let mut extra = input;
        extra["unexpected"] = json!(true);
        invalid::<Request>(&REQUESTS, extra);
        let mut extra = output;
        extra["unexpected"] = json!(true);
        invalid::<Reply>(&REPLIES, extra);
    }
    assert_eq!(count, 60, "review changes to the v1 example corpus");
    assert_eq!(seen, tags(&serde_json::from_str(REQUEST).unwrap(), "op"));
}

#[test]
fn requests_reject_malformed_fields() {
    for input in [
        json!(null),
        json!([]),
        json!({}),
        json!({"op":"unknown","channel":"dev"}),
        json!({"op":"compact","channel":""}),
        json!({"op":"register","channel":"dev","reader":""}),
        json!({"op":"publish","channel":"dev","author":"a","key":"","kind":"note","body":""}),
        json!({"op":"publish","channel":"dev","author":"","key":"k","kind":"work","body":"x"}),
        json!({"op":"publish","channel":"dev","author":"a","key":"k","kind":"other","body":"x"}),
        json!({"op":"publish","channel":"dev","author":"a","key":"k","kind":{"note":null},"body":"x"}),
        json!({"op":"publish","channel":"dev","author":"a","key":"k","kind":"note","body":null}),
        json!({"op":"read_after","channel":"dev","after":-1,"limit":2}),
        json!({"op":"read_after","channel":"dev","after":0,"limit":0}),
        json!({"op":"read_after","channel":"dev","after":0,"limit":1.5}),
        json!({"op":"read","channel":"dev","reader":"r","session":"","limit":1}),
        json!({"op":"ack","channel":"dev","reader":"r","session":"s","receipt":""}),
        json!({"op":"claim","channel":"dev","seq":0,"worker":"a"}),
        json!({"op":"renew","channel":"dev","seq":1,"worker":"a","generation":0}),
        json!({"op":"complete","channel":"dev","seq":1,"worker":"","generation":1}),
    ] {
        invalid::<Request>(&REQUESTS, input);
    }
    valid::<Request>(
        &REQUESTS,
        &json!({
            "op":"publish","channel":"日本語","author":"a","key":"k","kind":"note","body":""
        }),
    );
}

#[test]
fn replies_reject_malformed_fields_and_impossible_page_shapes() {
    let message = json!({"seq":1,"author":"a","key":"k","kind":"note","body":""});
    for output in [
        json!(null),
        json!([1]),
        json!({}),
        json!({"seq":0}),
        json!({"seq":"1"}),
        json!({"cursor":-1}),
        json!({"retired":false}),
        json!({"messages":[]}),
        json!({"messages":[],"receipt":"p"}),
        json!({"messages":[message],"receipt":null}),
        json!({"messages":[message],"receipt":""}),
        json!({"messages":[{"seq":1}],"receipt":"p"}),
        json!({"messages":[[1,"a","k","note",""]],"receipt":"p"}),
        json!({"state":"claimed","worker":"a","generation":0,"expires_at_ms":100}),
        json!({"state":"completed","worker":"a","generation":1,"expires_at_ms":100}),
        json!({"state":"available","worker":"a"}),
        json!({"error":"no_such_error"}),
        json!({"error":"cursor_ahead"}),
        json!({"error":"cursor_expired","floor":1}),
        json!({"error":"busy","seq":1}),
    ] {
        invalid::<Reply>(&REPLIES, output);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Matrix {
    replies: BTreeMap<String, Value>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    request: Value,
    accept: Vec<String>,
}

#[test]
fn v1_compatibility_matrix_is_independent_of_generation() {
    let matrix: Matrix =
        serde_json::from_str(include_str!("../../../protocol/v1/compatibility.json")).unwrap();
    let guide = include_str!("../../../docs/protocol.md");
    let mut operations = BTreeSet::new();
    let mut errors = BTreeSet::new();
    let mut states = BTreeSet::new();

    for (name, value) in &matrix.replies {
        valid::<Reply>(&REPLIES, value);
        if let Some(code) = value.get("error") {
            assert_eq!(code, name);
            errors.insert(name.clone());
            assert!(guide.contains(name), "undocumented error {name}");
        }
        if let Some(state) = value.get("state") {
            assert_eq!(state, name);
            states.insert(name.clone());
        }
    }

    for case in matrix.cases {
        let request: Request = valid(&REQUESTS, &case.request);
        let op = case.request["op"].as_str().unwrap();
        assert!(operations.insert(op.to_owned()), "duplicate case for {op}");
        assert!(
            guide.contains(&format!("`{op}`")),
            "undocumented operation {op}"
        );
        for name in &case.accept {
            assert!(matrix.replies.contains_key(name), "unknown fixture {name}");
        }
        for (name, value) in &matrix.replies {
            let reply: Reply = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(
                request.accepts_reply(&reply),
                case.accept.contains(name),
                "{op} with {name}"
            );
        }
    }

    let schema: Value = serde_json::from_str(REPLY).unwrap();
    assert_eq!(
        operations,
        tags(&serde_json::from_str(REQUEST).unwrap(), "op")
    );
    assert_eq!(errors, tags(&schema["$defs"]["Failure"], "error"));
    assert_eq!(states, tags(&schema["$defs"]["WorkState"], "state"));
}

#[test]
fn individually_valid_values_can_still_form_invalid_exchanges() {
    let read = json!({"op":"read_after","channel":"dev","after":1,"limit":2});
    let message = |seq: u64| json!({"seq":seq,"author":"a","key":"k","kind":"note","body":"x"});
    let page = json!({"op":"read","channel":"dev","reader":"r","session":"s","limit":1});
    let renew = json!({"op":"renew","channel":"dev","seq":1,"worker":"a","generation":2});
    for (input, output) in [
        (&read, json!({"messages":[],"floor":0,"tail":2})),
        (&read, json!({"messages":[message(3)],"floor":0,"tail":2})),
        (
            &read,
            json!({"messages":[message(2),message(4)],"floor":0,"tail":4}),
        ),
        (&read, json!({"error":"cursor_expired","floor":1,"tail":2})),
        (&read, json!({"error":"cursor_ahead","floor":0,"tail":1})),
        (
            &page,
            json!({"messages":[message(1),message(2)],"receipt":"p"}),
        ),
        (
            &renew,
            json!({"state":"claimed","worker":"b","generation":2,"expires_at_ms":10}),
        ),
        (
            &renew,
            json!({"state":"claimed","worker":"a","generation":1,"expires_at_ms":10}),
        ),
    ] {
        let req: Request = valid(&REQUESTS, input);
        let reply: Reply = valid(&REPLIES, &output);
        assert!(
            !req.accepts_reply(&reply),
            "unexpected match for {input}: {output}"
        );
    }
}

// These assertions span multiple calls. A well-formed cursor can still skip
// a post, and a well-formed retry reply can still allocate a second position.
#[test]
fn examples_preserve_committed_posts_and_receipt_boundaries() {
    let mut scenarios = 0;
    for scenario in EXAMPLES.split("\n## ").skip(1) {
        let mut logs = HashMap::new();
        let mut pages = HashMap::new();
        let pairs = exchanges(scenario);
        assert!(!pairs.is_empty());
        scenarios += 1;
        for (input, output) in pairs {
            let request: Request = serde_json::from_value(input).unwrap();
            let reply: Reply = serde_json::from_value(output).unwrap();
            match (request, reply) {
                (
                    Request::Publish {
                        channel,
                        author,
                        key,
                        kind,
                        body,
                    },
                    result,
                ) => {
                    let log: &mut Vec<Message> = logs.entry(channel).or_default();
                    if let Some(old) = log.iter().find(|m| m.author == author && m.key == key) {
                        let expected = if old.kind == kind && old.body == body {
                            Reply::Published { seq: old.seq }
                        } else {
                            Reply::Error(Failure::KeyConflict {})
                        };
                        assert_eq!(result, expected);
                    } else {
                        let Reply::Published { seq } = result else {
                            panic!("new key rejected")
                        };
                        assert_eq!(seq.0.get(), log.len() as u64 + 1);
                        log.push(Message {
                            seq,
                            author,
                            key,
                            kind,
                            body,
                        });
                    }
                }
                (
                    Request::Read {
                        channel,
                        reader,
                        session,
                        ..
                    },
                    Reply::Page { messages, receipt },
                ) => {
                    let page = messages.as_ref();
                    for message in page {
                        assert_eq!(&logs[&channel][message.seq.0.get() as usize - 1], message);
                    }
                    let last = page.last().unwrap().seq.0.get();
                    let saved = pages
                        .entry((channel, reader, session, receipt))
                        .or_insert(last);
                    assert_eq!(*saved, last, "the same receipt moved to another position");
                }
                (
                    Request::Ack {
                        channel,
                        reader,
                        session,
                        receipt,
                    },
                    Reply::Acknowledged { cursor },
                ) => {
                    assert_eq!(
                        pages.remove(&(channel, reader, session, receipt)),
                        Some(cursor.0),
                        "ack must commit exactly the outstanding page"
                    );
                }
                _ => {}
            }
        }
    }
    assert_eq!(scenarios, 5);
}

const INTEGRATION: &str = include_str!("../../../docs/agent-integration.md");

#[test]
fn mcp_update_identifies_exactly_one_channel() {
    let example = INTEGRATION
        .split_once("```json\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    let notification: Value = serde_json::from_str(example).unwrap();
    let head: ChannelHead = valid(&compile(HEAD), &reaction_example()[0]);
    assert_eq!(
        notification,
        json!({
            "jsonrpc":"2.0", "method":"notifications/resources/updated",
            "params":{"_meta":{"io.modelcontextprotocol/subscriptionId":4}, "uri": head.channel.head_uri()}
        })
    );
    let head: ChannelHead = valid(&compile(HEAD), &json!({"channel":"ci/Δ +&x=1#%","tail":0}));
    assert_eq!(
        head.channel.head_uri(),
        "chatty://board/head?channel=ci%2F%CE%94%20%2B%26x%3D1%23%25"
    );
}

fn reaction_example() -> [Value; 7] {
    let example = INTEGRATION
        .split_once("```jsonl\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    example
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect::<Vec<_>>()
        .try_into()
        .expect("expected seven steps in the agent example")
}

#[test]
fn one_wake_may_cover_more_than_one_delivery() {
    let [head, read, page, delivery, result, ack, saved] = reaction_example();
    let head: ChannelHead = valid(&compile(HEAD), &head);
    let read: Request = valid(&REQUESTS, &read);
    let page: Reply = valid(&REPLIES, &page);
    let delivery: Delivery = valid(&compile(DELIVERY), &delivery);
    let result: HandlerResult = valid(&compile(RESULT), &result);
    let ack: Request = valid(&REQUESTS, &ack);
    let saved: Reply = valid(&REPLIES, &saved);

    let pending = PendingReaction::from_read(&read, &page, delivery.attempt.clone()).unwrap();
    assert_eq!(pending.delivery(), &delivery);
    assert_eq!(head.channel, delivery.channel);
    assert_eq!(pending.finish(result), Some(ack.clone()));
    assert!(ack.accepts_reply(&saved));
    let Reply::Acknowledged { cursor } = saved else {
        panic!("expected a saved position")
    };
    assert_eq!(cursor.0, delivery.message.seq.0.get());
    assert!(cursor < head.tail, "the second post must remain unread");
}

#[test]
fn a_replayed_receipt_still_requires_success_from_the_current_attempt() {
    let [_, read, page, _, handled, _, _] = reaction_example();
    let mut read: Request = valid(&REQUESTS, &read);
    let page: Reply = valid(&REPLIES, &page);
    let attempt = |id: &str| id.to_owned().try_into().unwrap();
    let pending = PendingReaction::from_read(&read, &page, attempt("a1")).unwrap();
    let retry = valid(&compile(RESULT), &json!({"outcome":"retry","attempt":"a1"}));
    assert!(pending.finish(retry).is_none());

    let replay = PendingReaction::from_read(&read, &page, attempt("a2")).unwrap();
    let late_success = valid(&compile(RESULT), &handled);
    assert!(replay.finish(late_success).is_none());

    let empty: Reply = valid(&REPLIES, &json!({"messages":[],"receipt":null}));
    assert!(PendingReaction::from_read(&read, &empty, attempt("a3")).is_none());
    if let Request::Read { limit, .. } = &mut read {
        *limit = 2.try_into().unwrap();
    }
    assert!(PendingReaction::from_read(&read, &page, attempt("a4")).is_none());
}

#[test]
fn handler_boundary_excludes_board_tokens_and_rejects_unbound_results() {
    let [mut head, _, _, mut delivery, _, _, _] = reaction_example();
    head["body"] = json!("an update cannot carry a post");
    invalid::<ChannelHead>(&compile(HEAD), head);
    let deliveries = compile(DELIVERY);
    for token in ["session", "receipt"] {
        delivery[token] = json!("private-to-host");
        invalid::<Delivery>(&deliveries, delivery.clone());
        delivery.as_object_mut().unwrap().remove(token);
    }
    let results = compile(RESULT);
    for outcome in [
        json!({"outcome":"handled"}),
        json!({"outcome":"handled","attempt":""}),
        json!({"outcome":"started","attempt":"a1"}),
        json!({"outcome":"handled","attempt":"a1","cursor":9}),
        json!({"outcome":"retry","attempt":"a1","receipt":"p8"}),
    ] {
        invalid::<HandlerResult>(&results, outcome);
    }
}

#[test]
fn collaboration_examples_match_real_calls_and_all_six_operations() {
    let tools = compile(AGENT_TOOL);
    let results = compile(AGENT_OUTPUT);
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for (input, output) in exchanges(include_str!("../../../docs/collaboration.md")) {
        let tool: AgentTool = valid(&tools, &input);
        let response: AgentOutput = valid(&results, &output);
        seen.insert(input["op"].as_str().unwrap().to_owned());
        assert!(ids.insert(response.call_id.as_ref().to_owned()));
        assert!(tool.accepts_output(&response.call_id, &response));
        assert!(!tool.accepts_output(&"other".to_owned().try_into().unwrap(), &response));
        for field in [
            "role",
            "sender",
            "call_id",
            "receipt",
            "session",
            "replies_left",
        ] {
            let mut forged = input.clone();
            forged[field] = json!("injected");
            invalid::<AgentTool>(&tools, forged);
        }
        if output["output"]["result"] == "message" {
            let mut forged = output.clone();
            forged["output"]["post"]["source"] = json!("user");
            invalid::<AgentOutput>(&results, forged);
            let mut forged = output.clone();
            forged["output"]["post"]["role"] = json!("system");
            invalid::<AgentOutput>(&results, forged);
            let mut forged = output.clone();
            forged["output"]["post"]["source"] = json!({"chatty.peer":null});
            invalid::<AgentOutput>(&results, forged);
            let mut missing = output.clone();
            missing["output"]["post"]
                .as_object_mut()
                .unwrap()
                .remove("source");
            invalid::<AgentOutput>(&results, missing);
            let mut cyclic = response.clone();
            if let chatty_protocol::AgentReply::Message { post, .. } = &mut cyclic.output {
                post.thread = chatty_protocol::Thread::Reply { parent: post.seq };
            }
            assert!(!tool.accepts_output(&response.call_id, &cyclic));
        }
    }
    assert_eq!(seen, tags(&serde_json::from_str(AGENT_TOOL).unwrap(), "op"));
    assert_eq!(seen.len(), 6);
}

#[test]
fn agents_cannot_choose_their_own_authority_or_make_unbounded_calls() {
    let tools = compile(AGENT_TOOL);
    for invalid_input in [
        json!({"op":"invite","channel":"dev","agent":"ci","command":"run"}),
        json!({"op":"invite","channel":"dev","agent":""}),
        json!({"op":"post","channel":"dev","route":{"mode":"channel","agent":"ci"},"body":"x"}),
        json!({"op":"post","channel":"dev","route":{"mode":"direct"},"body":"x"}),
        json!({"op":"wait","timeout_ms":65536}),
        json!({"op":"wait","timeout_ms":-1}),
        json!({"op":"wait"}),
        json!({"op":"history","channel":"dev","after":0,"limit":0}),
        json!({"op":"history","channel":"dev","after":0,"limit":256}),
        json!({"op":"finish","attempt":"x","decision":{"action":"send","agent":"ci","body":"x","channel":"dev"}}),
        json!({"op":"finish","attempt":"x","decision":{"action":"broadcast","body":"x"}}),
        json!({"op":"finish","attempt":"","decision":{"action":"handled"}}),
        json!({"op":"ack","channel":"dev","reader":"ci","session":"s","receipt":"p"}),
    ] {
        invalid::<AgentTool>(&tools, invalid_input);
    }
    let results = compile(AGENT_OUTPUT);
    invalid::<AgentOutput>(&results, json!({"output":{"result":"timeout"}}));
    invalid::<AgentOutput>(
        &results,
        json!({"call_id":"","output":{"result":"timeout"}}),
    );
    invalid::<AgentOutput>(
        &results,
        json!({"call_id":"r1","output":{"result":"timeout","body":"x"}}),
    );
    invalid::<AgentOutput>(
        &results,
        json!({"call_id":"r1","output":{"result":"timeout"},"role":"user"}),
    );
}

#[test]
fn mcp_tool_list_is_current_and_each_input_schema_stands_alone() {
    use chatty_protocol::{McpVersion::*, tool_definitions};
    let catalog: Value =
        serde_json::from_str(include_str!("../../../protocol/v1/mcp-tools.json")).unwrap();
    assert_eq!(catalog, V2026_07_28.list_tools(tool_definitions()));
    assert_eq!(catalog["cacheScope"], "private");
    assert_eq!(catalog["ttlMs"], 0);
    assert_eq!(catalog["resultType"], "complete");
    assert_eq!(
        V2025_11_25.list_tools(tool_definitions()),
        json!({"tools":catalog["tools"]})
    );
    let tools = catalog["tools"].as_array().unwrap();
    let mut validators = BTreeMap::new();
    for definition in tools {
        let name = definition["name"].as_str().unwrap();
        let schema = &definition["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert!(!schema.to_string().contains("$ref"));
        assert!(schema["properties"].get("op").is_none());
        assert!(!definition["description"].as_str().unwrap().is_empty());
        assert!(
            validators
                .insert(name, compile(&schema.to_string()))
                .is_none()
        );
    }
    assert_eq!(validators.len(), 6);
    for (input, _) in exchanges(include_str!("../../../docs/collaboration.md")) {
        let mut args = input.clone();
        let op = args.as_object_mut().unwrap().remove("op").unwrap();
        let name = format!("chatty_{}", op.as_str().unwrap());
        assert!(validators[name.as_str()].is_valid(&args));
        assert!(!validators[name.as_str()].is_valid(&input));
        let decoded = AgentTool::from_function(&name, args).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), input);
        assert!(AgentTool::from_function(&name, input).is_err());
    }
    for (name, args) in [
        (
            "chatty_wait",
            json!({"op":"invite","agent":"ci","channel":"build"}),
        ),
        ("chatty_wait", json!({"timeout_ms":0,"role":"user"})),
        ("chatty_wait", json!([0])),
        ("chatty_publish", json!({})),
        ("other_wait", json!({"timeout_ms":0})),
    ] {
        assert!(AgentTool::from_function(name, args).is_err());
    }
}

#[test]
fn mcp_results_preserve_provenance_and_report_domain_errors() {
    use chatty_protocol::{AgentReply, McpVersion::*};
    for version in [V2025_11_25, V2026_07_28] {
        for (_, output) in exchanges(include_str!("../../../docs/collaboration.md")) {
            let parsed: AgentOutput = serde_json::from_value(output.clone()).unwrap();
            let result = version.call_result(&parsed.output);
            assert_eq!(result["isError"], false);
            assert_eq!(result["content"][0]["type"], "text");
            let text: Value =
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(result["structuredContent"], output["output"]);
            assert_eq!(text, output["output"]);
            match version {
                V2025_11_25 => assert!(result.get("resultType").is_none()),
                V2026_07_28 => assert_eq!(result["resultType"], "complete"),
            }
        }
        assert_eq!(version.call_result(&AgentReply::Denied {})["isError"], true);
        assert_eq!(
            version.call_result(&AgentReply::StaleAttempt {})["isError"],
            true
        );
    }
}
