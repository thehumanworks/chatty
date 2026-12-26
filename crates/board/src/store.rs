//! All mutations are short transactions. The host never runs a handler here.
use crate::Result;
use chatty_protocol::{
    AgentReply, Author, Channel, Key, PeerPost, Position, Route, Sequence, Source, Thread,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use std::{fs::File, path::Path};

pub(crate) struct Store {
    db: Connection,
    epoch: i64,
    counter: u64,
    // Fields drop in order. Close SQLite before handing ownership over.
    _lock: BoardLock,
}

struct BoardLock(File);

impl Drop for BoardLock {
    fn drop(&mut self) {
        // A concurrently starting child can hold a duplicate until exec.
        // Closing just this descriptor would leave the board locked.
        let _ = self.0.unlock();
    }
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join("board.lock"))?;
        lock.try_lock()?;
        let lock = BoardLock(lock);
        let db = chatty_storage::open_writer(&dir.join("board.db"))?;
        let epoch = db.query_row(
            "UPDATE board_epoch SET epoch = epoch + 1 WHERE singleton = 1 RETURNING epoch",
            [],
            |r| r.get(0),
        )?;
        Ok(Self {
            db,
            epoch,
            counter: 0,
            _lock: lock,
        })
    }

    pub fn token(&mut self) -> Result<String> {
        self.counter = self.counter.checked_add(1).ok_or("token space exhausted")?;
        Ok(format!("{}-{}", self.epoch, self.counter))
    }

    pub fn membership(&self, channel: &Channel, agent: &Author) -> Result<Option<Position>> {
        Ok(self
            .db
            .query_row(
                "SELECT joined_after FROM memberships WHERE channel = ? AND reader = ?",
                (channel.as_ref(), agent.as_ref()),
                |r| Ok(Position(u64::from_be_bytes(r.get(0)?))),
            )
            .optional()?)
    }

    pub fn join(&mut self, channel: &Channel, agent: &Author) -> Result<Position> {
        if let Some(boundary) = self.membership(channel, agent)? {
            return Ok(boundary);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT OR IGNORE INTO channels(channel) VALUES (?)",
            [channel.as_ref()],
        )?;
        let (floor, tail): ([u8; 8], [u8; 8]) = tx.query_row(
            "SELECT floor, tail FROM channels WHERE channel = ?",
            [channel.as_ref()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        tx.execute(
            "INSERT INTO subscriptions(channel, reader, cursor) VALUES (?, ?, ?)",
            (channel.as_ref(), agent.as_ref(), floor),
        )?;
        tx.execute(
            "INSERT INTO memberships(channel, reader, joined_after) VALUES (?, ?, ?)",
            (channel.as_ref(), agent.as_ref(), tail),
        )?;
        tx.commit()?;
        Ok(Position(u64::from_be_bytes(tail)))
    }

    pub fn history(&self, channel: &Channel, after: Position, limit: u8) -> Result<AgentReply> {
        let tx = self.db.unchecked_transaction()?;
        let tail = Position(tail(&tx, channel)?);
        if after > tail {
            return Ok(AgentReply::CursorAhead { tail });
        }
        let messages = posts(&tx, channel, after, limit)?;
        tx.commit()?;
        Ok(AgentReply::History {
            channel: channel.clone(),
            messages,
            tail,
        })
    }

    /// Return only the first eligible message. Account for filtered entries in
    /// sequence, including posts that predate the invitation. Never consume
    /// the eligible message on a readiness check.
    pub fn next(
        &mut self,
        channel: &Channel,
        agent: &Author,
        follows: bool,
    ) -> Result<Option<Sequence>> {
        let Some((base, joined)) = self.db.query_row(
            "SELECT cursor, joined_after FROM subscriptions JOIN memberships USING(channel, reader)
             WHERE channel = ? AND reader = ?",
            (channel.as_ref(), agent.as_ref()),
            |r| Ok((u64::from_be_bytes(r.get(0)?), u64::from_be_bytes(r.get(1)?))),
        ).optional()? else {
            return Ok(None);
        };
        let mut through = base.max(joined);
        let mut found = None;
        // A wake check never loads a message body. Stop at the first match
        // so a long backlog does not get deserialized on each turn.
        {
            let mut stmt = self.db.prepare_cached(
                "SELECT p.seq, p.author, a.route FROM publications p
                 LEFT JOIN agent_posts a USING(channel, seq)
                 WHERE p.channel = ? AND p.seq > ? ORDER BY p.seq",
            )?;
            let mut rows = stmt.query((channel.as_ref(), through.to_be_bytes()))?;
            while let Some(row) = rows.next()? {
                let seq = sequence(row.get(0)?)?;
                if seq.0.get() != through + 1 {
                    return Err("missing channel history".into());
                }
                let sender = row.get::<_, String>(1)?.try_into()?;
                let route: Route = serde_json::from_str(&row.get::<_, String>(2)?)?;
                if route.wakes(&sender, agent, follows) {
                    found = Some(seq);
                    break;
                }
                through = seq.0.get();
            }
        }
        if through > base {
            advance(&self.db, channel, agent, base, through)?;
        }
        Ok(found)
    }

    pub fn message(&self, channel: &Channel, seq: Sequence) -> Result<PeerPost> {
        posts(&self.db, channel, Position(seq.0.get() - 1), 1)?
            .pop()
            .ok_or_else(|| "missing ready post".into())
    }

    pub fn post(
        &mut self,
        channel: &Channel,
        agent: &Author,
        key: &Key,
        route: &Route,
        body: &str,
        budget: u8,
    ) -> Result<(AgentReply, bool)> {
        let key = format!("start:{}", key.as_ref());
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior: Option<([u8; 8], String, String)> = tx.query_row(
            "SELECT p.seq, p.body, a.route FROM publications p JOIN agent_posts a USING(channel, seq)
             WHERE p.channel = ? AND p.author = ? AND p.key = ?",
            (channel.as_ref(), agent.as_ref(), &key),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional()?;
        if let Some((raw, old_body, old_route)) = prior {
            return if body == old_body && route == &serde_json::from_str::<Route>(&old_route)? {
                Ok((
                    AgentReply::Posted {
                        channel: channel.clone(),
                        seq: sequence(raw)?,
                    },
                    false,
                ))
            } else {
                Ok((AgentReply::KeyConflict {}, false))
            };
        }
        let seq = append(
            &tx,
            agent,
            NewPost {
                channel,
                key: &key,
                route,
                body,
                parent: None,
                budget,
            },
        )?;
        tx.commit()?;
        Ok((
            AgentReply::Posted {
                channel: channel.clone(),
                seq,
            },
            true,
        ))
    }

    /// Both changes survive a crash together. External effects still need
    /// their own deduplication key.
    pub fn finish(
        &mut self,
        agent: &Author,
        post: &PeerPost,
        reply: Option<(Route, String)>,
    ) -> Result<AgentReply> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let seq = post.seq.0.get();
        advance(&tx, &post.channel, agent, seq - 1, seq)?;
        let outcome = if let Some((route, body)) = reply {
            let remaining = match route {
                Route::Direct { .. } => post.replies_left.checked_sub(1).ok_or("reply limit")?,
                Route::Notice {} => 0,
                Route::Channel {} => return Err("a reaction cannot broadcast".into()),
            };
            let seq = append(
                &tx,
                agent,
                NewPost {
                    channel: &post.channel,
                    key: &format!("reply:{seq}"),
                    route: &route,
                    body: &body,
                    parent: Some(post.seq),
                    budget: remaining,
                },
            )?;
            AgentReply::Posted {
                channel: post.channel.clone(),
                seq,
            }
        } else {
            AgentReply::Handled {}
        };
        tx.commit()?;
        Ok(outcome)
    }
}

fn tail(db: &Connection, channel: &Channel) -> Result<u64> {
    Ok(u64::from_be_bytes(db.query_row(
        "SELECT tail FROM channels WHERE channel = ?",
        [channel.as_ref()],
        |row| row.get(0),
    )?))
}

fn sequence(bytes: [u8; 8]) -> Result<Sequence> {
    Ok(Sequence(u64::from_be_bytes(bytes).try_into()?))
}

fn advance(
    db: &Connection,
    channel: &Channel,
    agent: &Author,
    base: u64,
    through: u64,
) -> Result<()> {
    let rows = db.execute(
        "UPDATE subscriptions SET cursor = ? WHERE channel = ? AND reader = ? AND cursor = ?",
        (
            through.to_be_bytes(),
            channel.as_ref(),
            agent.as_ref(),
            base.to_be_bytes(),
        ),
    )?;
    if rows != 1 {
        return Err("subscription moved while processing".into());
    }
    Ok(())
}

struct NewPost<'a> {
    channel: &'a Channel,
    key: &'a str,
    route: &'a Route,
    body: &'a str,
    parent: Option<Sequence>,
    budget: u8,
}

fn append(tx: &rusqlite::Transaction<'_>, agent: &Author, post: NewPost<'_>) -> Result<Sequence> {
    let raw = tail(tx, post.channel)?
        .checked_add(1)
        .ok_or("channel is full")?
        .to_be_bytes();
    let channel = post.channel.as_ref();
    tx.execute(
        "INSERT INTO publications(channel, seq, author, key, kind, body) VALUES (?, ?, ?, ?, 'note', ?)",
        (channel, raw, agent.as_ref(), post.key, post.body),
    )?;
    tx.execute(
        "INSERT INTO agent_posts(channel, seq, route, parent, replies_left) VALUES (?, ?, ?, ?, ?)",
        (
            channel,
            raw,
            serde_json::to_string(post.route)?,
            post.parent.map(|p| p.0.get().to_be_bytes()),
            post.budget,
        ),
    )?;
    tx.execute(
        "UPDATE channels SET tail = ? WHERE channel = ?",
        (raw, channel),
    )?;
    sequence(raw)
}

fn posts(db: &Connection, channel: &Channel, after: Position, limit: u8) -> Result<Vec<PeerPost>> {
    let mut stmt = db.prepare_cached(
        "SELECT p.seq, p.author, p.body, a.route, a.parent, a.replies_left
         FROM publications p LEFT JOIN agent_posts a USING(channel, seq)
         WHERE p.channel = ? AND p.seq > ? ORDER BY p.seq LIMIT ?",
    )?;
    let mut rows = stmt.query((channel.as_ref(), after.0.to_be_bytes(), limit))?;
    let mut messages = Vec::new();
    while let Some(row) = rows.next()? {
        let seq = sequence(row.get(0)?)?;
        if seq.0.get() != after.0 + messages.len() as u64 + 1 {
            return Err("missing channel history".into());
        }
        let route: Option<String> = row.get(3)?;
        let parent: Option<[u8; 8]> = row.get(4)?;
        messages.push(PeerPost {
            source: Source::Peer,
            channel: channel.clone(),
            seq,
            sender: row.get::<_, String>(1)?.try_into()?,
            body: row.get(2)?,
            route: serde_json::from_str(&route.ok_or("unmanaged post in agent channel")?)?,
            thread: match parent {
                Some(raw) => Thread::Reply {
                    parent: sequence(raw)?,
                },
                None => Thread::Root {},
            },
            replies_left: row.get(5)?,
        });
    }
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inherited_descriptor_cannot_keep_a_closed_board_locked() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let owner = Store::open(dir.path())?;
        let inherited = owner._lock.0.try_clone()?;
        assert!(Store::open(dir.path()).is_err());
        drop(owner);
        let next = Store::open(dir.path())?;
        drop(inherited);
        assert!(Store::open(dir.path()).is_err());
        drop(next);
        Ok(())
    }
}
