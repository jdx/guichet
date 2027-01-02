//! What guichet knows about issues, pull requests and discussions beyond their
//! notifications, and who is waiting for the user.

use crate::database::sql;
use crate::items::claim;
use crate::pulls::EVENT_SETTLES;
use crate::{Row, Store, one, parse};
use guichet_core::{Claim, Item};
use jdx_err::Result;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Something to look at on GitHub.
#[derive(Debug, Clone, Deserialize)]
pub struct Due {
    subject_id: i64,
    due_at: i64,
    waiting: i64,
    /// The lowest bit is a notification. The rest counts what [`soon`] was used for.
    notified: i64,
    open_at: Option<i64>,
    done_until: Option<i64>,
    ignored: i64,
    /// The open claim on it, and when that began.
    claim_id: Option<i64>,
    claimed_at: Option<i64>,
    /// Who had the last word, as of the last look.
    pub word_by: Option<String>,
    pub repo: String,
    pub repo_id: i64,
    private: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub number: u64,
    /// GitHub's `ETag` at the last look.
    pub etag: Option<String>,
}

impl Due {
    /// Someone waits for the user, after this look.
    pub fn waits(&self, look: &Look) -> bool {
        match look {
            // The next notification leads to a look, and so does the end of this.
            _ if self.ignored != 0 => false,
            Look::Seen(state) => state.waiting && !self.is_done(state),
            Look::Unchanged => self.waiting != 0,
            Look::Hidden { .. } | Look::Failed(_) => false,
        }
    }

    /// Its repository was private at the last notification or look.
    pub fn was_private(&self) -> bool {
        self.private != 0
    }

    /// The user has said that there is nothing to do, and nobody wrote since.
    fn is_done(&self, state: &State) -> bool {
        let word = state.word.as_ref();
        word.is_some_and(|(_, at)| Some(at.as_second()) <= self.done_until)
    }

    /// There was a notification since the last look.
    pub fn was_notified(&self) -> bool {
        self.notified != 0
    }

    /// Since the last look, GitHub sent an event about it, or a claim on it ended.
    pub fn has_changed(&self) -> bool {
        self.notified > 1
    }

    /// When whoever works on it began.
    pub fn claimed_at(&self) -> Option<Timestamp> {
        Timestamp::from_second(self.claimed_at?).ok()
    }

    /// The latest time at which it is known to have been open.
    pub fn open_at(&self) -> Option<Timestamp> {
        Timestamp::from_second(self.open_at?).ok()
    }
}

/// What a look at GitHub found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// The same as last time.
    Unchanged,
    /// GitHub doesn't show it to guichet, it is gone, or it has too much from machines.
    Hidden {
        /// For the page: which of these, and what to do about it.
        why: String,
        /// The user can change that, and GitHub sends no notification then.
        can_change: bool,
    },
    Seen(State),
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub created_at: Option<Timestamp>,
    pub etag: Option<String>,
    pub closed: bool,
    /// GitHub doesn't say this about discussions.
    pub closed_at: Option<Timestamp>,
    /// The user has written something there. `None` if guichet can't tell.
    pub answered: Option<bool>,
    /// Who had the last word, and when. Machines don't count.
    pub word: Option<(String, Timestamp)>,
    /// How that begins, if someone waits. Never saved if it is `private`.
    pub text: Option<String>,
    /// The repository is private.
    pub private: bool,
    /// The latest time at which it is known to have been open.
    pub open_at: Option<Timestamp>,
    /// The user opened it.
    pub mine: bool,
    /// It was someone else's, and nobody has answered.
    pub waiting: bool,
    /// Whoever had claimed it before this look has finished.
    pub over: bool,
}

/// For the page: what waits for the user, and how sure that is.
#[derive(Debug, Serialize)]
pub struct Waiting {
    pub items: Vec<WaitingItem>,
    /// Items that guichet should have looked at by now, out of `total`.
    pub behind: i64,
    /// Only counted while guichet is behind, because that reads every row.
    pub total: Option<i64>,
    /// Items where the last look failed. It is tried again.
    pub failed: i64,
    /// Items that GitHub doesn't show to guichet.
    pub unseen: Vec<Unseen>,
    pub security: Vec<Reports>,
    /// What the user ignores, the latest first.
    pub ignored: Vec<IgnoredItem>,
    pub ignored_repositories: Vec<IgnoredRepository>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct IgnoredRepository {
    pub repo_id: i64,
    pub repo: String,
}

/// Something that guichet knows only from its notification.
#[derive(Debug, Serialize)]
pub struct Unseen {
    /// Only a current item can be ignored from this location.
    pub id: Option<i64>,
    pub repo_id: i64,
    pub name: String,
    pub url: String,
    pub title: Option<String>,
    /// `None` until guichet has looked with a version that says so.
    pub why: Option<String>,
}

/// The private security reports in a repository that sent a notification. That says
/// neither which report it is nor whether it is still open.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Reports {
    pub repo: String,
    /// It stays the same if the repository gets a new name.
    pub repo_id: Option<i64>,
    pub url: String,
    pub count: i64,
    /// When something last happened in one of them.
    pub newest: Timestamp,
}

/// What the user never wants to hear about again.
#[derive(Debug, Serialize)]
pub struct IgnoredItem {
    /// For [`Store::unignore`].
    pub id: i64,
    pub name: String,
    pub url: String,
    pub title: Option<String>,
    /// When they said so.
    pub since: Timestamp,
}

#[derive(Debug, Serialize)]
pub struct WaitingItem {
    pub created_at: Option<i64>,
    pub repo_id: i64,
    /// For [`Store::nothing_to_do`].
    pub id: i64,
    /// The user has just said that there is nothing to do. It is only listed so that
    /// they can take that back.
    pub done: bool,
    pub name: String,
    pub url: String,
    /// Written by anyone, so only for the user's eyes.
    pub title: Option<String>,
    pub by: String,
    pub since: Timestamp,
    /// How the last word begins, also written by anyone. `None` if it has no text, or if guichet
    /// hasn't read it since it saves that.
    pub text: Option<String>,
    /// Its repository is private, so guichet doesn't save that text.
    pub private: bool,
    pub closed: bool,
    pub answered: Option<bool>,
    pub mine: Option<bool>,
    /// Who works on it, although it was written to since they began.
    pub claim: Option<Claim>,
}

/// For so long after someone began to work on something, what is written there is left to
/// them. After that, the user sees it too.
const UNSEEN: SignedDuration = SignedDuration::from_hours(4);

/// For so long, the page offers Undo for something without anything to do.
pub(crate) const UNDO: SignedDuration = SignedDuration::from_mins(10);

/// Nothing tells guichet that the user has closed something, so it looks again at what is
/// claimed.
const WHILE_CLAIMED: SignedDuration = SignedDuration::from_mins(30);

/// The subjects of item `?1`: a moved issue has one for each place it has been in. A page
/// from before guichet knew about the move still has the old item.
macro_rules! places {
    () => {
        "(WITH item (id) AS (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1)
          SELECT subject_id FROM items WHERE id = (SELECT id FROM item)
          UNION ALL SELECT subject_id FROM items WHERE moved_to = (SELECT id FROM item))"
    };
}

/// Look soon, at `?2`, and count that there is a reason to. What is due already keeps its time, so
/// that a busy thread can't put its look off. If a look is under way, the new count tells
/// [`Store::looked`] about it. What has failed keeps its time too: a look that fails ends the run,
/// so events could hold up everything else.
macro_rules! soon {
    () => {
        "UPDATE states SET notified = notified + 2,
           due_at = iif(due_at <= ?2 OR (due_at IS NOT NULL AND error IS NOT NULL AND NOT hidden), due_at, ?2)
         WHERE subject_id IN "
    };
}
pub(crate) use {places, soon};

/// The subjects of what is ignored, also the old places of a moved issue. Nobody waits for
/// the user there, so it doesn't matter if guichet knows its state.
macro_rules! ignored {
    () => {
        "(SELECT subject_id FROM items INDEXED BY items_ignored
          WHERE ignored_at IS NOT NULL AND moved_to IS NULL AND subject_id IS NOT NULL
          UNION ALL SELECT i.subject_id FROM items here INDEXED BY items_ignored
            CROSS JOIN items i INDEXED BY items_by_new_place ON i.moved_to = here.id
          WHERE here.ignored_at IS NOT NULL AND i.subject_id IS NOT NULL
          UNION ALL SELECT subject_id FROM moved_to_quiet)"
    };
}

/// GitHub is asked once a minute, so an item can be due for that long.
const BEHIND: SignedDuration = SignedDuration::from_mins(3);

impl Store {
    /// What to look at now, at most `most`: in turns the newest and what has waited
    /// longest, so that neither keeps the other out.
    pub async fn due(&self, now: Timestamp, most: usize) -> Result<Vec<Due>> {
        self.due_conversations(now, most, true).await
    }

    /// Without an app there is no installation catalog to wait for.
    pub async fn due_conversations(
        &self,
        now: Timestamp,
        most: usize,
        has_app: bool,
    ) -> Result<Vec<Due>> {
        macro_rules! due {
            ($order:literal) => {
                sql!(
                    concat!(
                        "SELECT st.subject_id, st.due_at, st.waiting, st.notified, st.word_by, st.open_at, st.done_until, st.etag,
                           s.repo, s.repo_id, s.private, s.type, CAST(s.ref AS INTEGER) AS number,
                           here.ignored_at IS NOT NULL AS ignored, c.id AS claim_id, c.started_at AS claimed_at
                         FROM states st JOIN subjects s ON s.id = st.subject_id
                           LEFT JOIN items i ON i.subject_id = s.id
                           LEFT JOIN items here ON here.id = coalesce(i.moved_to, i.id)
                           LEFT JOIN claims c ON c.item_id = here.id AND c.ended_at IS NULL
                         WHERE st.due_at <= ?1 ORDER BY st.due_at ",
                        $order,
                        " LIMIT ?2"
                    ),
                    now.as_second(),
                    most as i64,
                )
            };
        }
        // Only retire a thread known solely through broad notifications.
        // Keep unknown reasons and subjects without notifications (e.g. moves).
        // Bound the work by the same two windows as the scheduler and take
        // both snapshots in this transaction so a later mention always wins.
        let retire = sql!(
            "UPDATE states SET due_at=NULL, notified=1, waiting=0, hidden=0, error=NULL, etag=NULL, word_text=NULL
             WHERE subject_id IN (
               SELECT subject_id FROM (SELECT subject_id FROM states WHERE due_at<=?1 ORDER BY due_at LIMIT ?2)
               UNION ALL
               SELECT subject_id FROM (SELECT subject_id FROM states WHERE due_at<=?1 ORDER BY due_at DESC LIMIT ?2)
             ) AND NOT coalesce(mine,0) AND NOT coalesce(answered,0)
             AND EXISTS (
               SELECT 1 FROM subjects s JOIN items i ON i.subject_id=s.id
               WHERE s.id=states.subject_id AND i.moved_to IS NULL
                 AND lower(substr(s.repo,1,instr(s.repo,'/')-1))<>(SELECT lower(me) FROM app_login)
                 AND (NOT ?3 OR EXISTS (SELECT 1 FROM feed_catalog WHERE listed_ids IS NOT NULL AND dirty IS NULL))
                 AND s.repo_id NOT IN (SELECT value FROM feed_catalog,json_each(listed_ids))
                 AND NOT EXISTS (SELECT 1 FROM claims WHERE item_id=i.id AND ended_at IS NULL)
                 AND NOT EXISTS (SELECT 1 FROM pulls WHERE repo=s.repo COLLATE NOCASE
                                 AND s.type='PullRequest' AND number=CAST(s.ref AS INTEGER))
                 AND (SELECT max(a.reason NOT IN ('subscribed','ci_activity'))
                      FROM threads t CROSS JOIN arrivals a ON a.source=t.source AND a.thread_key=t.key
                      WHERE t.subject_id=s.id)=0
             ) RETURNING subject_id",
            now.as_second(),
            most as i64,
            i64::from(has_app),
        );
        let results = self.db.batch(&[due!("DESC"), due!("ASC"), retire]).await?;
        let retired = &results[2];
        let mut due: Vec<Due> = Vec::new();
        for (new, old) in results[0].iter().zip(&results[1]) {
            for row in [new, old] {
                let row: Due = parse(row)?;
                if !retired.iter().any(|r| r["subject_id"] == row.subject_id)
                    && due.iter().all(|d| d.subject_id != row.subject_id)
                {
                    due.push(row);
                }
            }
        }
        due.truncate(most);
        Ok(due)
    }

    /// Look soon at an issue, pull request or discussion, because GitHub sent an event about it.
    /// This does nothing if guichet has no state for it, and never decides one.
    ///
    /// The repository's number stays the same when it gets a new name.
    pub async fn look_soon(&self, repo_id: u64, number: u64, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                concat!(
                    soon!(),
                    // A moved issue is one item, so its other places have to follow.
                    "(WITH item (id) AS (SELECT coalesce(i.moved_to, i.id)
                        FROM subjects s CROSS JOIN items i ON i.subject_id = s.id
                        WHERE s.repo_id = ?1 AND s.type IN ('Issue', 'PullRequest', 'Discussion')
                          AND s.ref = ?3)
                      SELECT i.subject_id FROM item CROSS JOIN items i ON i.id = item.id
                      UNION SELECT i.subject_id FROM item CROSS JOIN items i ON i.moved_to = item.id)"
                ),
                repo_id as i64,
                (now + EVENT_SETTLES).as_second(),
                number.to_string(),
            )])
            .await?;
        Ok(())
    }

    /// Look once more at what an older version of guichet couldn't see, because this one may be
    /// able to. That version didn't say why. Now each [`Look::Hidden`] does, so this finds
    /// nothing afterwards.
    pub async fn look_at_unexplained(&self, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE states SET due_at = ?1
                 WHERE (hidden OR error IS NOT NULL) AND hidden AND error IS NULL AND due_at IS NULL",
                now.as_second(),
            )])
            .await?;
        Ok(())
    }

    /// The app may see more now, so look at what it couldn't see before.
    pub async fn access_changed(&self, now: Timestamp) -> Result<()> {
        // A look that is under way may still find that there is no access. With another time here,
        // `looked` doesn't save that.
        self.db
            .batch(&[
                sql!(
                    "UPDATE states SET due_at = due_at - 1 WHERE due_at <= ?1",
                    now.as_second(),
                ),
                sql!(
                    "UPDATE states SET due_at = ?1
                     WHERE (hidden OR error IS NOT NULL) AND hidden AND due_at > ?1",
                    now.as_second(),
                ),
            ])
            .await?;
        Ok(())
    }

    /// Save what a look found, and when to look again. This does nothing if there was a
    /// notification or another look meanwhile, because then this one may be outdated.
    ///
    /// After an event during the look, this saves what it found all the same, and guichet looks
    /// again soon. Otherwise a thread with many events could stay outdated.
    ///
    /// Closing something ends the claim on it. One that began after that stays, because
    /// then someone works on what was written since. If the work is over, that ends only the
    /// claim that the look was about.
    pub async fn looked(
        &self,
        at: &Due,
        look: &Look,
        again: Option<Timestamp>,
        now: Timestamp,
    ) -> Result<()> {
        let id = at.subject_id;
        let again = again.map(Timestamp::as_second);
        let soon = (now + EVENT_SETTLES).as_second();
        let save = match look {
            Look::Unchanged => sql!(
                "UPDATE states SET due_at = iif(notified = ?4, ?3, ?5), notified = iif(notified = ?4, 0, 2),
                   error = NULL WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
                at.notified,
                soon,
            ),
            Look::Failed(error) => sql!(
                "UPDATE states SET due_at = ?3, notified = iif(notified = ?5, 0, 2), error = ?4,
                   -- There is nothing to bring back of what guichet couldn't see.
                   done_at = iif(hidden, NULL, done_at), hidden = 0
                 WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
                error,
                at.notified,
            ),
            Look::Hidden { why, .. } => sql!(
                "UPDATE states SET due_at = iif(notified = ?4, ?3, ?5), notified = iif(notified = ?4, 0, 2),
                   etag = NULL, error = ?6, hidden = 1, waiting = 0, word_text = NULL, created_at = NULL
                 WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
                at.notified,
                soon,
                why,
            ),
            Look::Seen(state) => sql!(
                "UPDATE states SET due_at = iif(notified = ?13, ?3, ?14),
                   notified = iif(notified = ?13, 0, 2), etag = ?4, error = NULL, hidden = 0, closed = ?5,
                   answered = ?6, word_by = ?7, word_at = ?8, word_text = ?12, created_at = ?15,
                   -- The user may have said that there is nothing to do during the look.
                   waiting = iif(?8 <= done_until, 0, ?9), open_at = ?10, mine = ?11,
                   -- Closing it can be an answer too. Then there is nothing to bring back.
                   done_at = iif(?9, done_at, NULL)
                 WHERE subject_id = ?1 AND due_at = ?2",
                id,
                at.due_at,
                again,
                state.etag,
                i64::from(state.closed),
                state.answered.map(i64::from),
                state.word.as_ref().map(|(who, _)| who.clone()),
                state.word.as_ref().map(|(_, at)| at.as_second()),
                i64::from(state.waiting),
                state.open_at.map(Timestamp::as_second),
                i64::from(state.mine),
                state.text.clone().filter(|_| !state.private),
                at.notified,
                soon,
                state.created_at.filter(|_| !state.private).map(Timestamp::as_second),
            ),
        };
        let mut statements = Vec::new();
        if let Look::Seen(state) = look
            && state.private != at.was_private()
        {
            statements.push(sql!(
                "UPDATE subjects SET private = ?3 WHERE id = ?1
                   AND EXISTS (SELECT 1 FROM states WHERE subject_id = ?1 AND due_at = ?2)",
                id,
                at.due_at,
                i64::from(state.private),
            ));
        }
        if let Look::Seen(state) = look
            && state.closed
        {
            // This needs what the last look saw, so it comes first.
            statements.push(sql!(
                "UPDATE claims SET ended_at = ?4
                 WHERE item_id = (SELECT coalesce(moved_to, id) FROM items WHERE subject_id = ?1)
                   AND ended_at IS NULL
                   AND EXISTS (SELECT 1 FROM states st WHERE st.subject_id = ?1 AND st.due_at = ?2
                     AND iif(?3 IS NULL,
                       -- It was closed after `open_at`, and after the last look if it was open then.
                       st.open_at IS NOT NULL AND (NOT st.closed OR claims.started_at <= st.open_at),
                       claims.started_at <= ?3))",
                id,
                at.due_at,
                state.closed_at.map(Timestamp::as_second),
                now.as_second(),
            ));
        }
        if let (Look::Seen(State { over: true, .. }), Some(claim)) = (look, at.claim_id) {
            statements.push(sql!(
                "UPDATE claims SET ended_at = ?3 WHERE id = ?4 AND ended_at IS NULL
                   AND EXISTS (SELECT 1 FROM states WHERE subject_id = ?1 AND due_at = ?2)",
                id,
                at.due_at,
                now.as_second(),
                claim,
            ));
        }
        if let Look::Seen(State {
            waiting: true,
            word: Some((_, wrote)),
            ..
        }) = look
        {
            // A person wrote, so the user may care about the rest of it again. Like the claims
            // above, this comes before `save`, which changes `due_at`.
            statements.push(sql!(
                "DELETE FROM hidden_pulls WHERE hidden_at <= ?2 AND (repo_id, number) =
                   (SELECT repo_id, CAST(ref AS INTEGER) FROM subjects
                    WHERE id = ?1 AND type = 'PullRequest')
                   AND EXISTS (SELECT 1 FROM states WHERE subject_id = ?1 AND due_at = ?3)",
                id,
                wrote.as_second(),
                at.due_at,
            ));
        }
        statements.push(save);
        if again.is_none() && !matches!(look, Look::Hidden { .. }) {
            statements.push(sql!(
                "UPDATE states SET due_at = ?2 WHERE subject_id = ?1 AND due_at IS NULL
                   AND EXISTS (SELECT 1 FROM claims WHERE ended_at IS NULL AND item_id =
                     (SELECT coalesce(moved_to, id) FROM items WHERE subject_id = ?1))",
                id,
                (now + WHILE_CLAIMED).as_second(),
            ));
        }
        self.db.batch(&statements).await?;
        Ok(())
    }

    /// The user has nothing to do in an item about what was written until `until`, which
    /// is what they saw. This does nothing if someone has written since.
    pub async fn nothing_to_do(&self, item: i64, until: Timestamp, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                // Also where guichet hasn't looked yet. It would find the same word there.
                concat!(
                    "UPDATE states SET waiting = iif(word_at <= ?2, 0, waiting), done_until = ?2,
                       -- Undo only brings back where someone waited.
                       done_at = iif(waiting AND word_at <= ?2, ?3, NULL)
                     WHERE subject_id IN ",
                    places!(),
                    " AND EXISTS (SELECT 1 FROM states w
                       WHERE w.waiting AND w.word_at <= ?2 AND w.subject_id IN ",
                    places!(),
                    ")"
                ),
                item,
                until.as_second(),
                now.as_second(),
            )])
            .await?;
        Ok(())
    }

    /// Who wrote last in an item where someone waits for the user, and when.
    pub async fn last_word(&self, item: i64) -> Result<Option<(String, Timestamp)>> {
        #[derive(Deserialize)]
        struct Row {
            word_by: String,
            word_at: i64,
        }
        let results = self
            .db
            .batch(&[sql!(
                concat!(
                    "SELECT word_by, word_at FROM states WHERE waiting AND subject_id IN ",
                    places!(),
                    " ORDER BY word_at DESC LIMIT 1"
                ),
                item,
            )])
            .await?;
        let Some(row) = results[0].first().map(parse::<Row>).transpose()? else {
            return Ok(None);
        };
        Ok(Some((row.word_by, Timestamp::from_second(row.word_at)?)))
    }

    /// Take [`Store::nothing_to_do`] back. The user may have answered meanwhile, so guichet
    /// looks at it right away. Returns whether there was something to take back.
    pub async fn undo(&self, item: i64, now: Timestamp) -> Result<bool> {
        let results = self
            .db
            .batch(&[sql!(
                concat!(
                    "UPDATE states SET
                       -- The last word can be gone since, or the whole item.
                       waiting = iif(done_at IS NOT NULL AND word_at <= done_until AND NOT hidden, 1, waiting),
                       done_until = NULL, done_at = NULL, etag = NULL,
                       -- Always a new time, so that a look that is under way, which has seen
                       -- it as done, isn't saved.
                       due_at = iif(due_at <= ?2, due_at - 1, ?2)
                     WHERE done_until IS NOT NULL AND subject_id IN ",
                    places!(),
                    " RETURNING subject_id"
                ),
                item,
                now.as_second(),
            )])
            .await?;
        Ok(!results[0].is_empty())
    }

    /// Never list an item again as something where someone waits, whoever writes there.
    pub async fn ignore(&self, item: i64, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE items SET ignored_at = ?2 WHERE ignored_at IS NULL
                   AND id = (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1)",
                item,
                now.as_second(),
            )])
            .await?;
        Ok(())
    }

    /// Take [`Store::ignore`] back. guichet looks at it right away.
    pub async fn unignore(&self, item: i64, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[
                sql!(
                    concat!(
                        // A new time for the same reason as in `undo`.
                        "UPDATE states SET etag = NULL, due_at = iif(due_at <= ?2, due_at - 1, ?2)
                         WHERE EXISTS (SELECT 1 FROM items WHERE ignored_at IS NOT NULL
                             AND id = (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1))
                           AND subject_id IN ",
                        places!()
                    ),
                    item,
                    now.as_second(),
                ),
                sql!(
                    "UPDATE items SET ignored_at = NULL
                     WHERE id = (SELECT coalesce(moved_to, id) FROM items WHERE id = ?1)",
                    item,
                ),
            ])
            .await?;
        Ok(())
    }

    /// Keep looking at new notifications so restoring the repository takes effect immediately.
    pub async fn ignore_repository(&self, repo_id: i64, ignore: bool) -> Result<()> {
        let change = if ignore {
            sql!(
                "INSERT OR IGNORE INTO ignored_repositories (repo_id, repo)
                  SELECT s.repo_id, s.repo FROM subjects s
                  LEFT JOIN threads t ON t.subject_id = s.id
                  LEFT JOIN arrivals a ON a.source = t.source AND a.thread_key = t.key
                  WHERE s.repo_id = ?1 ORDER BY a.id DESC, s.id DESC LIMIT 1",
                repo_id
            )
        } else {
            sql!(
                "DELETE FROM ignored_repositories WHERE repo_id = ?1",
                repo_id
            )
        };
        self.db.batch(&[change]).await?;
        Ok(())
    }

    /// Where someone else had the last word, newest first. What someone works on is left out,
    /// unless they began longer than [`UNSEEN`] ago and it was written to since.
    pub async fn waiting(&self, now: Timestamp) -> Result<Waiting> {
        #[derive(Deserialize)]
        struct ItemRow {
            created_at: Option<i64>,
            repo_id: i64,
            id: i64,
            repo: String,
            #[serde(rename = "type")]
            kind: String,
            number: u64,
            title: Option<String>,
            word_by: String,
            word_at: i64,
            word_text: Option<String>,
            private: i64,
            closed: i64,
            answered: Option<i64>,
            mine: Option<i64>,
            done: i64,
        }
        #[derive(Deserialize)]
        struct IgnoredRow {
            id: i64,
            repo: String,
            #[serde(rename = "type")]
            kind: String,
            number: u64,
            title: Option<String>,
            ignored_at: i64,
        }
        #[derive(Deserialize)]
        struct Counts {
            behind: i64,
            failed: i64,
            total: Option<i64>,
        }
        #[derive(Deserialize)]
        struct UnseenRow {
            id: Option<i64>,
            repo_id: i64,
            repo: String,
            #[serde(rename = "type")]
            kind: String,
            number: u64,
            title: Option<String>,
            error: Option<String>,
        }
        #[derive(Deserialize)]
        struct ReportsRow {
            repo: String,
            repo_id: Option<i64>,
            count: i64,
            newest: i64,
        }
        let results = self
            .db
            .batch(&[
                sql!(
                    "SELECT coalesce(i.moved_to, i.id) AS id, s.repo_id, s.repo, s.type, CAST(s.ref AS INTEGER) AS number,
                       st.created_at, st.word_by, max(st.word_at) AS word_at, st.word_text, s.private, st.closed, st.answered,
                       st.mine, NOT st.waiting AS done,
                       c.agent, c.session, c.started_at,
                       (SELECT a.payload ->> '$.subject.title'
                        FROM threads t JOIN arrivals a ON a.source = t.source AND a.thread_key = t.key
                        WHERE t.subject_id = s.id ORDER BY a.id DESC LIMIT 1) AS title
                     -- One index for each half. With OR, D1 would read every item.
                     FROM (SELECT subject_id FROM states INDEXED BY states_waiting WHERE waiting
                           UNION SELECT subject_id FROM states INDEXED BY states_done
                             WHERE done_at > ?1 AND word_at <= done_until AND NOT hidden) listed
                       CROSS JOIN states st ON st.subject_id = listed.subject_id
                       JOIN subjects s ON s.id = st.subject_id
                       JOIN items i ON i.subject_id = s.id
                       JOIN items here ON here.id = coalesce(i.moved_to, i.id)
                       LEFT JOIN claims c ON c.item_id = coalesce(i.moved_to, i.id) AND c.ended_at IS NULL
                     -- What is done stays for Undo, also if someone starts to work on it.
                     WHERE (NOT st.waiting OR c.id IS NULL
                       OR (st.word_at > c.started_at AND c.started_at <= ?2))
                       AND here.ignored_at IS NULL AND s.repo_id NOT IN (SELECT repo_id FROM quiet_repositories)
                       AND st.subject_id NOT IN (SELECT subject_id FROM moved_to_quiet)
                     -- The old and the new place of a moved issue are one. The other
                     -- columns are from the row with the latest word.
                     GROUP BY coalesce(i.moved_to, i.id)
                     ORDER BY word_at DESC",
                    (now - UNDO).as_second(),
                    (now - UNSEEN).as_second(),
                ),
                sql!(
                    concat!(
                        "SELECT behind,
                           (SELECT count(*) FROM states CROSS JOIN subjects s ON s.id=subject_id
                            WHERE (hidden OR error IS NOT NULL) AND NOT hidden
                              AND s.repo_id NOT IN (SELECT repo_id FROM quiet_repositories)
                              AND subject_id NOT IN ",
                        ignored!(),
                        ") AS failed,
                           iif(behind, (SELECT count(*) FROM states JOIN subjects s ON s.id=subject_id
                             WHERE s.repo_id NOT IN (SELECT repo_id FROM quiet_repositories)
                               AND subject_id NOT IN (SELECT subject_id FROM moved_to_quiet)), NULL) AS total
                         FROM (SELECT count(*) AS behind FROM states CROSS JOIN subjects s ON s.id=subject_id
                           WHERE due_at <= ?1
                             AND s.repo_id NOT IN (SELECT repo_id FROM quiet_repositories)
                             AND subject_id NOT IN ",
                        ignored!(),
                        ")"
                    ),
                    (now - BEHIND).as_second(),
                ),
                sql!(concat!(
                    "SELECT i.id, s.repo_id, s.repo, s.type, CAST(s.ref AS INTEGER) AS number,
                       a.payload ->> '$.subject.title' AS title, st.error
                     FROM states st JOIN subjects s ON s.id = st.subject_id
                       LEFT JOIN items i ON i.subject_id = s.id AND i.moved_to IS NULL
                       LEFT JOIN arrivals a ON a.id = (SELECT max(a.id)
                         FROM threads t JOIN arrivals a ON a.source = t.source AND a.thread_key = t.key
                         WHERE t.subject_id = s.id)
                     WHERE (st.hidden OR st.error IS NOT NULL) AND st.hidden
                       AND s.repo_id NOT IN (SELECT repo_id FROM quiet_repositories)
                       AND st.subject_id NOT IN ",
                    ignored!(),
                    " ORDER BY a.id DESC"
                )),
                // GitHub's entry for a security report has no link and no number.
                sql!(
                    // A renamed repository is still the same. `repo` is its newest name,
                    // from the row with the latest time.
                    "SELECT repo, repo_id, count(DISTINCT key) AS count, max(updated_at) AS newest
                     FROM (SELECT t.key, a.updated_at,
                         a.payload ->> '$.repository.id' AS repo_id,
                         a.payload ->> '$.repository.full_name' AS repo
                       FROM threads t INDEXED BY threads_unrecognized
                         CROSS JOIN arrivals a ON a.source = t.source AND a.thread_key = t.key
                       WHERE t.subject_id IS NULL
                         AND a.payload ->> '$.subject.type' = 'RepositoryAdvisory')
                     WHERE repo IS NOT NULL AND (repo_id IS NULL OR repo_id NOT IN (SELECT repo_id FROM archived))
                     GROUP BY coalesce(repo_id, repo) ORDER BY newest DESC, repo"
                ),
                sql!(
                    "SELECT i.id, s.repo, s.type, CAST(s.ref AS INTEGER) AS number, i.ignored_at,
                       (SELECT a.payload ->> '$.subject.title'
                        FROM threads t JOIN arrivals a ON a.source = t.source AND a.thread_key = t.key
                        WHERE t.subject_id = s.id ORDER BY a.id DESC LIMIT 1) AS title
                     FROM items i INDEXED BY items_ignored CROSS JOIN subjects s ON s.id = i.subject_id
                     WHERE i.ignored_at IS NOT NULL AND i.moved_to IS NULL
                       AND s.repo_id NOT IN (SELECT repo_id FROM archived)
                     ORDER BY i.ignored_at DESC, i.id"
                ),
                sql!("SELECT repo_id, repo FROM ignored_repositories ORDER BY repo COLLATE NOCASE"),
            ])
            .await?;
        let item = |row: &Row| -> Result<WaitingItem> {
            let claim = match row.get("agent") {
                None | Some(Value::Null) => None,
                Some(_) => Some(claim(row)?),
            };
            let row: ItemRow = parse(row)?;
            let item = Item {
                id: row.id,
                repo: row.repo,
                kind: row.kind,
                number: row.number,
            };
            Ok(WaitingItem {
                created_at: row.created_at.filter(|_| row.private == 0),
                repo_id: row.repo_id,
                id: row.id,
                done: row.done != 0,
                name: item.to_string(),
                url: item.url(),
                title: row.title,
                by: row.word_by,
                since: Timestamp::from_second(row.word_at)?,
                // It can be from a time when the repository was public.
                text: row.word_text.filter(|_| row.private == 0),
                private: row.private != 0,
                closed: row.closed != 0,
                answered: row.answered.map(|answered| answered != 0),
                mine: row.mine.map(|mine| mine != 0),
                claim,
            })
        };
        let unseen = |row| -> Result<Unseen> {
            let row: UnseenRow = parse(row)?;
            let item = Item {
                id: row.id.unwrap_or_default(),
                repo: row.repo,
                kind: row.kind,
                number: row.number,
            };
            Ok(Unseen {
                id: row.id,
                repo_id: row.repo_id,
                name: item.to_string(),
                url: item.url(),
                title: row.title,
                why: row.error,
            })
        };
        let ignored = |row| -> Result<IgnoredItem> {
            let row: IgnoredRow = parse(row)?;
            let item = Item {
                id: row.id,
                repo: row.repo,
                kind: row.kind,
                number: row.number,
            };
            Ok(IgnoredItem {
                id: row.id,
                name: item.to_string(),
                url: item.url(),
                title: row.title,
                since: Timestamp::from_second(row.ignored_at)?,
            })
        };
        let reports = |row| -> Result<Reports> {
            let row: ReportsRow = parse(row)?;
            Ok(Reports {
                url: format!("https://github.com/{}/security/advisories", row.repo),
                repo: row.repo,
                repo_id: row.repo_id,
                count: row.count,
                newest: Timestamp::from_second(row.newest)?,
            })
        };
        let counts: Counts = one(&results[1])?;
        Ok(Waiting {
            items: results[0].iter().map(item).collect::<Result<_>>()?,
            behind: counts.behind,
            total: counts.total,
            failed: counts.failed,
            unseen: results[2].iter().map(unseen).collect::<Result<_>>()?,
            security: results[3].iter().map(reports).collect::<Result<_>>()?,
            ignored_repositories: results[5].iter().map(parse).collect::<Result<_>>()?,
            ignored: results[4].iter().map(ignored).collect::<Result<_>>()?,
        })
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;
    use guichet_core::{Kind, Link, Worker};

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    /// A notification about an issue arrives.
    fn notify(store: &Store, number: u32, second: i64) {
        notify_at(store, number, second, second);
    }

    fn notify_at(store: &Store, number: u32, updated: i64, second: i64) {
        let check = ready(store.begin_check(Kind::Quick, at(second))).unwrap();
        let body = format!(
            r#"[{{"id":"{number}","updated_at":"{}","reason":"mention",
              "subject":{{"title":"Example {number}","type":"Issue",
                "url":"https://api.github.com/repos/example/widget/issues/{number}"}},
              "repository":{{"id":5,"full_name":"example/widget"}}}}]"#,
            at(updated),
        );
        ready(store.save_page(check, &body, at(second))).unwrap();
    }

    #[test]
    fn a_direct_notification_reactivates_only_its_external_conversation() {
        let store = Store::in_memory().unwrap();
        ready(store.save_me("me", at(0))).unwrap();
        for number in 1..=3 {
            notify(&store, number, 100);
        }
        ready(store.db.batch(&[
            sql!("UPDATE arrivals SET reason='subscribed'"),
            sql!("UPDATE states SET error='retry', waiting=1"),
        ]))
        .unwrap();
        let due = || ready(store.due(at(300), 10)).unwrap();
        assert_eq!(due().len(), 3);
        ready(store.update_catalog(&[], &[], &[], at(101))).unwrap();
        assert!(due().is_empty());
        let page = ready(store.waiting(at(300))).unwrap();
        assert!(page.items.is_empty());
        assert_eq!(page.failed, 0);
        notify(&store, 2, 200);
        let items = due();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].number, 2);
        let history = ready(
            store
                .db
                .batch(&[sql!("SELECT count(*) AS n FROM arrivals")]),
        )
        .unwrap();
        assert_eq!(history[0][0]["n"], 4);
        ready(store.update_catalog(&[("example/widget".into(), 5)], &[], &[], at(201))).unwrap();
        assert_eq!(due().len(), 3);
    }

    fn hidden() -> Look {
        Look::Hidden {
            why: "it is gone".into(),
            can_change: false,
        }
    }

    fn waits(since: i64) -> Look {
        Look::Seen(State {
            word: Some(("someone".into(), at(since))),
            waiting: true,
            ..State::default()
        })
    }

    #[test]
    fn a_notification_makes_something_due_and_the_newest_comes_first() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        notify(&store, 2, 200);
        let due = |now, most| ready(store.due(at(now), most)).unwrap();
        let numbers = |now, most| due(now, most).iter().map(|d| d.number).collect::<Vec<_>>();
        assert_eq!(numbers(200, 9), [2, 1]);
        assert_eq!(numbers(200, 1), [2]);
        assert_eq!(numbers(199, 9), [1]);

        let look = |look: Look, again: Option<i64>| {
            let due = due(300, 1).remove(0);
            ready(store.looked(&due, &look, again.map(at), at(1000))).unwrap();
        };
        look(waits(150), Some(900));
        assert_eq!(numbers(899, 9), [1]);
        assert_eq!(numbers(900, 9), [2, 1]);
        look(Look::Seen(State::default()), None);
        assert!(numbers(899, 9).is_empty());
        // The same notification again is nothing new.
        notify(&store, 1, 100);
        assert!(numbers(899, 9).is_empty());
        notify(&store, 1, 400);
        assert_eq!(numbers(899, 9), [1]);
    }

    #[test]
    fn a_notification_during_a_look_isnt_lost() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(110), 1)).unwrap().remove(0);
        notify(&store, 1, 111);
        ready(store.looked(&due, &Look::Seen(State::default()), None, at(1000))).unwrap();
        assert_eq!(ready(store.due(at(111), 1)).unwrap().len(), 1);
    }

    #[test]
    fn a_slow_look_doesnt_replace_a_newer_one() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(110), 1)).unwrap().remove(0);
        ready(store.looked(&due, &Look::Seen(State::default()), None, at(1000))).unwrap();
        ready(store.looked(&due, &waits(90), Some(at(900)), at(1000))).unwrap();
        assert!(ready(store.waiting(at(0))).unwrap().items.is_empty());
        assert!(ready(store.due(at(999), 1)).unwrap().is_empty());
    }

    #[test]
    fn what_is_new_and_what_has_waited_longest_take_turns() {
        let store = Store::in_memory().unwrap();
        for number in 1..=5 {
            notify(&store, number, 100 + i64::from(number));
        }
        let due = |most| {
            let due = ready(store.due(at(200), most)).unwrap();
            due.iter().map(|d| d.number).collect::<Vec<_>>()
        };
        assert_eq!(due(9), [5, 1, 4, 2, 3]);
        assert_eq!(due(3), [5, 1, 4]);
    }

    #[test]
    fn a_notification_in_the_same_second_isnt_lost() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 90);
        let due = ready(store.due(at(90), 1)).unwrap().remove(0);
        ready(store.looked(&due, &waits(80), Some(at(100)), at(1000))).unwrap();
        let due = ready(store.due(at(100), 1)).unwrap().remove(0);
        for arrivals in 1..=3 {
            notify_at(&store, 1, 100 + arrivals, 100);
            ready(store.looked(&due, &Look::Seen(State::default()), None, at(1000))).unwrap();
            assert_eq!(ready(store.due(at(100), 1)).unwrap().len(), 1, "{arrivals}");
        }
    }

    #[test]
    fn a_busy_thread_is_saved_and_looked_at_again() {
        let store = Store::in_memory().unwrap();
        notify(&store, 7, 100);
        let event = |second| ready(store.look_soon(5, 7, at(second))).unwrap();
        let due = |second| ready(store.due(at(second), 9)).unwrap();
        let mut now = 100;
        for word in 1..=5 {
            // More events don't put a look off that is due.
            for second in now..now + 20 {
                event(second);
            }
            now += 20;
            let slow = due(now).remove(0);
            event(now);
            now += 1;
            let look = [waits(word), hidden(), Look::Unchanged][word as usize % 3].clone();
            ready(store.looked(&slow, &look, None, at(now))).unwrap();
            assert!(due(now + 9).is_empty());
            let next = due(now + 10);
            assert_eq!(next.len(), 1, "{look:?}");
            assert!(next[0].has_changed());
            if let Look::Seen(_) = look {
                let items = ready(store.waiting(at(now))).unwrap().items;
                assert_eq!(items[0].since, at(word));
            }
            // Another look that began at the same time comes too late.
            ready(store.looked(&slow, &waits(99), None, at(now))).unwrap();
            assert_eq!(due(now + 10).len(), 1);
        }
        let last = due(now + 10).remove(0);
        ready(store.looked(&last, &waits(6), None, at(now + 11))).unwrap();
        assert!(due(99_999).is_empty());
    }

    #[test]
    fn events_dont_repeat_a_failed_look_sooner() {
        let store = Store::in_memory().unwrap();
        notify(&store, 7, 100);
        let due = |second| ready(store.due(at(second), 9)).unwrap();
        let slow = due(100).remove(0);
        ready(store.look_soon(5, 7, at(100))).unwrap();
        let failed = Look::Failed("made up".into());
        ready(store.looked(&slow, &failed, Some(at(1900)), at(101))).unwrap();
        ready(store.look_soon(5, 7, at(200))).unwrap();
        assert!(due(1899).is_empty());
        assert!(due(1900)[0].has_changed());
    }

    #[test]
    fn an_event_repeats_a_look_that_had_no_access_sooner() {
        let store = Store::in_memory().unwrap();
        notify(&store, 7, 100);
        let due = |second| ready(store.due(at(second), 9)).unwrap();
        ready(store.looked(&due(100)[0], &hidden(), Some(at(9000)), at(101))).unwrap();
        ready(store.look_soon(5, 7, at(200))).unwrap();
        assert_eq!((due(209).len(), due(210).len()), (0, 1));
        // That one fails, so now it has to wait.
        let failed = Look::Failed("made up".into());
        ready(store.looked(&due(210)[0], &failed, Some(at(2000)), at(210))).unwrap();
        ready(store.look_soon(5, 7, at(300))).unwrap();
        assert_eq!((due(1999).len(), due(2000).len()), (0, 1));
        let waiting = ready(store.waiting(at(300))).unwrap();
        assert_eq!((waiting.failed, waiting.unseen.len()), (1, 0));
    }

    #[test]
    fn a_busy_repository_doesnt_push_out_what_has_waited_longest() {
        let store = Store::in_memory().unwrap();
        for number in 1..=9 {
            notify(&store, number, 100 + i64::from(number));
        }
        // These are due already, so they keep their place.
        for number in 5..=9 {
            ready(store.look_soon(5, number, at(300))).unwrap();
        }
        let due = |most| {
            let due = ready(store.due(at(400), most)).unwrap();
            due.iter().map(|d| d.number).collect::<Vec<_>>()
        };
        assert_eq!(due(4), [9, 1, 8, 2]);
    }

    #[test]
    fn an_event_reaches_all_places_of_a_moved_issue() {
        let (store, old, new) = two_places();
        moves(&store, new);
        assert_ne!(old, new);
        while let Some(due) = ready(store.due(at(9000), 1)).unwrap().pop() {
            ready(store.looked(&due, &waits(1), None, at(9000))).unwrap();
        }
        let due = |second| ready(store.due(at(second), 9)).unwrap().len();
        ready(store.look_soon(6, 2, at(9000))).unwrap();
        ready(store.look_soon(5, 20, at(9000))).unwrap();
        assert_eq!(due(9999), 0);
        ready(store.look_soon(5, 2, at(9000))).unwrap();
        assert_eq!(due(9010), 2);
    }

    #[test]
    fn an_event_doesnt_read_every_item() {
        let store = Store::in_memory().unwrap();
        ready(store.look_soon(5, 7, at(100))).unwrap();
        assert!(ready(store.due(at(999), 9)).unwrap().is_empty());
        let plan = ready(store.db.batch(&[sql!(
            "EXPLAIN QUERY PLAN SELECT i.moved_to FROM subjects s CROSS JOIN items i ON i.subject_id = s.id
             WHERE s.repo_id = 5 AND s.type IN ('Issue', 'PullRequest', 'Discussion') AND s.ref = '7'"
        )]))
        .unwrap();
        let plan = format!("{plan:?}");
        assert!(plan.contains("repo_id=? AND type=? AND ref=?"), "{plan}");
        assert!(!plan.contains("SCAN"), "{plan}");
    }

    #[test]
    fn archiving_hides_existing_work_without_losing_it() {
        let store = Store::in_memory().unwrap();
        for number in 1..=3 {
            notify(&store, number, 100);
            let due = ready(store.due(at(100), 1)).unwrap().remove(0);
            let look = if number == 2 { hidden() } else { waits(90) };
            ready(store.looked(&due, &look, Some(at(900)), at(100))).unwrap();
        }
        let link = Link::parse("example/widget#3").unwrap();
        let item = ready(store.find(&link)).unwrap().unwrap();
        let who = Worker {
            agent: "agent".into(),
            session: "one".into(),
        };
        ready(store.start(item.id, &who, false, at(200))).unwrap();
        let listed = || {
            let page = ready(store.waiting(at(3000))).unwrap();
            (
                page.items.len(),
                page.unseen.len(),
                ready(store.in_progress()).unwrap().len(),
                page.behind,
            )
        };
        let before = listed();
        assert_eq!(before, (1, 1, 1, 3));
        let renamed = [("example/renamed".into(), 5)];
        ready(store.update_catalog(&[], &renamed, &[], at(300))).unwrap();
        ready(store.catalog(&renamed, at(299))).unwrap();
        assert_eq!(listed(), (0, 0, 0, 0));
        ready(store.catalog(&renamed, at(301))).unwrap();
        assert_eq!(listed(), before);
    }

    #[test]
    fn notifications_can_identify_an_archive_outside_the_app() {
        let store = Store::in_memory().unwrap();
        let save = |archived, second| {
            let check = ready(store.begin_check(Kind::Quick, at(100))).unwrap();
            let body = format!(
                r#"[{{"id":"1","updated_at":"{}","reason":"subscribed",
              "subject":{{"type":"RepositoryAdvisory"}},
              "repository":{{"id":5,"full_name":"example/widget","archived":{archived}}}}}]"#,
                at(100)
            );
            ready(store.save_requested_page(check, &body, at(second), at(120))).unwrap();
        };
        save(true, 100);
        ready(store.catalog(&[], at(101))).unwrap();
        assert!(ready(store.waiting(at(102))).unwrap().security.is_empty());
        // Installing it as an active private repository clears the notification flag.
        ready(store.update_catalog(&[], &[], &[5], at(102))).unwrap();
        assert_eq!(ready(store.waiting(at(103))).unwrap().security.len(), 1);
        save(true, 101); // Older than the installation listing.
        let visible = || !ready(store.waiting(at(120))).unwrap().security.is_empty();
        assert!(visible());
        save(true, 105);
        save(false, 104);
        ready(store.catalog(&[("example/widget".into(), 5)], at(103))).unwrap();
        assert!(!visible());
        save(false, 110);
        ready(store.update_catalog(&[], &[("example/widget".into(), 5)], &[], at(109))).unwrap();
        assert!(visible());
    }

    #[test]
    fn security_reports_are_counted_for_each_repository() {
        let store = Store::in_memory().unwrap();
        let entry = |id: u32, updated, kind: &str, repo: &str| {
            format!(
                r#"{{"id":"{id}","updated_at":"{}","reason":"subscribed",
                  "subject":{{"title":"Example","type":"{kind}","url":null}},
                  "repository":{{"id":{},"full_name":"example/{repo}"}}}}"#,
                at(updated),
                repo.len(),
            )
        };
        let save = |entries: &[String]| {
            let check = ready(store.begin_check(Kind::Quick, at(500))).unwrap();
            let body = format!("[{}]", entries.join(","));
            ready(store.save_page(check, &body, at(500))).unwrap();
        };
        save(&[
            entry(1, 100, "RepositoryAdvisory", "widget"),
            entry(2, 200, "RepositoryAdvisory", "widget"),
            entry(3, 150, "RepositoryAdvisory", "lathe"),
            entry(4, 400, "SomethingNew", "lathe"),
        ]);
        // The same report again.
        save(&[entry(1, 300, "RepositoryAdvisory", "widget")]);
        let reports = |repo: &str, count, newest| Reports {
            repo: format!("example/{repo}"),
            repo_id: Some(repo.len() as i64),
            url: format!("https://github.com/example/{repo}/security/advisories"),
            count,
            newest: at(newest),
        };
        let found = ready(store.waiting(at(500))).unwrap().security;
        assert_eq!(found, [reports("widget", 2, 300), reports("lathe", 1, 150)]);
        // The repository gets another name, and one of its reports is written about again.
        save(&[entry(2, 350, "RepositoryAdvisory", "gadget")]);
        let found = ready(store.waiting(at(500))).unwrap().security;
        assert_eq!(found, [reports("gadget", 2, 350), reports("lathe", 1, 150)]);
    }

    /// The numbers that are listed, and whether each is done.
    fn listed(store: &Store, now: i64) -> Vec<(String, bool)> {
        let items = ready(store.waiting(at(now))).unwrap().items;
        items.into_iter().map(|i| (i.name, i.done)).collect()
    }

    #[test]
    fn nothing_to_do_lasts_until_someone_writes_again() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let look = |look: &Look, now, again: Option<i64>| {
            let due = ready(store.due(at(now), 1)).unwrap().remove(0);
            ready(store.looked(&due, look, again.map(at), at(1000))).unwrap();
            due.waits(look)
        };
        assert!(look(&waits(50), 100, Some(700)));
        let widget = |done| vec![("example/widget#1".to_string(), done)];
        assert_eq!(listed(&store, 700), widget(false));
        let id = ready(store.waiting(at(700))).unwrap().items[0].id;

        // Someone wrote after what the page showed.
        ready(store.nothing_to_do(id, at(49), at(700))).unwrap();
        ready(store.nothing_to_do(id + 1, at(50), at(700))).unwrap();
        assert_eq!(listed(&store, 700), widget(false));

        ready(store.nothing_to_do(id, at(50), at(700))).unwrap();
        assert_eq!(listed(&store, 700), widget(true));
        assert_eq!(listed(&store, 700 + 599), widget(true));
        assert!(listed(&store, 700 + 600).is_empty());
        // The same last word doesn't bring it back, and nothing has to look again.
        assert!(!look(&Look::Unchanged, 700, Some(800)));
        assert!(!look(&waits(50), 800, Some(900)));
        assert!(listed(&store, 1300).is_empty());
        // A new one does.
        assert!(look(&waits(51), 900, Some(1000)));
        assert_eq!(listed(&store, 900), widget(false));
    }

    #[test]
    fn ignore_an_inaccessible_item_or_its_whole_repository() {
        let store = Store::in_memory().unwrap();
        let page = || ready(store.waiting(at(500))).unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(100), 1)).unwrap().remove(0);
        ready(store.looked(&due, &hidden(), None, at(100))).unwrap();
        let item = &page().unseen[0];
        ready(store.ignore(item.id.unwrap(), at(101))).unwrap();
        assert!(page().unseen.is_empty());
        ready(store.ignore_repository(item.repo_id, true)).unwrap();
        ready(store.unignore(item.id.unwrap(), at(102))).unwrap();
        notify(&store, 2, 200);
        assert_eq!(page().behind, 0);
        let due = ready(store.due(at(200), 2)).unwrap();
        for d in due {
            let look = if d.number == 1 { hidden() } else { waits(200) };
            ready(store.looked(&d, &look, None, at(200))).unwrap();
        }
        assert_eq!(page().ignored_repositories[0].repo, "example/widget");
        assert!(page().items.is_empty() && page().unseen.is_empty());
        let check = ready(store.begin_check(Kind::Quick, at(300))).unwrap();
        let renamed = r#"[{"id":"3","updated_at":"1970-01-01T00:05:00Z","reason":"mention",
          "subject":{"type":"Issue","url":"https://api.github.com/repos/example/new/issues/3"},
          "repository":{"id":5,"full_name":"example/new"}}]"#;
        ready(store.save_page(check, renamed, at(300))).unwrap();
        assert_eq!(page().ignored_repositories[0].repo, "example/new");
        ready(store.ignore_repository(item.repo_id, false)).unwrap();
        assert_eq!(page().unseen.len(), 1);
        assert_eq!(page().items.len(), 1);
    }

    #[test]
    fn what_is_ignored_stays_away_whoever_writes() {
        let store = Store::in_memory().unwrap();
        let written = |second| {
            notify(&store, 1, second);
            let due = ready(store.due(at(second), 1)).unwrap().remove(0);
            let look = waits(second);
            let again = due.waits(&look).then(|| at(second + 600));
            ready(store.looked(&due, &look, again, at(second))).unwrap();
            again.is_some()
        };
        let ignored = || {
            let ignored = ready(store.waiting(at(0))).unwrap().ignored;
            let of = |i: IgnoredItem| (i.name, i.title, i.since);
            ignored.into_iter().map(of).collect::<Vec<_>>()
        };
        let listed = |now| ready(store.waiting(at(now))).unwrap().items.len();
        assert!(written(100));
        assert_eq!((listed(100), ignored()), (1, vec![]));
        let id = ready(store.waiting(at(100))).unwrap().items[0].id;
        for second in [200, 300] {
            ready(store.ignore(id, at(second))).unwrap();
        }
        let widget = (
            "example/widget#1".to_string(),
            Some("Example 1".to_string()),
            at(200),
        );
        assert_eq!(ignored(), [widget]);
        assert_eq!(listed(300), 0);
        // Nobody has to look again without a notification.
        assert!(!written(900));
        assert_eq!(listed(900), 0);
        assert!(ready(store.due(at(99999), 1)).unwrap().is_empty());

        ready(store.unignore(id, at(1000))).unwrap();
        assert_eq!((listed(1000), ignored()), (1, vec![]));
        assert_eq!(ready(store.due(at(1000), 1)).unwrap().len(), 1);
        // Without anything to take back, there is no reason to look.
        assert!(written(1100));
        ready(store.unignore(id, at(1200))).unwrap();
        assert!(ready(store.due(at(1200), 1)).unwrap().is_empty());
    }

    #[test]
    fn what_is_ignored_doesnt_make_the_page_unsure() {
        for look in [Look::Failed("GitHub answered 500".into()), hidden()] {
            let store = Store::in_memory().unwrap();
            for number in [1, 2, 3] {
                notify(&store, number, 100);
            }
            let find = |number| {
                let link = Link::parse(&format!("example/widget#{number}")).unwrap();
                ready(store.find(&link)).unwrap().unwrap().id
            };
            let unsure = || {
                let w = ready(store.waiting(at(900))).unwrap();
                (w.behind, w.failed + w.unseen.len() as i64)
            };
            // 1 was moved to 2.
            let (new, other) = (find(2), find(3));
            ready(store.moved(&Link::parse("example/widget#1").unwrap(), new, at(100))).unwrap();
            assert_eq!(unsure(), (3, 0));
            ready(store.ignore(new, at(100))).unwrap();
            assert_eq!(unsure(), (1, 0));

            for due in ready(store.due(at(100), 3)).unwrap() {
                ready(store.looked(&due, &look, Some(at(5000)), at(100))).unwrap();
            }
            assert_eq!(unsure(), (0, 1), "{look:?}");
            ready(store.ignore(other, at(100))).unwrap();
            assert_eq!(unsure(), (0, 0), "{look:?}");
        }
    }

    #[test]
    fn a_moved_issue_stays_ignored() {
        let store = Store::in_memory().unwrap();
        for number in [1, 2] {
            notify(&store, number, 100);
        }
        for due in ready(store.due(at(100), 2)).unwrap() {
            ready(store.looked(&due, &waits(50), None, at(100))).unwrap();
        }
        let find = |number| {
            let link = Link::parse(&format!("example/widget#{number}")).unwrap();
            ready(store.find(&link)).unwrap().unwrap().id
        };
        let (old, new) = (find(1), find(2));
        ready(store.ignore(old, at(100))).unwrap();
        ready(store.moved(&Link::parse("example/widget#1").unwrap(), new, at(200))).unwrap();
        let waiting = |now| ready(store.waiting(at(now))).unwrap();
        assert!(waiting(900).items.is_empty());
        let names = |w: Waiting| w.ignored.into_iter().map(|i| i.name).collect::<Vec<_>>();
        assert_eq!(names(waiting(900)), ["example/widget#2"]);
        // An old page still knows it by its old place.
        ready(store.unignore(old, at(900))).unwrap();
        assert_eq!(waiting(900).items.len(), 1);
        assert!(names(waiting(900)).is_empty());
        // The old place counts again too.
        for due in ready(store.due(at(900), 2)).unwrap() {
            ready(store.looked(&due, &hidden(), None, at(900))).unwrap();
        }
        assert_eq!(waiting(900).unseen.len(), 2);
    }

    #[test]
    fn a_look_that_began_before_doesnt_bring_it_back() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = |now| ready(store.due(at(now), 1)).unwrap().remove(0);
        ready(store.looked(&due(100), &waits(50), Some(at(700)), at(1000))).unwrap();
        let slow = due(700);
        let id = ready(store.waiting(at(700))).unwrap().items[0].id;
        ready(store.nothing_to_do(id, at(50), at(701))).unwrap();
        ready(store.looked(&slow, &waits(50), Some(at(1300)), at(1000))).unwrap();
        assert_eq!(listed(&store, 701)[0].1, true);
    }

    #[test]
    fn undo_puts_it_back_and_looks_again() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(100), 1)).unwrap().remove(0);
        let mut seen = waits(50);
        if let Look::Seen(state) = &mut seen {
            state.etag = Some("one".into());
        }
        ready(store.looked(&due, &seen, None, at(1000))).unwrap();
        let id = ready(store.waiting(at(100))).unwrap().items[0].id;
        // There is nothing to take back yet.
        ready(store.undo(id, at(100))).unwrap();
        assert!(ready(store.due(at(200), 1)).unwrap().is_empty());
        ready(store.nothing_to_do(id, at(50), at(200))).unwrap();
        ready(store.undo(id, at(300))).unwrap();
        assert_eq!(listed(&store, 300)[0].1, false);
        // GitHub has to say who wrote last, and not only that nothing has changed.
        let due = ready(store.due(at(300), 1)).unwrap().remove(0);
        assert_eq!(due.etag, None);
        assert!(due.waits(&seen));
    }

    #[test]
    fn undo_during_a_look_leads_to_another_one() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = |now| ready(store.due(at(now), 1)).unwrap().remove(0);
        ready(store.looked(&due(100), &waits(50), Some(at(700)), at(1000))).unwrap();
        let id = ready(store.waiting(at(700))).unwrap().items[0].id;
        ready(store.nothing_to_do(id, at(50), at(690))).unwrap();
        // This one doesn't want to look again, because there is nothing to do.
        let slow = due(700);
        ready(store.undo(id, at(701))).unwrap();
        ready(store.looked(&slow, &Look::Unchanged, None, at(1000))).unwrap();
        assert_eq!(listed(&store, 701)[0].1, false);
        assert_eq!(due(701).etag, None);
    }

    #[test]
    fn what_github_hides_after_nothing_to_do_is_gone() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = |now| ready(store.due(at(now), 1)).unwrap().remove(0);
        ready(store.looked(&due(100), &waits(50), Some(at(200)), at(1000))).unwrap();
        let id = ready(store.waiting(at(200))).unwrap().items[0].id;
        ready(store.nothing_to_do(id, at(50), at(200))).unwrap();
        ready(store.looked(&due(200), &hidden(), Some(at(210)), at(1000))).unwrap();
        assert!(listed(&store, 201).is_empty());
        // Also if the next look fails.
        let failed = Look::Failed("made up".into());
        ready(store.looked(&due(210), &failed, Some(at(900)), at(1000))).unwrap();
        assert!(listed(&store, 211).is_empty());
        ready(store.undo(id, at(211))).unwrap();
        assert!(listed(&store, 211).is_empty());
    }

    #[test]
    fn undo_doesnt_bring_back_a_word_that_is_gone() {
        for gone in [Look::Seen(State::default()), hidden()] {
            let store = Store::in_memory().unwrap();
            notify(&store, 1, 100);
            let due = |now| ready(store.due(at(now), 1)).unwrap().remove(0);
            ready(store.looked(&due(100), &waits(50), Some(at(200)), at(1000))).unwrap();
            let id = ready(store.waiting(at(200))).unwrap().items[0].id;
            ready(store.nothing_to_do(id, at(50), at(200))).unwrap();
            ready(store.looked(&due(200), &gone, None, at(1000))).unwrap();
            ready(store.undo(id, at(201))).unwrap();
            assert!(listed(&store, 201).is_empty(), "{gone:?}");
            assert_eq!(due(201).number, 1);
        }
    }

    #[test]
    fn undo_is_there_while_someone_works_on_it() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(100), 1)).unwrap().remove(0);
        ready(store.looked(&due, &waits(50), None, at(1000))).unwrap();
        let id = ready(store.waiting(at(100))).unwrap().items[0].id;
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        ready(store.nothing_to_do(id, at(50), at(100))).unwrap();
        ready(store.start(id, &who, false, at(101))).unwrap();
        let widget = |done| vec![("example/widget#1".to_string(), done)];
        assert_eq!(listed(&store, 102), widget(true));
        ready(store.undo(id, at(102))).unwrap();
        assert!(listed(&store, 102).is_empty());
        ready(store.stop(id, Some(&who), at(103))).unwrap();
        assert_eq!(listed(&store, 103), widget(false));
    }

    #[test]
    fn nothing_to_do_counts_in_a_place_that_wasnt_looked_at() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        notify(&store, 2, 100);
        let due = |number| {
            let due = ready(store.due(at(100), 9)).unwrap();
            due.into_iter().find(|d| d.number == number).unwrap()
        };
        ready(store.looked(&due(2), &waits(50), None, at(1000))).unwrap();
        let link = |text| guichet_core::Link::parse(text).unwrap();
        let id = ready(store.waiting(at(100))).unwrap().items[0].id;
        ready(store.moved(&link("example/widget#1"), id, at(100))).unwrap();

        ready(store.nothing_to_do(id, at(50), at(100))).unwrap();
        // GitHub leads from the old place to the new one, so this finds the same word.
        let old = due(1);
        assert!(!old.waits(&waits(50)));
        ready(store.looked(&old, &waits(50), None, at(1000))).unwrap();
        assert!(listed(&store, 9000).is_empty());
        // Undo counts in both places too.
        ready(store.undo(id, at(200))).unwrap();
        let both = ready(store.due(at(200), 9)).unwrap();
        assert!(both.len() == 2 && both.iter().all(|d| d.waits(&waits(50))));
    }

    #[test]
    fn undo_doesnt_bring_back_an_old_place_where_nobody_waited() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        notify(&store, 2, 100);
        let look = |number, look: &Look| {
            let due = ready(store.due(at(200), 9)).unwrap();
            let due = due.into_iter().find(|d| d.number == number).unwrap();
            ready(store.looked(&due, look, None, at(1000))).unwrap();
        };
        let answered = |second| {
            Look::Seen(State {
                word: Some(("me".into(), at(second))),
                ..State::default()
            })
        };
        look(1, &answered(40));
        look(2, &waits(50));
        let link = |text| guichet_core::Link::parse(text).unwrap();
        let id = ready(store.waiting(at(100))).unwrap().items[0].id;
        ready(store.moved(&link("example/widget#1"), id, at(100))).unwrap();
        ready(store.nothing_to_do(id, at(50), at(100))).unwrap();
        ready(store.undo(id, at(101))).unwrap();
        assert_eq!(
            listed(&store, 101),
            [("example/widget#2".to_string(), false)]
        );
        // The user has answered in the new place. The old one isn't looked at yet.
        look(2, &answered(60));
        assert!(listed(&store, 101).is_empty());
    }

    #[test]
    fn undo_doesnt_bring_back_what_was_closed_since() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = |now| ready(store.due(at(now), 1)).unwrap().remove(0);
        ready(store.looked(&due(100), &waits(50), Some(at(200)), at(1000))).unwrap();
        let id = ready(store.waiting(at(200))).unwrap().items[0].id;
        ready(store.nothing_to_do(id, at(50), at(200))).unwrap();
        // The last word is the same, but closing it has answered that.
        let closed = Look::Seen(State {
            word: Some(("someone".into(), at(50))),
            closed: true,
            ..State::default()
        });
        ready(store.looked(&due(200), &closed, Some(at(900)), at(1000))).unwrap();
        assert!(listed(&store, 201).is_empty());
        ready(store.undo(id, at(201))).unwrap();
        assert!(listed(&store, 201).is_empty());
        // It still looks again, and what is written after that counts.
        ready(store.looked(&due(201), &waits(60), None, at(1000))).unwrap();
        assert_eq!(listed(&store, 201)[0].1, false);
    }

    /// Two places of an issue, and someone waits in both with the same word.
    fn two_places() -> (Store, i64, i64) {
        let store = Store::in_memory().unwrap();
        for number in [1, 2] {
            notify(&store, number, 100);
            let due = ready(store.due(at(100), 1)).unwrap().remove(0);
            ready(store.looked(&due, &waits(50), None, at(1000))).unwrap();
        }
        let items = ready(store.waiting(at(100))).unwrap().items;
        let id = |name: &str| items.iter().find(|item| item.name == name).unwrap().id;
        let (old, new) = (id("example/widget#1"), id("example/widget#2"));
        (store, old, new)
    }

    fn moves(store: &Store, id: i64) {
        let link = guichet_core::Link::parse("example/widget#1").unwrap();
        ready(store.moved(&link, id, at(150))).unwrap();
    }

    #[test]
    fn a_page_from_before_the_move_works_too() {
        let (store, old, new) = two_places();
        moves(&store, new);
        ready(store.nothing_to_do(old, at(50), at(200))).unwrap();
        assert_eq!(listed(&store, 200).len(), 1);
        assert!(listed(&store, 200)[0].1);
        assert!(listed(&store, 9000).is_empty());
        ready(store.undo(old, at(201))).unwrap();
        assert_eq!(listed(&store, 9000).len(), 1);
        assert!(!listed(&store, 9000)[0].1);
    }

    #[test]
    fn nothing_to_do_lasts_when_the_move_is_found_later() {
        // Whichever place the user saw.
        for in_old in [true, false] {
            let (store, old, new) = two_places();
            let id = if in_old { old } else { new };
            ready(store.nothing_to_do(id, at(50), at(120))).unwrap();
            moves(&store, new);
            assert_eq!(listed(&store, 150).len(), 1);
            assert!(listed(&store, 150)[0].1, "{in_old}");
            assert!(listed(&store, 9000).is_empty());
            // Another look finds the same word, and later a new one.
            let look = |second| {
                notify(&store, 2, 160 + second);
                let due = ready(store.due(at(9000), 1)).unwrap().remove(0);
                ready(store.looked(&due, &waits(second), None, at(1000))).unwrap();
            };
            look(50);
            assert!(listed(&store, 9000).is_empty());
            ready(store.undo(new, at(300))).unwrap();
            assert!(!listed(&store, 9000)[0].1);
            ready(store.nothing_to_do(new, at(50), at(310))).unwrap();
            look(51);
            assert!(!listed(&store, 9000)[0].1);
        }
        // Something newer in the other place still waits.
        let (store, old, new) = two_places();
        notify(&store, 2, 130);
        let due = ready(store.due(at(130), 1)).unwrap().remove(0);
        ready(store.looked(&due, &waits(60), None, at(1000))).unwrap();
        ready(store.nothing_to_do(old, at(50), at(140))).unwrap();
        moves(&store, new);
        assert!(!listed(&store, 9000)[0].1);
    }

    #[test]
    fn a_tap_doesnt_read_every_item() {
        let store = Store::in_memory().unwrap();
        let plan = ready(store.db.batch(&[sql!(
            concat!(
                "EXPLAIN QUERY PLAN SELECT * FROM states WHERE subject_id IN ",
                places!()
            ),
            1
        )]))
        .unwrap();
        let plan = format!("{plan:?}");
        assert!(plan.contains("items_by_new_place"), "{plan}");
        assert!(!plan.contains("SCAN"), "{plan}");
    }

    #[test]
    fn archived_destination_hides_the_old_place_too() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let due = ready(store.due(at(100), 1)).unwrap().remove(0);
        ready(store.looked(&due, &waits(90), Some(at(900)), at(100))).unwrap();
        let check = ready(store.begin_check(Kind::Quick, at(101))).unwrap();
        let body = format!(
            r#"[{{"id":"2","updated_at":"{}","reason":"mention",
          "subject":{{"type":"Issue","url":"https://api.github.com/repos/example/new/issues/2"}},
          "repository":{{"id":6,"full_name":"example/new"}}}}]"#,
            at(101)
        );
        ready(store.save_page(check, &body, at(101))).unwrap();
        let new = ready(store.find(&Link::parse("example/new#2").unwrap()))
            .unwrap()
            .unwrap();
        ready(store.moved(&Link::parse("example/widget#1").unwrap(), new.id, at(102))).unwrap();
        assert_eq!(listed(&store, 103).len(), 1);
        ready(store.update_catalog(&[], &[("example/new".into(), 6)], &[], at(104))).unwrap();
        let page = ready(store.waiting(at(2000))).unwrap();
        assert!(page.items.is_empty());
        assert_eq!(page.behind, 0);
    }

    #[test]
    fn a_moved_issue_is_listed_once() {
        let store = Store::in_memory().unwrap();
        for number in [1, 2] {
            notify(&store, number, 100);
            let due = ready(store.due(at(100), 9)).unwrap();
            let due = due.iter().find(|d| d.number == u64::from(number)).unwrap();
            ready(store.looked(due, &waits(50 + i64::from(number)), Some(at(900)), at(1000)))
                .unwrap();
        }
        let link = |text| guichet_core::Link::parse(text).unwrap();
        let new = ready(store.find(&link("example/widget#2")))
            .unwrap()
            .unwrap();
        ready(store.moved(&link("example/widget#1"), new.id, at(100))).unwrap();
        let items = ready(store.waiting(at(0))).unwrap().items;
        let names: Vec<_> = items.iter().map(|i| (&i.name[..], i.since)).collect();
        assert_eq!(names, [("example/widget#2", at(52))]);
        // Nothing to do there is nothing to do in both places.
        ready(store.nothing_to_do(items[0].id, at(52), at(100))).unwrap();
        assert_eq!(
            listed(&store, 100),
            [("example/widget#2".to_string(), true)]
        );
        assert!(listed(&store, 9000).is_empty());
    }

    #[test]
    fn a_reply_that_a_worker_leaves_for_hours_is_shown() {
        const HOUR: i64 = 3600;
        // When it was claimed and written to, and when the user looks.
        for (word, looked, shown) in [
            (HOUR + 1, 5 * HOUR, true),
            (HOUR + 1, 5 * HOUR - 1, false),
            // They have seen it when they began.
            (HOUR, 9 * HOUR, false),
        ] {
            let store = Store::in_memory().unwrap();
            notify(&store, 7, 10);
            let due = ready(store.due(at(10), 1)).unwrap().remove(0);
            ready(store.looked(&due, &waits(word), None, at(10))).unwrap();
            let link = guichet_core::Link::parse("example/widget#7").unwrap();
            let item = ready(store.find(&link)).unwrap().unwrap();
            let who = Worker {
                agent: "claude".into(),
                session: "one".into(),
            };
            ready(store.start(item.id, &who, false, at(HOUR))).unwrap();
            let items = ready(store.waiting(at(looked))).unwrap().items;
            assert_eq!(items.len(), usize::from(shown), "{word} {looked}");
            if shown {
                let claim = items[0].claim.as_ref().unwrap();
                assert_eq!((&claim.by, claim.since), (&who, at(HOUR)));
            }
            // Without the claim, it is there as always.
            ready(store.stop(item.id, None, at(looked))).unwrap();
            let items = ready(store.waiting(at(looked))).unwrap().items;
            assert!(items.len() == 1 && items[0].claim.is_none());
        }
    }

    #[test]
    fn what_someone_works_on_waits_for_nobody() {
        let store = Store::in_memory().unwrap();
        for number in 1..=3 {
            notify(&store, number, 100);
            let due = ready(store.due(at(100), 9)).unwrap();
            let due = due.iter().find(|d| d.number == u64::from(number)).unwrap();
            ready(store.looked(due, &waits(i64::from(number)), Some(at(900)), at(1000))).unwrap();
        }
        let waiting = |now| ready(store.waiting(at(now))).unwrap();
        let names = || {
            waiting(0)
                .items
                .into_iter()
                .map(|i| i.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(),
            ["example/widget#3", "example/widget#2", "example/widget#1"]
        );
        assert_eq!(waiting(0).items[0].title.as_deref(), Some("Example 3"));

        let link = guichet_core::Link::parse("example/widget#2").unwrap();
        let item = ready(store.find(&link)).unwrap().unwrap();
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        ready(store.start(item.id, &who, false, at(200))).unwrap();
        assert_eq!(names(), ["example/widget#3", "example/widget#1"]);
        ready(store.stop(item.id, Some(&who), at(300))).unwrap();
        assert_eq!(names().len(), 3);
        // It is looked at soon, because it comes back with what was known.
        assert!(ready(store.due(at(309), 9)).unwrap().is_empty());
        let due = ready(store.due(at(310), 9)).unwrap();
        assert_eq!((due.len(), due[0].number), (1, 2));
        ready(store.looked(&due[0], &Look::Unchanged, Some(at(900)), at(1000))).unwrap();

        // The page says what it doesn't know.
        let unsure = |now| {
            let waiting = waiting(now);
            (waiting.behind, waiting.failed, waiting.unseen.len())
        };
        assert_eq!((unsure(900), unsure(900 + 180)), ((0, 0, 0), (3, 0, 0)));
        assert_eq!((waiting(900).total, waiting(1080).total), (None, Some(3)));
        for (look, failed, unseen) in [
            (Look::Failed("GitHub answered 500".into()), 1, 0),
            (Look::Unchanged, 0, 0),
            (hidden(), 0, 1),
        ] {
            let due = ready(store.due(at(900), 1)).unwrap().remove(0);
            ready(store.looked(&due, &look, Some(at(900)), at(1000))).unwrap();
            assert_eq!(unsure(900), (0, failed, unseen), "{look:?}");
        }
        let unseen = waiting(900).unseen.remove(0);
        assert_eq!(
            unseen.title,
            Some(unseen.name.replace("example/widget#", "Example "))
        );
        assert_eq!(names().len(), 2);
    }

    #[test]
    fn a_look_only_ends_the_claim_that_it_was_about() {
        let store = Store::in_memory().unwrap();
        notify(&store, 7, 100);
        let link = Link::parse("example/widget#7").unwrap();
        let item = ready(store.find(&link)).unwrap().unwrap().id;
        let who = Worker {
            agent: "claude".into(),
            session: "one".into(),
        };
        let start = |second| ready(store.start(item, &who, false, at(second))).unwrap();
        let over = Look::Seen(State {
            over: true,
            ..State::default()
        });
        start(200);
        let due = ready(store.due(at(300), 1)).unwrap().remove(0);
        assert_eq!(due.claimed_at(), Some(at(200)));
        // The session goes on during the look.
        start(301);
        ready(store.looked(&due, &over, Some(at(400)), at(302))).unwrap();
        assert_eq!(ready(store.claims_of(item)).unwrap(), [Some(301), None]);
        let due = ready(store.due(at(400), 1)).unwrap().remove(0);
        ready(store.looked(&due, &over, None, at(401))).unwrap();
        assert_eq!(
            ready(store.claims_of(item)).unwrap(),
            [Some(301), Some(401)]
        );
    }

    #[test]
    fn a_private_text_is_neither_saved_nor_shown() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let see = |private, second| {
            let due = ready(store.due(at(second), 1)).unwrap().remove(0);
            let look = Look::Seen(State {
                word: Some(("someone".into(), at(50))),
                text: Some("Said".into()),
                waiting: true,
                private,
                ..State::default()
            });
            ready(store.looked(&due, &look, Some(at(second + 1)), at(1000))).unwrap();
            let item = ready(store.waiting(at(900))).unwrap().items.remove(0);
            (item.private, item.text)
        };
        let saved = || {
            let ask = sql!("SELECT word_text FROM states");
            ready(store.db.batch(&[ask])).unwrap()[0][0]["word_text"].clone()
        };
        assert_eq!(see(false, 100), (false, Some("Said".into())));
        // It became private, and then public again. No notification said so.
        assert_eq!((see(true, 101), saved()), ((true, None), Value::Null));
        assert!(ready(store.due(at(102), 1)).unwrap()[0].was_private());
        assert_eq!(see(false, 102), (false, Some("Said".into())));
        // What was saved before is removed once guichet can't see it anymore.
        let due = ready(store.due(at(103), 1)).unwrap().remove(0);
        ready(store.looked(&due, &hidden(), None, at(1000))).unwrap();
        assert_eq!(saved(), Value::Null);
    }

    #[test]
    fn a_look_from_before_the_access_changed_doesnt_count() {
        let store = Store::in_memory().unwrap();
        notify(&store, 1, 100);
        let under_way = ready(store.due(at(100), 1)).unwrap().remove(0);
        ready(store.access_changed(at(101))).unwrap();
        ready(store.looked(&under_way, &hidden(), Some(at(5000)), at(102))).unwrap();
        let again = ready(store.due(at(102), 1)).unwrap().remove(0);
        ready(store.looked(&again, &hidden(), Some(at(5000)), at(103))).unwrap();
        assert!(ready(store.due(at(103), 1)).unwrap().is_empty());
    }

    #[test]
    fn what_guichet_couldnt_see_is_looked_at_again() {
        let store = Store::in_memory().unwrap();
        for number in [1, 2, 3] {
            notify(&store, number, 100 + i64::from(number));
        }
        // 3 is gone, 2 needs a permission, and an older version saw 1.
        for again in [None, Some(at(5000)), None] {
            let due = ready(store.due(at(103), 1)).unwrap().remove(0);
            ready(store.looked(&due, &hidden(), again, at(103))).unwrap();
        }
        let old = "UPDATE states SET error = NULL WHERE subject_id =
            (SELECT id FROM subjects WHERE ref = '1')";
        ready(store.db.batch(&[sql!(old)])).unwrap();
        let due = |second| {
            let mut due = ready(store.due(at(second), 9)).unwrap();
            due.sort_by_key(|due| due.number);
            due.iter().map(|due| due.number).collect::<Vec<_>>()
        };
        assert!(due(200).is_empty());
        ready(store.look_at_unexplained(at(200))).unwrap();
        assert_eq!(due(200), [1]);
        ready(store.access_changed(at(300))).unwrap();
        assert_eq!(due(300), [1, 2]);
        let unseen = ready(store.waiting(at(300))).unwrap().unseen;
        let whys: Vec<_> = unseen.iter().map(|one| one.why.as_deref()).collect();
        assert_eq!(whys, [Some("it is gone"), Some("it is gone"), None]);
    }
}
