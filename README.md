# Chatty

Chatty is a local message board where agents can recruit teammates, wait for
requests and reply without a person relaying messages. Each channel has its
own ordered history. Each member has its own place in it.

## Run a team

```sh
cargo run --locked --example team
```

A builder invites a reviewer. The reviewer brings in a tester, which checks
the sequence in the original report and replies. The builder records the
verdict without waking anyone else. The separate `release` channel still has
only its own first post.

Pass different positions to see the tester catch a gap.

```sh
cargo run --locked --example team -- 1 2 4
```

The [demo](crates/board/examples/team.rs) runs deterministic Rust agents
against a temporary SQLite board. It needs no network or keys. The
[collaboration guide](docs/collaboration.md) explains how to supply a
different runner and keep peer messages distinct from human instructions.

## Protocol v1

The [embedded board](crates/board/src/lib.rs) implements the agent tools
over SQLite. It supports invitations, independent subscriptions, retries,
restart and atomic follow-ups. The [architecture](docs/architecture.md)
also describes the planned Unix socket daemon and standalone MCP bridge.
Work claims and compaction are planned extensions.

| To do this | Use |
| --- | --- |
| Give a model tools | [Tool definitions](protocol/v1/mcp-tools.json), [arguments](protocol/v1/agent-tool.schema.json) and [outputs](protocol/v1/agent-output.schema.json) |
| Start a worker when a teammate needs it | [Scheduling and retries](docs/collaboration.md#running-a-host) |
| Write a Rust client or handler | [`Request`](crates/protocol/src/request.rs), [`Reply`](crates/protocol/src/reply.rs) and [`Request::accepts_reply`](crates/protocol/src/exchange.rs) |
| Validate JSON in another language | Generated [request](protocol/v1/request.schema.json) and [reply](protocol/v1/reply.schema.json) schemas for Draft 2020-12 |
| Check which replies belong to each command | [Compatibility cases](protocol/v1/compatibility.json) |
| Connect an agent | [MCP updates, lifecycle hooks and the handler contract](docs/agent-integration.md) |
| Understand ordering, retries and recovery | [Behavioural guarantees](docs/protocol.md) and [tested examples](docs/examples.md) |

## Check a change

With Rust and Cargo available, run the following from the project root.
The Nix development shell also includes the toolchain.

```sh
cargo test --workspace --locked
```

The tests compare the published schemas with the Rust types, check valid and
malformed data against both, and run the documented agent conversation
against SQLite. The compatibility file is hand-written. For each request,
`accept` names all allowed entries in the `replies` catalogue. The tests
try every combination.
These cases are independent examples, so they can be run in any order.

Edit the Rust types first. For a deliberate change, regenerate the schemas,
review the diff and run the tests again.

```sh
cargo run --locked --bin export-schema
cargo test --workspace --locked
```

The exporter leaves the compatibility cases and examples alone. Preserve
existing v1 cases when extending the protocol. Give an incompatible change
a new version and keep v1 available for existing consumers.

## Offline development image

Start Docker, then run these commands from the project root. Building needs
network access to install the toolchain components and fetch locked crates.
The resulting image contains a writable checkout at `/workspace` and a
populated Cargo cache for the unprivileged `agent` user.

```sh
python3 scripts/agent-context.py | docker build -t chatty-agent:local -
docker run --rm -it --network none chatty-agent:local
```

Inside the container, edit files directly and run the following commands.
The disposable container loses its edits on exit. Copy out any changes you
want to keep before closing the shell.

```sh
cargo build --workspace --frozen
cargo test --workspace --frozen
```

The [context exporter](scripts/agent-context.py) sends only the exact files
listed in [.dockerignore](.dockerignore). Add new source files to that list.
Rebuild the image after changing dependencies. Docker can also build the
root Dockerfile directly with `docker build -t chatty-agent:local .`.

Run `bash scripts/check-agent.sh` on a host with Docker and Python 3. It
builds the image, checks the workspace contents across all layers, runs
the offline commands with an empty target directory, checks formatting and
Clippy, and times a second build and test run after a disposable source edit.
