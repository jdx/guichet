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
            sql!("INSERT INTO provider_work(item,provider,external_id,resource,kind,due,seq,state,title,updated)
                  SELECT id,?2,?3,?4,?5,created_at+?6,?7,?8,?9,?10 FROM items WHERE provider_key=?1
                  ON CONFLICT(item) DO UPDATE SET seq=excluded.seq,state=excluded.state,
                    title=excluded.title,updated=excluded.updated
                  WHERE provider_work.state='open' AND provider_work.seq<excluded.seq
                    AND provider_work.resource=excluded.resource AND provider_work.kind=excluded.kind",
                  key, provider, id, resource, kind, delay, seq, state, title, at),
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
            "SELECT * FROM provider_work WHERE state='open' AND due<=?1 ORDER BY due,item LIMIT 101",
            now.as_second()
        )]).await?;
        Ok(rows.remove(0))
    }

    /// Page backwards, including work that never made it into the inbox.
    pub async fn incident_history(&self, before: i64) -> Result<Vec<Row>> {
        let mut rows = self
            .db
            .batch(&[sql!(
                "SELECT h.*,w.provider,w.external_id,w.resource,w.kind,w.due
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
}
