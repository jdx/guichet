//! One owner at a time. A failed or superseded scan cannot replace a good snapshot.
use crate::{Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;

impl Store {
    pub async fn begin_inventory(&self, now: Timestamp) -> Result<Option<String>> {
        let mut results = self
            .db
            .batch(&[sql!(
                "INSERT INTO inventory(id,owner,attempted)
             SELECT 1,lower(me),?1 FROM app_login WHERE me IS NOT NULL
             ON CONFLICT(id) DO UPDATE SET attempted=?1,owner=excluded.owner,
               snapshot=iif(owner=excluded.owner,snapshot,NULL),
               checked=iif(owner=excluded.owner,checked,NULL)
             WHERE owner<>excluded.owner OR attempted<=?1-300 RETURNING owner",
                now.as_second()
            )])
            .await?;
        Ok(results[0]
            .pop()
            .and_then(|r| r["owner"].as_str().map(String::from)))
    }

    pub async fn finish_inventory(
        &self,
        owner: &str,
        now: Timestamp,
        snapshot: Option<&str>,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE inventory SET snapshot=coalesce(?3,snapshot),
             checked=iif(?3 IS NULL,checked,?2),failed=?3 IS NULL
             WHERE owner=?1 AND attempted=?2",
                owner,
                now.as_second(),
                snapshot
            )])
            .await?;
        Ok(())
    }

    pub(crate) async fn inventory(&self) -> Result<serde_json::Value> {
        let mut results = self.db.batch(&[sql!(
            "SELECT owner,attempted,checked,failed,snapshot FROM inventory WHERE owner=(SELECT lower(me) FROM app_login)"
        )]).await?;
        let Some(mut row) = results[0].pop() else {
            return Ok(serde_json::Value::Null);
        };
        if let Some(snapshot) = row
            .remove("snapshot")
            .and_then(|s| s.as_str().map(String::from))
        {
            row.insert("rows".into(), serde_json::from_str(&snapshot)?);
        }
        Ok(row.into())
    }
}
