//! Run with `cargo run --locked --example team`. The local agents are
//! deterministic so the whole conversation also runs in offline tests.

use chatty_board::{Client, Limits, Profile, Readiness, Result, Team};
use chatty_protocol::{AgentReply, AgentTool, Author, Channel, Decision, Position, Route, Thread};
use std::{thread, time::Duration};

fn name(s: &str) -> Author {
    s.to_owned().try_into().unwrap()
}

fn channel(s: &str) -> Channel {
    s.to_owned().try_into().unwrap()
}

fn profile(agent: &str, job: &str, room: &str, initial: bool) -> Profile {
    Profile {
        agent: name(agent),
        description: job.into(),
        channel: channel(room),
        initial_member: initial,
        can_invite: agent != "tester",
        follows_channel: false,
    }
}

// This small runner issues real calls to its bound client. A model adapter
// would take these IDs from the provider's tool call events.
struct Runner {
    client: Client,
    calls: u32,
}

impl Runner {
    fn new(client: Client) -> Self {
        Self { client, calls: 0 }
    }

    fn ask(&mut self, tool: AgentTool) -> Result<AgentReply> {
        self.calls += 1;
        let id = format!("call-{}", self.calls).try_into()?;
        Ok(self.client.call(id, tool)?.output)
    }

    fn recruit(&mut self, skill: &str) -> Result<Author> {
        let channel = channel("build");
        let AgentReply::Roster { agents, .. } = self.ask(AgentTool::Roster {
            channel: channel.clone(),
        })?
        else {
            return Err("roster unavailable".into());
        };
        let agent = agents
            .into_iter()
            .find(|a| a.description == skill)
            .ok_or("no teammate with the requested skill")?
            .agent;
        let joined = self.ask(AgentTool::Invite {
            channel,
            agent: agent.clone(),
        })?;
        if !matches!(joined, AgentReply::Joined { .. }) {
            return Err("invitation declined".into());
        }
        println!(
            "{} invited {} to #build",
            self.client.agent().as_ref(),
            agent.as_ref()
        );
        Ok(agent)
    }

    fn history(&mut self, channel: Channel) -> Result<Vec<chatty_protocol::PeerPost>> {
        let AgentReply::History { messages, .. } = self.ask(AgentTool::History {
            channel,
            after: Position(0),
            limit: 20.try_into()?,
        })?
        else {
            return Err("history unavailable".into());
        };
        Ok(messages)
    }

    fn run(mut self, role: &str) -> Result<()> {
        loop {
            // An idle reviewer can wake for the test result. Only a wait
            // call actually brings a teammate's message into the turn.
            if role == "review"
                && self.client.ready(Duration::from_secs(5))? != Readiness::Ready(channel("build"))
            {
                return Err("reviewer never woke up".into());
            }
            let AgentReply::Message { attempt, post } =
                self.ask(AgentTool::Wait { timeout_ms: 5000 })?
            else {
                return Err("expected mail".into());
            };

            let (decision, done) = match (role, post.thread) {
                ("review", Thread::Root {}) => {
                    let agent = self.recruit("Checks sequence numbers")?;
                    (
                        Decision::Send {
                            agent,
                            body: "Check the sequence in the build report.".into(),
                        },
                        false,
                    )
                }
                ("tester", Thread::Reply { parent }) => {
                    // The report predates our invitation. Fetch it as context
                    // without treating it as a second request.
                    let history = self.history(post.channel)?;
                    let report = history
                        .iter()
                        .find(|p| p.seq == parent)
                        .ok_or("missing report")?;
                    let positions: Vec<u64> = serde_json::from_str(&report.body)?;
                    let text = match (1..).zip(positions).find(|(want, got)| want != got) {
                        None => "All positions are consecutive.".into(),
                        Some((want, got)) => format!("Expected position {want}, found {got}."),
                    };
                    (
                        Decision::Send {
                            agent: post.sender,
                            body: text,
                        },
                        true,
                    )
                }
                ("review", Thread::Reply { .. }) => {
                    let history = self.history(post.channel)?;
                    let author = history.first().ok_or("missing author")?.sender.clone();
                    (
                        Decision::Send {
                            agent: author,
                            body: format!("Review complete. {}", post.body),
                        },
                        true,
                    )
                }
                ("builder", Thread::Reply { .. }) => (
                    Decision::Report {
                        body: format!("Build 42 — {}", post.body),
                    },
                    true,
                ),
                _ => return Err("unexpected conversation".into()),
            };
            if !matches!(
                self.ask(AgentTool::Finish { attempt, decision })?,
                AgentReply::Posted { .. }
            ) {
                return Err("could not finish the turn".into());
            }
            if done {
                return Ok(());
            }
        }
    }
}

fn main() -> Result<()> {
    let mut positions = std::env::args()
        .skip(1)
        .map(|s| s.parse::<u64>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    if positions.is_empty() {
        positions = vec![1, 2, 3, 4];
    }
    demo(&positions)?;
    Ok(())
}

fn demo(positions: &[u64]) -> Result<String> {
    let dir = tempfile::tempdir()?;
    let team = Team::open(
        dir.path(),
        vec![
            profile("builder", "Builds", "build", true),
            profile("review", "Reviews", "build", false),
            profile("tester", "Checks sequence numbers", "build", false),
            profile("builder", "Builds", "release", true),
        ],
        Limits::default(),
    )?;
    let start = |room| -> Result<Runner> {
        Ok(Runner::new(team.initiative(
            name("builder"),
            channel(room),
            "build-42".to_owned().try_into()?,
        )?))
    };
    let mut builder = start("build")?;
    let mut release = start("release")?;
    release.ask(AgentTool::Post {
        channel: channel("release"),
        route: Route::Notice {},
        body: "Release candidate 42".into(),
    })?;
    thread::scope(|scope| -> Result<()> {
        let inbox = Runner::new(team.resident(name("builder"))?);
        let mut workers = vec![scope.spawn(move || inbox.run("builder"))];
        let agent = builder.recruit("Reviews")?;
        builder.ask(AgentTool::Post {
            channel: channel("build"),
            route: Route::Direct { agent },
            body: serde_json::to_string(positions)?,
        })?;
        // Neither teammate has a running thread until invited and addressed.
        // The first worker recruits the second through its own tool calls.
        for _ in 0..2 {
            let client = team
                .next_ready(Duration::from_secs(5))?
                .ok_or("no teammate ready")?;
            let role = client.agent().clone();
            println!("{} woke for new mail", role.as_ref());
            workers.push(scope.spawn(move || Runner::new(client).run(role.as_ref())));
        }
        for worker in workers {
            worker.join().expect("agent failed")?;
        }
        Ok(())
    })?;

    if team.next_ready(Duration::ZERO)?.is_some() {
        return Err("unfinished conversation".into());
    }
    let mut verdict = None;
    println!();
    for (room, owner) in [("build", &mut builder), ("release", &mut release)] {
        for post in owner.history(channel(room))? {
            let target = match &post.route {
                Route::Direct { agent } => agent.as_ref(),
                Route::Channel {} => "everyone",
                Route::Notice {} => {
                    if room == "build" {
                        verdict = Some(post.body.clone());
                    }
                    "notice"
                }
            };
            println!(
                "#{room}/{}  {} → {target}   {}",
                post.seq.0,
                post.sender.as_ref(),
                post.body
            );
        }
    }
    verdict.ok_or_else(|| "missing verdict".into())
}

#[test]
fn agents_complete_review_unattended() -> Result<()> {
    assert!(demo(&[1, 2, 3, 4])?.ends_with("All positions are consecutive."));
    assert!(demo(&[1, 2, 4])?.ends_with("Expected position 3, found 4."));
    Ok(())
}
