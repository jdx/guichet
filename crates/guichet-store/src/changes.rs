use crate::{Store, database::sql, parse};
use guichet_core::Submission;
use jdx_err::Result;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
pub struct SavedReport {
    pub submitted: Timestamp,
    #[serde(flatten)]
    pub submission: Submission,
}

impl Store {
    pub async fn save_change(
        &self,
        node: &str,
        submission: &Submission,
        now: Timestamp,
    ) -> Result<()> {
        self.db.batch(&[sql!(
            "INSERT INTO change_reports(node, submitted, submission) VALUES (?1, ?2, ?3)
             ON CONFLICT(node) DO UPDATE SET submitted = excluded.submitted, submission = excluded.submission",
            node, now.to_string(), serde_json::to_string(submission)?
        )]).await?;
        Ok(())
    }

    pub async fn change(&self, node: &str) -> Result<Option<SavedReport>> {
        #[derive(Deserialize)]
        struct Stored {
            submitted: Timestamp,
            submission: String,
        }
        let rows = self
            .db
            .batch(&[sql!(
                "SELECT submitted, submission FROM change_reports WHERE node = ?1",
                node
            )])
            .await?;
        rows[0]
            .first()
            .map(|row| {
                let Stored {
                    submitted,
                    submission,
                } = parse(row)?;
                Ok(SavedReport {
                    submitted,
                    submission: serde_json::from_str(&submission)?,
                })
            })
            .transpose()
    }
}
