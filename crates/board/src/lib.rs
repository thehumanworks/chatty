//! A local, embedded board for cooperating agents.
//!
//! Only the trusted host owns a `Team`. Give a runner the tools on a single
//! `Client`. Identity, publication keys and permissions stay with the host.

mod client;
mod store;

use chatty_protocol::{AgentCard, AgentReply, AgentTool, Author, Channel, Key, Route};
pub use client::{Client, Readiness};
use std::{
    collections::HashSet,
    error::Error,
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use store::Store;

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// The host grants these permissions separately for each agent and channel.
/// An invited profile is dormant until another member admits it.
#[derive(Clone, Debug)]
pub struct Profile {
    pub agent: Author,
    pub channel: Channel,
    pub description: String,
    pub initial_member: bool,
    pub can_invite: bool,
    pub follows_channel: bool,
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub replies: u8,
    pub attempts: u8,
    pub retry_delay: Duration,
    pub turn_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            replies: 3,
            attempts: 3,
            retry_delay: Duration::from_millis(100),
            turn_timeout: Duration::from_secs(300),
        }
    }
}

#[derive(Clone)]
pub struct Team(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    profiles: Vec<Profile>,
    limits: Limits,
}

struct State {
    store: Store,
    live: HashSet<Author>,
    first: usize,
    // Indexed by the immutable profile table, across resident lifetimes.
    retries: Vec<Retry>,
}

#[derive(Default, Clone)]
struct Retry {
    failures: u8,
    until: Option<Instant>,
}

impl Retry {
    fn delay(&self) -> Option<Duration> {
        self.until
            .and_then(|until| until.checked_duration_since(Instant::now()))
    }

    fn failed(&mut self, limits: &Limits) -> AgentReply {
        self.failures = self.failures.saturating_add(1);
        if self.failures >= limits.attempts {
            return AgentReply::Paused {};
        }
        let factor = 1 << (self.failures - 1).min(16);
        let delay = limits
            .retry_delay
            .saturating_mul(factor)
            .min(Duration::from_secs(30));
        self.until = Some(Instant::now() + delay);
        AgentReply::Retrying {}
    }
}

impl Team {
    /// Use an existing private directory dedicated to this board. Only one
    /// host may have it open. Reopening recovers invitations and cursors.
    pub fn open(dir: &Path, profiles: Vec<Profile>, limits: Limits) -> Result<Self> {
        if limits.attempts == 0 || limits.retry_delay.is_zero() || limits.turn_timeout.is_zero() {
            return Err("attempt count and durations must be positive".into());
        }
        let mut pairs = HashSet::new();
        for p in &profiles {
            if !pairs.insert((&p.channel, &p.agent)) {
                return Err("duplicate agent profile in channel".into());
            }
        }
        let mut store = Store::open(dir)?;
        for p in &profiles {
            if p.initial_member {
                store.join(&p.channel, &p.agent)?;
            }
        }
        let retries = vec![Retry::default(); profiles.len()];
        Ok(Self(Arc::new(Shared {
            profiles,
            limits,
            changed: Condvar::new(),
            state: Mutex::new(State {
                store,
                live: HashSet::new(),
                first: 0,
                retries,
            }),
        })))
    }

    /// Bind one local trigger to a single channel and stable retry key.
    /// Replaying this initiative cannot create a second root post.
    pub fn initiative(&self, agent: Author, channel: Channel, key: Key) -> Result<Client> {
        if self.0.profile(&agent, &channel).is_none() {
            return Err("unknown initiative profile".into());
        }
        Ok(Client::new(self.clone(), agent, Some((channel, key))))
    }

    /// A resident may park before admission. It cannot initiate new roots.
    pub fn resident(&self, agent: Author) -> Result<Client> {
        if !self.0.profiles.iter().any(|p| p.agent == agent) {
            return Err("unknown agent".into());
        }
        if !self.0.lock()?.live.insert(agent.clone()) {
            return Err("agent already has a resident".into());
        }
        Ok(Client::new(self.clone(), agent, None))
    }

    /// Explicit host intervention after a retry limit. No agent tool can
    /// bypass a delay or reset its own failure count.
    pub fn unpause(&self, agent: &Author, channel: &Channel) -> Result<bool> {
        let index = self
            .0
            .profiles
            .iter()
            .position(|p| &p.agent == agent && &p.channel == channel)
            .ok_or("unknown agent profile")?;
        let mut state = self.0.lock()?;
        if state.retries[index].failures < self.0.limits.attempts {
            return Ok(false);
        }
        state.retries[index] = Retry::default();
        self.0.changed.notify_all();
        Ok(true)
    }

    /// Start a dormant profile only when it has actionable mail. A host can
    /// call this from a dispatcher while other residents are busy. The returned
    /// client owns that identity and its next wait is bound to the ready channel.
    pub fn next_ready(&self, timeout: Duration) -> Result<Option<Client>> {
        let start = Instant::now();
        let mut state = self.0.lock()?;
        let profiles = &self.0.profiles;
        loop {
            let mut sleep = Duration::from_secs(30);
            for offset in 0..profiles.len() {
                let index = (state.first + offset) % profiles.len();
                let p = &profiles[index];
                let retry = &state.retries[index];
                if state.live.contains(&p.agent) || retry.failures >= self.0.limits.attempts {
                    continue;
                }
                if let Some(delay) = retry.delay() {
                    sleep = sleep.min(delay);
                    continue;
                }
                if state
                    .store
                    .next(&p.channel, &p.agent, p.follows_channel)?
                    .is_some()
                {
                    state.live.insert(p.agent.clone());
                    state.first = (index + 1) % profiles.len();
                    return Ok(Some(Client::selected(self.clone(), index)));
                }
            }
            let Some(left) = timeout.checked_sub(start.elapsed()) else {
                return Ok(None);
            };
            state = self
                .0
                .changed
                .wait_timeout(state, left.min(sleep))
                .map_err(|_| "board owner failed")?
                .0;
        }
    }
}

impl Shared {
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state.lock().map_err(|_| "board owner failed".into())
    }

    fn profile(&self, agent: &Author, channel: &Channel) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.channel == *channel && p.agent == *agent)
    }

    fn target(
        &self,
        store: &Store,
        channel: &Channel,
        sender: &Author,
        agent: &Author,
    ) -> Result<bool> {
        Ok(sender != agent
            && self.profile(agent, channel).is_some()
            && store.membership(channel, agent)?.is_some())
    }

    fn channel_tool(
        &self,
        agent: &Author,
        initiative: Option<&(Channel, Key)>,
        current: Option<&Channel>,
        tool: &AgentTool,
    ) -> Result<AgentReply> {
        use AgentTool::*;
        let channel = match tool {
            Roster { channel }
            | Invite { channel, .. }
            | Post { channel, .. }
            | History { channel, .. } => channel,
            Wait { .. } | Finish { .. } => unreachable!(),
        };
        if initiative.is_some_and(|(bound, _)| bound != channel)
            || current.is_some_and(|bound| bound != channel)
        {
            return Ok(AgentReply::Denied {});
        }
        let Some(profile) = self.profile(agent, channel) else {
            return Ok(AgentReply::Denied {});
        };
        let mut state = self.lock()?;
        let store = &mut state.store;
        if store.membership(channel, agent)?.is_none() {
            return Ok(AgentReply::Denied {});
        }
        match tool {
            Roster { .. } => {
                let mut cards = Vec::new();
                for peer in self.profiles.iter().filter(|p| &p.channel == channel) {
                    let joined = store.membership(channel, &peer.agent)?.is_some();
                    if joined || profile.can_invite {
                        cards.push(AgentCard {
                            agent: peer.agent.clone(),
                            description: peer.description.clone(),
                            joined,
                            follows_channel: peer.follows_channel,
                        });
                    }
                }
                Ok(AgentReply::Roster {
                    channel: channel.clone(),
                    agents: cards,
                })
            }
            Invite { agent: target, .. } => {
                if !profile.can_invite || target == agent || self.profile(target, channel).is_none()
                {
                    return Ok(AgentReply::Denied {});
                }
                let after = store.join(channel, target)?;
                self.changed.notify_all();
                Ok(AgentReply::Joined {
                    channel: channel.clone(),
                    agent: target.clone(),
                    after,
                })
            }
            Post { route, body, .. } => {
                let Some((_, key)) = initiative else {
                    return Ok(AgentReply::Denied {});
                };
                if let Route::Direct { agent: target } = route
                    && !self.target(store, channel, agent, target)?
                {
                    return Ok(AgentReply::InvalidTarget {});
                }
                let budget = if matches!(route, Route::Notice {}) {
                    0
                } else {
                    self.limits.replies
                };
                let (reply, fresh) = store.post(channel, agent, key, route, body, budget)?;
                if fresh {
                    self.changed.notify_all();
                }
                Ok(reply)
            }
            History { after, limit, .. } => store.history(channel, *after, limit.get()),
            Wait { .. } | Finish { .. } => unreachable!(),
        }
    }
}
