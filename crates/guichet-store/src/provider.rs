//! A provider owns the lifetime of each incident. The operator decides when it needs attention.
use crate::{Row, Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Incident {
    pub id: String,
    pub resource: String,
    pub kind: String,
    pub seq: u32,
    pub state: String,
    pub title: String,
}

#[derive(Deserialize)]
pub struct Dispatch {
    pub seconds: u32,
    pub shared: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Investigation {
    pub item: i64,
    pub by: guichet_core::Worker,
    pub action: String,
    pub note: Option<String>,
}

impl Investigation {
    pub(crate) fn target(&self) -> Option<(i64, i64, &str)> {
        let (run, attempt) = self.note.as_deref()?.split_once('/')?;
        let (attempt, reference) = attempt.split_once('@').unwrap_or((attempt, "main"));
        let run = run.parse().ok()?;
        let attempt = attempt.parse().ok()?;
        (run > 0 && attempt > 0 && !reference.is_empty() && reference.len() <= 255)
            .then_some((run, attempt, reference))
    }
}

impl Store {
    /// The authenticated connection and its delay come from configuration, never the report.
    /// A cancellation can arrive first. Keep it so a late open cannot resurrect the incident.
    pub async fn record_incident(
        &self,
        provider: &str,
        delay: u32,
        report: &Incident,
        now: Timestamp,
    ) -> Result<bool> {
        self.route_incident(provider, delay, None, report, now)
            .await
    }

    /// Freeze the operator's routing decision on first delivery, including retries.
    pub async fn route_incident(
        &self,
        provider: &str,
        delay: u32,
        dispatch: Option<Dispatch>,
        report: &Incident,
        now: Timestamp,
    ) -> Result<bool> {
        let window = dispatch.as_ref().map(|d| d.seconds);
        let shared = i64::from(dispatch.is_some_and(|d| d.shared));
        let Incident {
            id,
            resource,
            kind,
            seq,
            state,
            title,
        } = report;
        let key = serde_json::to_string(&(provider, id))?;
        let at = now.as_second();
        let result = self.db.batch(&[
            sql!("INSERT INTO items(provider_key,created_at) VALUES (?1,?2)
                  ON CONFLICT(provider_key) WHERE provider_key IS NOT NULL DO NOTHING", key, at),
            sql!("INSERT INTO provider_work(item,provider,external_id,resource,kind,due,seq,state,title,updated,agent_until,shared)
                  SELECT id,?2,?3,?4,?5,created_at+?6,?7,?8,?9,?10,created_at+?6+?11,?12 FROM items WHERE provider_key=?1
                  ON CONFLICT(item) DO UPDATE SET seq=excluded.seq,state=excluded.state,
                    title=excluded.title,updated=excluded.updated
                  WHERE provider_work.state='open' AND provider_work.seq<excluded.seq
                    AND provider_work.resource=excluded.resource AND provider_work.kind=excluded.kind",
                  key, provider, id, resource, kind, delay, seq, state, title, at, window, shared),
            sql!("INSERT INTO provider_history(item,seq,state,title,received)
                  SELECT item,seq,state,title,updated FROM provider_work
                  WHERE item=(SELECT id FROM items WHERE provider_key=?1)
                  ON CONFLICT(item,seq) DO NOTHING", key),
            sql!("SELECT 1 FROM provider_work WHERE item=(SELECT id FROM items WHERE provider_key=?1)
                  AND resource=?2 AND kind=?3 AND seq=?4 AND state=?5 AND title=?6",
                  key, resource, kind, seq, state, title),
        ]).await?;
        Ok(!result[3].is_empty())
    }

    /// One extra row tells the reader when the inbox is incomplete.
    pub async fn incidents(&self, now: Timestamp) -> Result<Vec<Row>> {
        let mut rows = self.db.batch(&[sql!(
            "SELECT item,provider,external_id,resource,kind,due,seq,state,title,updated,agent,activity,note,outcome,agent_until
             FROM provider_work WHERE state='open' AND provider<>'@main' AND due<=?1
             AND (agent_until IS NULL OR shared=1 OR agent_until<=?1 OR outcome='escalated')
             ORDER BY due,item LIMIT 101",
            now.as_second()
        )]).await?;
        Ok(rows.remove(0))
    }

    /// Discovery is read-only. The 101st row signals that there is more work.
    pub async fn agent_inbox(&self, now: Timestamp) -> Result<Vec<Row>> {
        let mut rows = self
            .db
            .batch(&[sql!(
                "SELECT item,provider,resource,kind,agent_until,
                (SELECT repo FROM main_failures f WHERE f.item=provider_work.item) AS repo FROM provider_work
             WHERE state='open' AND agent_until IS NOT NULL AND outcome IS NULL
               AND due<=?1 AND agent_until>?1 AND agent IS NULL AND done_at IS NULL
               AND (provider<>'@main' OR item IN (SELECT item FROM main_failures WHERE quiet_until<=?1
                 AND EXISTS(SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=(?1-86400)*1000)))
               ORDER BY due,item LIMIT 101",
                now.as_second()
            )])
            .await?;
        Ok(rows.remove(0))
    }

    /// One session per incident. The provider closing it or the deadline passing
    /// revokes ownership even if the agent never gets to send another update. So does the
    /// user, by marking a failed workflow as done.
    pub async fn investigate(&self, request: &Investigation, now: Timestamp) -> Result<bool> {
        self.investigate_after_lookup(request, now, None).await
    }

    pub async fn investigate_after_lookup(
        &self,
        request: &Investigation,
        now: Timestamp,
        validation: Option<i64>,
    ) -> Result<bool> {
        let Investigation {
            item,
            by,
            action,
            note,
        } = request;
        let clean = |s: &str| {
            !s.trim().is_empty()
                && s.len() <= 512
                && !s
                    .chars()
                    .any(|c| c.is_control() || guichet_core::is_hidden(c))
        };
        if !clean(&by.agent) || !clean(&by.session) || note.as_deref().is_some_and(|s| !clean(s)) {
            return Ok(false);
        }
        let at = now.as_second();
        let statement = match action.as_str() {
            "claim" if note.is_none() => sql!(
                "UPDATE provider_work SET agent=?2,session=?3,activity=?4,
                   agent_until=CASE WHEN provider='@main' AND agent IS NULL THEN min(agent_until,?4+900) ELSE agent_until END
                 WHERE item=?1 AND state='open' AND due<=?4 AND agent_until>?4 AND done_at IS NULL
                 AND (provider<>'@main' OR item IN (SELECT item FROM main_failures
                   WHERE EXISTS(SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=(?4-86400)*1000))) AND outcome IS NULL
                 AND (agent IS NULL OR (agent=?2 AND session=?3))
                 AND (provider<>'@main' OR agent IS NOT NULL OR item IN
                      (SELECT item FROM main_failures WHERE quiet_until<=?4)) RETURNING item",
                item,
                by.agent,
                by.session,
                at
            ),
            "check" if note.is_none() => sql!(
                "SELECT item FROM provider_work WHERE item=?1 AND agent=?2 AND session=?3
                 AND state='open' AND outcome IS NULL AND agent_until>?4 AND done_at IS NULL
                 AND (provider<>'@main' OR item IN (SELECT item FROM main_failures
                   WHERE EXISTS(SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=(?4-86400)*1000)))",
                item,
                by.agent,
                by.session,
                at
            ),
            "progress" | "investigated" | "escalated" if note.is_some() => sql!(
                "UPDATE provider_work SET activity=?4,note=?5,outcome=NULLIF(?6,'progress')
                 WHERE item=?1 AND agent=?2 AND session=?3 AND state='open'
                 AND outcome IS NULL AND agent_until>?4 AND done_at IS NULL
                 AND (provider<>'@main' OR item IN (SELECT item FROM main_failures
                   WHERE EXISTS(SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=(?4-86400)*1000))) RETURNING item",
                item,
                by.agent,
                by.session,
                at,
                note,
                action
            ),
            "recovery" if validation.is_some() => {
                let Some((run,attempt,reference))=request.target() else {return Ok(false)};
                sql!("UPDATE provider_work SET outcome='investigated',note=?5,activity=?4,recovery_checked=?9,verified_until=?4+600
                    WHERE item=?1 AND provider='@main' AND agent=?2 AND session=?3 AND state='open'
                    AND outcome IS NULL AND agent_until>?4 AND done_at IS NULL
                    AND recovery=?6 AND recovery_attempt=?7 AND recovery_ref=?8 AND validation=?10
                    AND EXISTS(SELECT 1 FROM feed_catalog WHERE dirty IS NULL AND checked>=(?4-86400)*1000)
                    AND item IN (SELECT item FROM main_failures WHERE run<>?6) RETURNING item",
                    item,by.agent,by.session,at,format!("Linked recovery {run}/{attempt}@{reference}"),run,attempt,reference,now.as_millisecond(),validation)
            }
            _ => return Ok(false),
        };
        Ok(!self.db.batch(&[statement]).await?[0].is_empty())
    }

    /// Page backwards, including work that never made it into the inbox.
    pub async fn incident_history(&self, before: i64) -> Result<Vec<Row>> {
        let mut rows = self
            .db
            .batch(&[sql!(
                "SELECT h.*,w.provider,w.external_id,w.resource,w.kind,w.due,w.agent,w.activity,w.note,w.outcome,w.agent_until
             FROM provider_history h JOIN provider_work w ON h.item=w.item
             WHERE h.event<?1 ORDER BY h.event DESC LIMIT 100",
                before
            )])
            .await?;
        Ok(rows.remove(0))
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).unwrap()
    }

    fn pressure(seq: u32, state: &str) -> Incident {
        Incident {
            id: "disk/482".into(),
            resource: "oak".into(),
            kind: "disk-pressure".into(),
            seq,
            state: state.into(),
            title: "Low disk space".into(),
        }
    }

    #[test]
    fn transient_incidents_never_need_attention() {
        let db = Store::in_memory().unwrap();
        let send = |s, state, t| {
            ready(db.record_incident("fleet", 600, &pressure(s, state), at(t))).unwrap()
        };
        assert!(send(1, "open", 10));
        assert!(send(1, "open", 11));
        assert!(ready(db.incidents(at(609))).unwrap().is_empty());
        assert!(send(2, "cancelled", 609));
        assert!(send(2, "cancelled", 611));
        assert!(!send(1, "open", 612));
        assert!(!send(3, "open", 613));
        assert!(ready(db.incidents(at(620))).unwrap().is_empty());
        let events = ready(db.incident_history(100)).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["state"], "cancelled");
        assert_eq!(events[1]["received"], 10);
        assert_eq!(events[0]["item"], events[1]["item"]);
        assert_eq!(ready(db.incident_history(2)).unwrap(), events[1..]);
    }

    #[test]
    fn updates_keep_the_deadline_and_only_the_owner_can_close() {
        let db = Store::in_memory().unwrap();
        let send = |provider, event: Incident, t| {
            ready(db.record_incident(provider, 60, &event, at(t))).unwrap()
        };
        assert!(send("one", pressure(1, "open"), 0));
        assert!(send("two", pressure(2, "cancelled"), 1));
        assert!(!send("two", pressure(1, "open"), 2));
        assert!(!send("one", pressure(1, "resolved"), 3));
        assert!(!send(
            "one",
            Incident {
                resource: "elm".into(),
                ..pressure(2, "open")
            },
            4
        ));
        assert!(send(
            "one",
            Incident {
                title: "Disk full".into(),
                ..pressure(3, "open")
            },
            58
        ));
        assert!(!send("one", pressure(2, "cancelled"), 59));
        let rows = ready(db.incidents(at(60))).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["title"], "Disk full");
        assert!(send("one", pressure(4, "resolved"), 61));
        assert!(ready(db.incidents(at(62))).unwrap().is_empty());
    }
    #[test]
    fn dispatch_ends_on_cancellation_escalation_or_timeout() {
        for end in ["cancelled", "escalated", "investigated", "timeout"] {
            let db = Store::in_memory().unwrap();
            let dispatch = Dispatch {
                seconds: 60,
                shared: false,
            };
            assert!(
                ready(db.route_incident("fleet", 10, Some(dispatch), &pressure(1, "open"), at(0)))
                    .unwrap()
            );
            assert!(ready(db.record_incident("fleet", 0, &pressure(2, "open"), at(2))).unwrap());
            assert!(ready(db.agent_inbox(at(9))).unwrap().is_empty());
            assert!(ready(db.incidents(at(10))).unwrap().is_empty());
            let available = ready(db.agent_inbox(at(10))).unwrap();
            let act = |session: &str, action: &str, note: Option<&str>, t| {
                ready(db.investigate(
                    &Investigation {
                        item: available[0]["item"].as_i64().unwrap(),
                        by: guichet_core::Worker {
                            agent: "helper".into(),
                            session: session.into(),
                        },
                        action: action.into(),
                        note: note.map(String::from),
                    },
                    at(t),
                ))
                .unwrap()
            };
            assert!(!act("a", "claim", None, 9));
            assert!(act("a", "claim", None, 10));
            assert!(act("a", "claim", None, 11));
            assert!(ready(db.agent_inbox(at(11))).unwrap().is_empty());
            assert!(!act("b", "claim", None, 11));
            assert!(!act("b", "progress", Some("checking"), 11));
            assert!(act("a", "progress", Some("checking"), 12));
            assert!(act("a", "check", None, 13));
            match end {
                "cancelled" => assert!(
                    ready(db.record_incident("fleet", 0, &pressure(3, end), at(14))).unwrap()
                ),
                "timeout" => (),
                _ => assert!(act("a", end, Some("needs review"), 14)),
            }
            assert_eq!(
                ready(db.incidents(at(15))).unwrap().len(),
                usize::from(end == "escalated")
            );
            assert!(!act(
                "a",
                "check",
                None,
                if end == "timeout" { 70 } else { 15 }
            ));
            assert!(!act("a", "progress", Some("late"), 70));
            assert_eq!(
                ready(db.incidents(at(70))).unwrap().len(),
                usize::from(end != "cancelled")
            );
        }
    }
}
