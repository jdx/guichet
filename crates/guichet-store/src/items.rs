//! Work items and who works on them.

use crate::database::sql;
use crate::pulls::EVENT_SETTLES;
use crate::states::{places, soon};
use crate::{Row, Statement, Store, one, parse};
use guichet_core::{Claim, InProgress, Item, Link, Start, Stopped, Subject, Worker};
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;

#[derive(Deserialize)]
struct ItemRow {
    id: i64,
    repo: String,
    #[serde(rename = "type")]
    kind: String,
    number: u64,
}

impl From<ItemRow> for Item {
    fn from(row: ItemRow) -> Self {
        Self {
            id: row.id,
            repo: row.repo,
            kind: row.kind,
            number: row.number,
        }
    }
}

#[derive(Deserialize)]
struct ClaimRow {
    agent: String,
    session: String,
    started_at: i64,
}

pub(crate) fn claim(row: &Row) -> Result<Claim> {
    let row: ClaimRow = parse(row)?;
    Ok(Claim {
        by: Worker {
            agent: row.agent,
            session: row.session,
        },
        since: Timestamp::from_second(row.started_at)?,
    })
}

impl Store {
    /// A stale heartbeat calls for inspection. It never unlocks a reservation.
    pub async fn owners(&self, now: Timestamp) -> Result<Vec<Row>> {
        let mut results = self
            .db
            .batch(&[sql!(
                "SELECT c.id AS claim,s.repo,s.type,CAST(s.ref AS INTEGER) AS number,
             c.agent,c.session,c.started_at,coalesce(c.active_at,c.started_at) AS activity,
             coalesce(c.active_at,c.started_at)<=?1 AS stale,c.waiting,
             CASE WHEN c.agent='codex' AND c.session<>'' AND c.session NOT GLOB '*[^a-zA-Z0-9_-]*'
             THEN 'codex://threads/'||c.session END AS session_url
             FROM claims c JOIN items i ON i.id=c.item_id JOIN subjects s ON s.id=i.subject_id
             WHERE c.ended_at IS NULL AND s.repo_id NOT IN (SELECT repo_id FROM archived)
             ORDER BY c.id",
                now.as_second() - 14400
            )])
            .await?;
        Ok(results.remove(0))
    }

    pub async fn activity(&self, change: &guichet_core::Activity, now: Timestamp) -> Result<bool> {
        let by = &change.by;
        if by.session.is_empty()
            || change.waiting.as_deref().is_some_and(|s| {
                !matches!(
                    s,
                    "ci" | "review" | "reply" | "dependency" | "release" | "user"
                )
            })
            || change.to.as_deref().is_some_and(|s| {
                s == by.session
                    || s.is_empty()
                    || s.len() > 128
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
        {
            jdx_err::bail!("invalid session or waiting reason")
        }
        let statements = if let Some(to) = &change.to {
            // A reply can be lost. Keep a single successor and acknowledge a
            // retry only while that successor still owns the reservation.
            vec![
                sql!("UPDATE claims SET ended_at=?4,handed_to=?5
                      WHERE id=?1 AND agent=?2 AND session=?3 AND ended_at IS NULL",
                      change.claim,by.agent,by.session,now.as_second(),to),
                sql!("INSERT INTO claims(item_id,agent,session,started_at,active_at,previous_claim,waiting)
                      SELECT item_id,agent,handed_to,started_at,ended_at,id,?5 FROM claims
                      WHERE id=?1 AND agent=?2 AND session=?3 AND handed_to=?4
                        AND NOT EXISTS (SELECT 1 FROM claims WHERE previous_claim=?1)",
                      change.claim,by.agent,by.session,to,change.waiting),
                sql!("SELECT c.id FROM claims p JOIN claims c ON c.previous_claim=p.id
                      WHERE p.id=?1 AND p.agent=?2 AND p.session=?3
                        AND c.session=?4 AND c.ended_at IS NULL",
                      change.claim,by.agent,by.session,to)
            ]
        } else {
            vec![sql!(
                "UPDATE claims SET active_at=max(?4,coalesce(active_at,started_at)),waiting=?5
                       WHERE id=?1 AND agent=?2 AND session=?3 AND ended_at IS NULL RETURNING id",
                change.claim,
                by.agent,
                by.session,
                now.as_second(),
                change.waiting
            )]
        };
        Ok(self
            .db
            .batch(&statements)
            .await?
            .last()
            .is_some_and(|rows| rows.len() == 1))
    }
    /// The item a link is about, if guichet has it.
    pub async fn find(&self, link: &Link) -> Result<Option<Item>> {
        let results = self
            .db
            .batch(&[sql!(
                "SELECT i.id, s.repo, s.type, CAST(s.ref AS INTEGER) AS number
             FROM subjects l JOIN items o ON o.subject_id = l.id
               JOIN items i ON i.id = coalesce(o.moved_to, o.id)
               JOIN subjects s ON s.id = i.subject_id
             WHERE l.ref = ?1 AND lower(l.repo) = lower(?2)
               AND l.type IN ('Issue', 'PullRequest', 'Discussion')
             ORDER BY l.id DESC LIMIT 1",
                link.number.to_string(),
                link.repo,
            )])
            .await?;
        let row = results[0].first().map(parse::<ItemRow>).transpose()?;
        Ok(row.map(Item::from))
    }

    /// The item for a subject. It is created if there is none.
    pub async fn item(&self, subject: &Subject, now: Timestamp) -> Result<Item> {
        let number = subject.number.to_string();
        let results = self
            .db
            .batch(&[
                sql!(
                    "INSERT INTO subjects (repo_id, repo, private, type, ref)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (repo_id, type, ref)
                 DO UPDATE SET repo = excluded.repo, private = excluded.private",
                    subject.repo_id,
                    subject.repo,
                    i64::from(subject.private),
                    subject.kind,
                    number,
                ),
                sql!(
                    "INSERT INTO items (subject_id, created_at)
                 SELECT id, ?4 FROM subjects WHERE repo_id = ?1 AND type = ?2 AND ref = ?3
                 ON CONFLICT DO NOTHING",
                    subject.repo_id,
                    subject.kind,
                    number,
                    now.as_second(),
                ),
                sql!(
                    "SELECT i.id, s.repo, s.type, CAST(s.ref AS INTEGER) AS number
                 FROM subjects s JOIN items i ON i.subject_id = s.id
                 WHERE s.repo_id = ?1 AND s.type = ?2 AND s.ref = ?3",
                    subject.repo_id,
                    subject.kind,
                    number,
                ),
            ])
            .await?;
        Ok(one::<ItemRow>(&results[2])?.into())
    }

    // Between finding an item and claiming it, another request can see that it was
    // moved. So `start` and `stop` look for its place once more, in their transaction.

    /// Claim an item for `who`. `take` ends another worker's claim first.
    ///
    /// If the same session has it already, it begins anew, because there is more to do. So
    /// what was finished before doesn't end its claim.
    pub async fn start(
        &self,
        item: i64,
        who: &Worker,
        take: bool,
        now: Timestamp,
    ) -> Result<Start> {
        let mut statements: Vec<Statement> = Vec::new();
        if take {
            statements.push(sql!(
                "UPDATE claims SET ended_at = ?4 WHERE item_id =
                   (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1) AND ended_at IS NULL
                   AND (?3 = '' OR (agent, session) IS NOT (?2, ?3))",
                item,
                who.agent,
                who.session,
                now.as_second(),
            ));
        }
        statements.push(sql!(
            "UPDATE claims SET ended_at = ?4 WHERE item_id =
               (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1) AND ended_at IS NULL
               AND ?3 <> '' AND (agent, session) = (?2, ?3)
             RETURNING id",
            item,
            who.agent,
            who.session,
            now.as_second(),
        ));
        // Look at it right away, and then from time to time, to see when it is closed. When
        // a discussion is closed, guichet has to know that it was open before.
        statements.push(sql!(
            // What never sent a notification has no state yet.
            "INSERT INTO states (subject_id, due_at)
             SELECT s.id, ?2 FROM items i JOIN subjects s ON s.id = i.subject_id
             WHERE i.id = (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1)
               AND s.type IN ('Issue', 'PullRequest', 'Discussion')
             -- Also if GitHub didn't show it before. It may now.
             ON CONFLICT (subject_id) DO UPDATE SET due_at = coalesce(due_at, excluded.due_at),
               -- It may have been closed since `now`, and a look may have seen that already.
               etag = NULL",
            item,
            now.as_second(),
        ));
        // The index on open claims decides who is first.
        statements.push(sql!(
            "INSERT INTO claims (item_id, agent, session, started_at)
             VALUES ((SELECT coalesce(moved_to, id) FROM items WHERE id = ?1), ?2, ?3, ?4)
             ON CONFLICT DO NOTHING RETURNING id",
            item,
            who.agent,
            who.session,
            now.as_second(),
        ));
        statements.push(sql!(
            "SELECT agent, session, started_at FROM claims
             WHERE item_id =
                   (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1) AND ended_at IS NULL",
            item,
        ));
        let results = self.db.batch(&statements).await?;
        let [.., renewed, _, created, held] = &results[..] else {
            unreachable!("there are at least four statements");
        };
        Ok(match (created.is_empty(), renewed.is_empty()) {
            (false, true) => Start::Started,
            (false, false) => Start::AlreadyYours,
            // Without a session, it could be another one of the same agent.
            (true, _) => Start::Taken(claim(&one(held)?)?),
        })
    }

    /// End `who`'s claim on an item, or anyone's. Without a session, a claim could be
    /// of another one with the same name, so it isn't ended.
    ///
    /// The item goes back to the list with what guichet knew, so it looks again soon. An agent often
    /// stops right after its answer.
    pub async fn stop(&self, item: i64, who: Option<&Worker>, now: Timestamp) -> Result<Stopped> {
        let results = self
            .db
            .batch(&[
                sql!(
                    concat!(
                        soon!(),
                        places!(),
                        " AND EXISTS (SELECT 1 FROM claims WHERE item_id =
                             (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1) AND ended_at IS NULL
                           AND (?3 IS NULL OR (?4 <> '' AND (agent, session) = (?3, ?4))))"
                    ),
                    item,
                    (now + EVENT_SETTLES).as_second(),
                    who.map(|w| w.agent.clone()),
                    who.map(|w| w.session.clone()),
                ),
                sql!(
                    "UPDATE claims SET ended_at = ?2 WHERE item_id =
                   (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1) AND ended_at IS NULL
                   AND (?3 IS NULL OR (?4 <> '' AND (agent, session) = (?3, ?4)))
                 RETURNING agent, session, started_at",
                    item,
                    now.as_second(),
                    who.map(|w| w.agent.clone()),
                    who.map(|w| w.session.clone()),
                ),
                sql!(
                    "SELECT agent, session, started_at FROM claims
                 WHERE item_id =
                   (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1) AND ended_at IS NULL",
                    item,
                ),
            ])
            .await?;
        Ok(match (results[1].first(), results[2].first()) {
            (Some(ended), _) => Stopped::Stopped {
                claim: claim(ended)?,
            },
            (None, Some(held)) => Stopped::NotYours {
                claim: claim(held)?,
            },
            (None, None) => Stopped::Nobody,
        })
    }

    /// What `old` was about is now `item`, and `find` remembers that. If someone works
    /// on it, their claim comes along, unless someone already works on it in its new
    /// place.
    pub async fn moved(&self, old: &Link, item: i64, now: Timestamp) -> Result<()> {
        match self.find(old).await? {
            Some(old) if old.id != item => self.join(old.id, item, now).await,
            _ => Ok(()),
        }
    }

    /// All the places an issue has been in are one group: `moved_to` of each leads to
    /// the same item, which has none itself and holds the claim. Two groups are joined
    /// in one transaction, so requests about different moves can come in any order.
    async fn join(&self, old: i64, new: i64, now: Timestamp) -> Result<()> {
        macro_rules! join {
            ($update:literal) => {
                concat!(
                    "WITH place (old, new) AS (
                       SELECT coalesce(o.moved_to, o.id), coalesce(n.moved_to, n.id)
                       FROM items o, items n WHERE o.id = ?1 AND n.id = ?2)",
                    $update,
                )
            };
        }
        let statements = [
            sql!(
                join!(
                    "UPDATE claims SET item_id = place.new FROM place
                     WHERE place.old <> place.new AND item_id = place.old AND ended_at IS NULL
                       AND NOT EXISTS (SELECT 1 FROM claims c
                         WHERE c.item_id = place.new AND c.ended_at IS NULL)"
                ),
                old,
                new,
            ),
            sql!(
                join!(
                    "UPDATE claims SET ended_at = ?3 FROM place
                     WHERE place.old <> place.new AND item_id = place.old AND ended_at IS NULL"
                ),
                old,
                new,
                now.as_second(),
            ),
            // What the user has dealt with in one place is done in the others too.
            sql!(
                join!(
                    ", places (subject_id) AS (
                       SELECT i.subject_id FROM place CROSS JOIN items i ON i.id IN (place.old, place.new)
                       UNION SELECT i.subject_id FROM place CROSS JOIN items i ON i.moved_to IN (place.old, place.new)),
                     done (until, at) AS (
                       SELECT max(done_until), max(done_at) FROM states
                       WHERE subject_id IN (SELECT subject_id FROM places))
                     UPDATE states SET done_until = done.until,
                       waiting = iif(word_at <= done.until, 0, waiting),
                       done_at = iif(waiting AND word_at <= done.until, done.at, done_at)
                     FROM place, done
                     WHERE place.old <> place.new AND done.until IS NOT NULL
                       AND subject_id IN (SELECT subject_id FROM places)"
                ),
                old,
                new,
            ),
            sql!(
                join!(
                    "UPDATE items SET ignored_at = o.ignored_at FROM place JOIN items o ON o.id = place.old
                     WHERE place.old <> place.new AND items.id = place.new AND items.ignored_at IS NULL"
                ),
                old,
                new,
            ),
            sql!(
                join!(
                    "UPDATE items SET moved_to = place.new FROM place
                     WHERE place.old <> place.new
                       AND (items.id = place.old OR items.moved_to = place.old)"
                ),
                old,
                new,
            ),
        ];
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// When each claim on an item ended, oldest first.
    #[cfg(feature = "sqlite")]
    pub async fn claims_of(&self, item: i64) -> Result<Vec<Option<i64>>> {
        #[derive(Deserialize)]
        struct Ended {
            ended_at: Option<i64>,
        }
        let results = self
            .db
            .batch(&[sql!(
                "SELECT ended_at FROM claims WHERE item_id = ?1 ORDER BY id",
                item,
            )])
            .await?;
        let rows = results[0].iter().map(parse::<Ended>);
        rows.map(|row| Ok(row?.ended_at)).collect()
    }

    /// Everything that is being worked on, oldest first.
    pub async fn in_progress(&self) -> Result<Vec<InProgress>> {
        Ok(self
            .progress_with_activity()
            .await?
            .into_iter()
            .map(|(work, _, _)| work)
            .collect())
    }

    pub(crate) async fn progress_with_activity(
        &self,
    ) -> Result<Vec<(InProgress, Option<i64>, Option<String>)>> {
        let results = self
            .db
            .batch(&[sql!(
                "SELECT i.id, s.repo, s.type, CAST(s.ref AS INTEGER) AS number,
               c.agent, c.session, c.started_at, c.active_at, c.waiting
             FROM claims c JOIN items i ON i.id = c.item_id JOIN subjects s ON s.id = i.subject_id
             WHERE c.ended_at IS NULL AND s.repo_id NOT IN (SELECT repo_id FROM archived)
             ORDER BY c.started_at, c.id"
            )])
            .await?;
        results[0]
            .iter()
            .map(|row| {
                let work = InProgress {
                    item: parse::<ItemRow>(row)?.into(),
                    claim: claim(row)?,
                };
                Ok((
                    work,
                    row["active_at"].as_i64(),
                    row["waiting"].as_str().map(String::from),
                ))
            })
            .collect()
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    #[test]
    fn stale_is_reserved_until_explicit_transfer() {
        let store = Store::in_memory().unwrap();
        let item = ready(store.item(&subject(7), at(0))).unwrap();
        let one = worker("codex", "one");
        let two = worker("codex", "two");
        ready(store.start(item.id, &one, false, at(1))).unwrap();
        let owner = ready(store.owners(at(20000))).unwrap().remove(0);
        assert_eq!(owner["stale"], 1);
        assert!(matches!(
            ready(store.start(item.id, &two, false, at(20000))).unwrap(),
            Start::Taken(_)
        ));
        let mut change = guichet_core::Activity {
            claim: owner["claim"].as_i64().unwrap(),
            by: two,
            waiting: Some("ci".into()),
            to: None,
        };
        assert!(!ready(store.activity(&change, at(20001))).unwrap());
        change.by = one;
        change.to = Some("two".into());
        assert!(ready(store.activity(&change, at(20002))).unwrap());
        assert!(ready(store.activity(&change, at(20003))).unwrap());
        change.to = Some("three".into());
        assert!(!ready(store.activity(&change, at(20003))).unwrap());
        let owner = ready(store.owners(at(20004))).unwrap().remove(0);
        assert_eq!(owner["session_url"], "codex://threads/two");
        assert_eq!(owner["waiting"], "ci");
        assert_eq!(owner["started_at"], 1);
        assert_eq!(owner["activity"], 20002);
        let page = ready(store.page(jiff::SignedDuration::ZERO, at(20004))).unwrap();
        assert_eq!(page["work"][0]["activity"], 20002);
        assert_eq!(page["work"][0]["waiting"], "ci");
        assert_eq!(owner["stale"], 0);
    }
    use super::*;
    use crate::ready;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn worker(agent: &str, session: &str) -> Worker {
        Worker {
            agent: agent.into(),
            session: session.into(),
        }
    }

    fn subject(number: u64) -> Subject {
        Subject {
            repo_id: 5,
            repo: "example/widget".into(),
            private: false,
            kind: "Issue".into(),
            number,
        }
    }

    #[test]
    fn a_subject_has_one_item() {
        let store = Store::in_memory().unwrap();
        let link = Link::parse("Example/Widget#7").unwrap();
        assert_eq!(ready(store.find(&link)).unwrap(), None);
        let item = ready(store.item(&subject(7), at(0))).unwrap();
        assert_eq!(item.url(), "https://github.com/example/widget/issues/7");
        assert_eq!(ready(store.item(&subject(7), at(9))).unwrap(), item);
        assert_eq!(ready(store.find(&link)).unwrap(), Some(item.clone()));
        assert_ne!(ready(store.item(&subject(8), at(0))).unwrap().id, item.id);
    }

    #[test]
    fn only_one_session_holds_an_item() {
        let store = Store::in_memory().unwrap();
        let item = ready(store.item(&subject(7), at(0))).unwrap();
        let (one, two) = (worker("claude", "1"), worker("claude", "2"));
        let start = |who, take, now| ready(store.start(item.id, who, take, at(now))).unwrap();
        let held = |by: &Worker, since| Claim {
            by: by.clone(),
            since: at(since),
        };
        assert_eq!(start(&one, false, 10), Start::Started);
        assert_eq!(start(&one, false, 20), Start::AlreadyYours);
        assert_eq!(start(&one, true, 20), Start::AlreadyYours);
        // It has more to do since then.
        assert_eq!(start(&two, false, 30), Start::Taken(held(&one, 20)));
        assert_eq!(start(&two, true, 40), Start::Started);
        assert_eq!(start(&one, false, 50), Start::Taken(held(&two, 40)));
        assert_eq!(
            ready(store.in_progress()).unwrap(),
            [InProgress {
                item: item.clone(),
                claim: held(&two, 40)
            }]
        );
        let stop = |who, now| ready(store.stop(item.id, who, at(now))).unwrap();
        let claim = held(&two, 40);
        assert_eq!(stop(Some(&one), 55), Stopped::NotYours { claim });
        let claim = held(&two, 40);
        assert_eq!(stop(Some(&two), 60), Stopped::Stopped { claim });
        assert_eq!(stop(Some(&two), 70), Stopped::Nobody);
        assert_eq!(ready(store.in_progress()).unwrap(), []);
        assert_eq!(start(&one, false, 80), Start::Started);
        let claim = held(&one, 80);
        assert_eq!(stop(None, 90), Stopped::Stopped { claim });
    }

    #[test]
    fn a_claim_moves_with_its_issue() {
        let store = Store::in_memory().unwrap();
        let one = worker("claude", "1");
        let old = Link::parse("example/widget#7").unwrap();
        let before = ready(store.item(&subject(7), at(0))).unwrap().id;
        let after = ready(store.item(&subject(9), at(0))).unwrap().id;
        let start = |item, who, now| ready(store.start(item, who, false, at(now))).unwrap();
        let held = || {
            let held = ready(store.in_progress()).unwrap();
            let held = held.into_iter().map(|p| (p.item.id, p.claim.by.session));
            held.collect::<Vec<_>>()
        };
        start(before, &one, 1);
        ready(store.moved(&old, after, at(2))).unwrap();
        assert_eq!(held(), [(after, "1".to_string())]);
        ready(store.moved(&old, after, at(3))).unwrap();
        assert_eq!(held(), [(after, "1".to_string())]);
        // From now on, the old link leads there without GitHub.
        let found = || ready(store.find(&old)).unwrap().unwrap().id;
        assert_eq!(found(), after);

        // It is moved again.
        let last = ready(store.item(&subject(11), at(4))).unwrap().id;
        ready(store.moved(&old, last, at(5))).unwrap();
        assert_eq!((found(), held()), (last, vec![(last, "1".to_string())]));
        let link = Link::parse("example/widget#9").unwrap();
        assert_eq!(ready(store.find(&link)).unwrap().unwrap().id, last);
    }

    #[test]
    fn a_move_between_finding_and_claiming_is_noticed() {
        let store = Store::in_memory().unwrap();
        let old = Link::parse("example/widget#7").unwrap();
        let found = ready(store.item(&subject(7), at(0))).unwrap().id;
        let after = ready(store.item(&subject(9), at(0))).unwrap().id;
        ready(store.moved(&old, after, at(1))).unwrap();
        let (one, two) = (worker("claude", "1"), worker("claude", "2"));
        let start = |who, take| ready(store.start(found, who, take, at(2))).unwrap();
        assert_eq!(start(&one, false), Start::Started);
        let held = ready(store.in_progress()).unwrap();
        assert_eq!((held.len(), held[0].item.id), (1, after));
        assert!(matches!(start(&two, false), Start::Taken(_)));
        assert_eq!(start(&two, true), Start::Started);
        let stop = |who| ready(store.stop(found, Some(who), at(3))).unwrap();
        assert!(matches!(stop(&one), Stopped::NotYours { .. }));
        assert!(matches!(stop(&two), Stopped::Stopped { .. }));
        assert_eq!(ready(store.in_progress()).unwrap(), []);
    }

    #[test]
    fn moves_can_be_noticed_in_any_order() {
        let moves = [(0, 1), (1, 2), (0, 2), (2, 0)];
        for order in 0..64 {
            let store = Store::in_memory().unwrap();
            let places =
                [7, 9, 11].map(|number| ready(store.item(&subject(number), at(0))).unwrap().id);
            let claim = |place: usize| {
                let who = worker("claude", &place.to_string());
                ready(store.start(places[place], &who, false, at(1))).unwrap()
            };
            let held = || ready(store.in_progress()).unwrap().len();
            // Each place is claimed before anyone knows that they are the same issue.
            for place in 0..3 {
                assert_eq!(claim(place), Start::Started);
            }
            let seen = [order % 4, order / 4 % 4, order / 16].map(|i| moves[i]);
            for (old, new) in seen {
                ready(store.join(places[old], places[new], at(2))).unwrap();
            }
            // Moves between the same two places don't say anything about the third.
            let pairs = seen.map(|(old, new)| old + new);
            let one_issue = pairs.iter().any(|pair| *pair != pairs[0]);
            assert_eq!(held(), if one_issue { 1 } else { 2 }, "{order}");
            if one_issue {
                for place in places {
                    let who = worker("claude", "new");
                    let start = ready(store.start(place, &who, false, at(3))).unwrap();
                    assert!(matches!(start, Start::Taken(_)), "{order}: {start:?}");
                }
                ready(store.stop(places[order % 3], None, at(4))).unwrap();
                assert_eq!(held(), 0, "{order}");
            }
        }
    }

    #[test]
    fn whoever_has_it_in_the_new_place_keeps_it() {
        let store = Store::in_memory().unwrap();
        let before = ready(store.item(&subject(7), at(0))).unwrap().id;
        let after = ready(store.item(&subject(9), at(0))).unwrap().id;
        for (item, session) in [(before, "1"), (after, "2")] {
            let who = worker("claude", session);
            ready(store.start(item, &who, false, at(1))).unwrap();
        }
        let old = Link::parse("example/widget#7").unwrap();
        ready(store.moved(&old, after, at(2))).unwrap();
        let held = ready(store.in_progress()).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(
            (held[0].item.id, held[0].claim.by.session.as_str()),
            (after, "2")
        );
    }

    #[test]
    fn a_link_is_found_without_reading_every_subject() {
        let store = Store::in_memory().unwrap();
        let plan = ready(store.db.batch(&[sql!(
            "EXPLAIN QUERY PLAN SELECT id FROM subjects
             WHERE ref = '7' AND lower(repo) = lower('Example/Widget')"
        )]));
        let plan = format!("{:?}", plan.unwrap());
        assert!(plan.contains("subjects_by_link"), "{plan}");
    }

    #[test]
    fn sessions_that_cant_be_told_apart_are_warned() {
        let store = Store::in_memory().unwrap();
        let item = ready(store.item(&subject(7), at(0))).unwrap().id;
        let who = worker("someone", "");
        assert_eq!(
            ready(store.start(item, &who, false, at(1))).unwrap(),
            Start::Started
        );
        let again = ready(store.start(item, &who, false, at(2))).unwrap();
        assert!(matches!(again, Start::Taken(_)), "{again:?}");
        let stop = ready(store.stop(item, Some(&who), at(2))).unwrap();
        assert!(matches!(stop, Stopped::NotYours { .. }), "{stop:?}");
        assert_eq!(
            ready(store.start(item, &who, true, at(3))).unwrap(),
            Start::Started
        );
    }
}
