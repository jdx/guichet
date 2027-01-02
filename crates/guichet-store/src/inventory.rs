//! One owner at a time. A failed or superseded scan cannot replace a good snapshot.
use crate::{Store, database::sql};
use jdx_err::Result;
use jiff::Timestamp;

impl Store {
    pub async fn begin_inventory(&self, now: Timestamp) -> Result<Option<(String, u32)>> {
        let mut results = self
            .db
            .batch(&[sql!(
                "INSERT INTO inventory(id,owner,attempted)
             SELECT 1,lower(me),?1 FROM app_login WHERE me IS NOT NULL
             ON CONFLICT(id) DO UPDATE SET attempted=?1,owner=excluded.owner,
               private_turn=iif(owner=excluded.owner,private_turn+1,0),
               private_issues=iif(owner=excluded.owner,private_issues,NULL),
               private_checked=iif(owner=excluded.owner,private_checked,NULL),
               snapshot=iif(owner=excluded.owner,snapshot,NULL),
               checked=iif(owner=excluded.owner,checked,NULL)
             WHERE owner<>excluded.owner OR attempted<=?1-300 RETURNING owner,private_turn",
                now.as_second()
            )])
            .await?;
        Ok(results[0].pop().and_then(|r| {
            Some((
                r["owner"].as_str()?.to_owned(),
                u32::try_from(r["private_turn"].as_u64()?).ok()?,
            ))
        }))
    }

    pub async fn finish_inventory(
        &self,
        owner: &str,
        now: Timestamp,
        snapshot: Option<&str>,
        private: Option<&str>,
    ) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE inventory SET snapshot=coalesce(?3,snapshot),
             checked=iif(?3 IS NULL,checked,?2),failed=?3 IS NULL,
             private_issues=?4,private_checked=iif(?4 IS NULL,NULL,?2)
             WHERE owner=?1 AND attempted=?2",
                owner,
                now.as_second(),
                snapshot,
                private
            )])
            .await?;
        Ok(())
    }

    pub(crate) async fn inventory(&self) -> Result<serde_json::Value> {
        let mut results = self.db.batch(&[sql!(
            "SELECT owner,attempted,checked,failed,snapshot,private_checked,private_issues FROM inventory WHERE owner=(SELECT lower(me) FROM app_login)"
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
        if let Some(private) = row
            .remove("private_issues")
            .and_then(|s| s.as_str().map(String::from))
        {
            // A schema 38 or 39 writer can switch accounts without clearing
            // the newer columns. Never return another owner's private scan.
            let scan: serde_json::Value = serde_json::from_str(&private)?;
            if scan["owner"] == row["owner"] {
                row.insert("private_issues".into(), scan);
            } else {
                row.remove("private_checked");
            }
        }
        Ok(row.into())
    }
}
