use crate::{Result, Team};
use chatty_protocol::{
    AgentOutput, AgentReply, AgentTool, Attempt, Author, CallId, Channel, Decision, Key, PeerPost,
    Route, ToolDefinition, tool_definitions,
};
use std::time::{Duration, Instant};

/// A wake signal has no peer text and consumes no actionable post.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready(Channel),
    Timeout,
    Busy,
    Paused,
}

struct Turn {
    profile: usize,
    post: PeerPost,
    attempt: Attempt,
    started: Instant,
}

/// A handle for one identity. The host owns this handle and serializes calls.
pub struct Client {
    team: Team,
    agent: Author,
    initiative: Option<(Channel, Key)>,
    streams: Vec<usize>,
    first: usize,
    // A scheduler may have already opened this channel's model context.
    selected: Option<usize>,
    turn: Option<Turn>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.initiative.is_none()
            && let Ok(mut state) = self.team.0.lock()
        {
            // Dropping a turn never acknowledges it. The next owner re-reads.
            if let Some(turn) = &self.turn {
                state.retries[turn.profile].failed(&self.team.0.limits);
            }
            state.live.remove(&self.agent);
            self.team.0.changed.notify_all();
        }
    }
}

impl Client {
    pub(crate) fn selected(team: Team, profile: usize) -> Self {
        let agent = team.0.profiles[profile].agent.clone();
        let mut client = Self::new(team, agent, None);
        client.selected = Some(profile);
        client
    }

    pub fn agent(&self) -> &Author {
        &self.agent
    }

    pub(crate) fn new(team: Team, agent: Author, initiative: Option<(Channel, Key)>) -> Self {
        let streams = team
            .0
            .profiles
            .iter()
            .enumerate()
            .filter_map(|(index, p)| (p.agent == agent).then_some(index))
            .collect();
        Self {
            team,
            agent,
            initiative,
            streams,
            first: 0,
            selected: None,
            turn: None,
        }
    }

    /// Offer only tools appropriate to this kind of runner. Every call also
    /// checks membership and the current channel at execution time.
    pub fn tools(&self) -> impl Iterator<Item = &'static ToolDefinition> + '_ {
        let may_invite = self.team.0.profiles.iter().any(|p| {
            p.agent == self.agent
                && p.can_invite
                && self
                    .initiative
                    .as_ref()
                    .is_none_or(|(channel, _)| channel == &p.channel)
        });
        tool_definitions()
            .iter()
            .filter(move |tool| match tool.name.as_str() {
                "chatty_post" => self.initiative.is_some(),
                "chatty_finish" | "chatty_wait" => self.initiative.is_none(),
                "chatty_invite" => may_invite,
                "chatty_roster" | "chatty_history" => true,
                _ => false,
            })
    }

    /// The host passes the ID of an actual tool request separately from its arguments.
    pub fn call(&mut self, call_id: CallId, tool: AgentTool) -> Result<AgentOutput> {
        self.expire()?;
        let output = match &tool {
            AgentTool::Wait { .. } | AgentTool::Finish { .. } if self.initiative.is_some() => {
                AgentReply::Denied {}
            }
            AgentTool::Wait { timeout_ms } => {
                match self.check(Duration::from_millis(u64::from(*timeout_ms)), true)? {
                    Readiness::Ready(_) => {
                        let turn = self.turn.as_ref().expect("wait opened a turn");
                        AgentReply::Message {
                            attempt: turn.attempt.clone(),
                            post: turn.post.clone(),
                        }
                    }
                    Readiness::Timeout => AgentReply::Timeout {},
                    Readiness::Busy => AgentReply::Busy {},
                    Readiness::Paused => AgentReply::Paused {},
                }
            }
            AgentTool::Finish { attempt, decision } => self.finish(attempt, decision)?,
            _ => self.team.0.channel_tool(
                &self.agent,
                self.initiative.as_ref(),
                self.turn
                    .as_ref()
                    .map(|t| &t.post.channel)
                    .or_else(|| self.selected.map(|i| &self.team.0.profiles[i].channel)),
                &tool,
            )?,
        };
        let result = AgentOutput { call_id, output };
        debug_assert!(tool.accepts_output(&result.call_id, &result));
        Ok(result)
    }

    /// Let a scheduler wait outside the model loop. A subsequent tool call
    /// still has to fetch the post before a turn can be completed. The next
    /// wait is pinned to the signalled channel, even if new mail arrives.
    pub fn ready(&mut self, timeout: Duration) -> Result<Readiness> {
        if self.initiative.is_some() {
            return Err("only a resident can wait".into());
        }
        self.expire()?;
        self.check(timeout, false)
    }

    fn check(&mut self, timeout: Duration, deliver: bool) -> Result<Readiness> {
        if self.turn.is_some() {
            return Ok(Readiness::Busy);
        }
        let start = Instant::now();
        let shared = &self.team.0;
        let mut state = shared.lock()?;
        loop {
            let mut paused = 0;
            let mut sleep = Duration::from_secs(30);
            for offset in 0..self.streams.len() {
                let index = (self.first + offset) % self.streams.len();
                let profile = self.streams[index];
                if self.selected.is_some_and(|selected| selected != profile) {
                    continue;
                }
                let stream = &shared.profiles[profile];
                let retry = &state.retries[profile];
                if retry.failures >= shared.limits.attempts {
                    paused += 1;
                    continue;
                }
                if let Some(delay) = retry.delay() {
                    sleep = sleep.min(delay);
                    continue;
                }
                if let Some(seq) =
                    state
                        .store
                        .next(&stream.channel, &self.agent, stream.follows_channel)?
                {
                    if deliver {
                        let post = state.store.message(&stream.channel, seq)?;
                        self.turn = Some(Turn {
                            profile,
                            post,
                            attempt: state.store.token()?.try_into()?,
                            started: Instant::now(),
                        });
                        self.first = (index + 1) % self.streams.len();
                        self.selected = None;
                    } else {
                        self.selected = Some(profile);
                    }
                    return Ok(Readiness::Ready(stream.channel.clone()));
                }
            }
            if paused == self.streams.len() {
                return Ok(Readiness::Paused);
            }
            let Some(left) = timeout.checked_sub(start.elapsed()) else {
                return Ok(if paused > 0 {
                    Readiness::Paused
                } else {
                    Readiness::Timeout
                });
            };
            // The same mutex covers both commit and the transition to sleep.
            // Condvar releases it while parked. A spurious wake only rechecks.
            state = shared
                .changed
                .wait_timeout(state, left.min(sleep))
                .map_err(|_| "board owner failed")?
                .0;
        }
    }

    fn expire(&mut self) -> Result<()> {
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.started.elapsed() >= self.team.0.limits.turn_timeout)
        {
            self.retry()?;
        }
        Ok(())
    }

    fn retry(&mut self) -> Result<AgentReply> {
        let mut state = self.team.0.lock()?;
        let turn = self.turn.take().expect("retry requires a turn");
        Ok(state.retries[turn.profile].failed(&self.team.0.limits))
    }

    fn finish(&mut self, attempt: &Attempt, decision: &Decision) -> Result<AgentReply> {
        let Some(turn) = &self.turn else {
            return Ok(AgentReply::StaleAttempt {});
        };
        if &turn.attempt != attempt {
            return Ok(AgentReply::StaleAttempt {});
        }
        let shared = &self.team.0;
        let mut state = shared.lock()?;
        // The attempt may have expired while this call waited for the writer.
        if turn.started.elapsed() >= shared.limits.turn_timeout {
            state.retries[turn.profile].failed(&shared.limits);
            self.turn = None;
            return Ok(AgentReply::StaleAttempt {});
        }
        let reply = match decision {
            Decision::Handled {} => None,
            Decision::Report { body } => Some((Route::Notice {}, body.clone())),
            Decision::Send { agent, body } => {
                if turn.post.replies_left == 0 {
                    return Ok(AgentReply::ReplyLimit {});
                }
                if !shared.target(&state.store, &turn.post.channel, &self.agent, agent)? {
                    return Ok(AgentReply::InvalidTarget {});
                }
                Some((
                    Route::Direct {
                        agent: agent.clone(),
                    },
                    body.clone(),
                ))
            }
            Decision::Retry {} => {
                let outcome = state.retries[turn.profile].failed(&shared.limits);
                self.turn = None;
                return Ok(outcome);
            }
        };
        let outcome = state.store.finish(&self.agent, &turn.post, reply)?;
        state.retries[turn.profile] = Default::default();
        self.turn = None;
        if matches!(outcome, AgentReply::Posted { .. }) {
            shared.changed.notify_all();
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Limits, Profile, Result};

    #[test]
    fn an_expired_attempt_cannot_publish_or_acknowledge() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let channel: Channel = "build".to_owned().try_into()?;
        let profile = |id: &str| Profile {
            agent: id.to_owned().try_into().unwrap(),
            channel: channel.clone(),
            description: id.into(),
            initial_member: true,
            can_invite: false,
            follows_channel: true,
        };
        let team = Team::open(
            dir.path(),
            vec![profile("a"), profile("b")],
            Limits {
                attempts: 1,
                ..Limits::default()
            },
        )?;
        let mut sender = team.initiative(
            profile("a").agent,
            channel.clone(),
            "k".to_owned().try_into()?,
        )?;
        sender.call(
            "one".to_owned().try_into()?,
            AgentTool::Post {
                channel: channel.clone(),
                route: Route::Channel {},
                body: "check".into(),
            },
        )?;
        let mut receiver = team.resident(profile("b").agent)?;
        let wait = AgentTool::Wait { timeout_ms: 0 };
        let first = receiver.call("two".to_owned().try_into()?, wait.clone())?;
        let AgentReply::Message { attempt, post } = first.output else {
            panic!("expected mail")
        };
        // Move the start instant instead of sleeping for the deadline.
        receiver.turn.as_mut().unwrap().started -= team.0.limits.turn_timeout;
        let late = receiver.call(
            "three".to_owned().try_into()?,
            AgentTool::Finish {
                attempt: attempt.clone(),
                decision: Decision::Report {
                    body: "late".into(),
                },
            },
        )?;
        assert_eq!(late.output, AgentReply::StaleAttempt {});
        assert_eq!(receiver.ready(Duration::ZERO)?, Readiness::Paused);
        assert!(team.unpause(&profile("b").agent, &channel)?);
        let retry = receiver.call("four".to_owned().try_into()?, wait)?;
        assert!(
            matches!(retry.output, AgentReply::Message { attempt: fresh, post: p }
            if fresh != attempt && p == post)
        );
        let history = sender.call(
            "five".to_owned().try_into()?,
            AgentTool::History {
                channel,
                after: Default::default(),
                limit: 2.try_into()?,
            },
        )?;
        assert!(matches!(history.output, AgentReply::History { tail, .. } if tail.0 == 1));
        Ok(())
    }
}
