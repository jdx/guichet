//! What is known about the login of the GitHub App for lookups.

use crate::database::sql;
use crate::{Store, one};
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;

impl Store {
    /// The app's login failed, or works if there is no `error`.
    pub async fn app_login(&self, error: Option<&str>, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE app_login SET error = ?1,
                   failed_since = iif(?1 IS NULL, NULL, coalesce(failed_since, ?2))
                 WHERE error IS NOT ?1",
                error,
                now.as_second(),
            )])
            .await?;
        Ok(())
    }

    /// The user's name on GitHub, and when guichet last asked for it.
    pub async fn me(&self) -> Result<Option<(String, Timestamp)>> {
        #[derive(Deserialize)]
        struct Me {
            me: Option<String>,
            me_at: Option<i64>,
        }
        let results = self
            .db
            .batch(&[sql!("SELECT me, me_at FROM app_login")])
            .await?;
        let Me { me, me_at } = one(&results[0])?;
        let at = me_at.map(Timestamp::from_second).transpose()?;
        Ok(me.zip(at))
    }

    /// The scheduler needs an owner even without an app. Leave the
    /// identity cache cold for lookups and for a later app installation.
    pub async fn save_owner(&self, me: &str) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE app_login SET me=?1, me_at=NULL WHERE me IS NOT ?1 OR me_at IS NOT NULL",
                me,
            )])
            .await?;
        Ok(())
    }

    pub async fn save_me(&self, me: &str, now: Timestamp) -> Result<()> {
        self.db
            .batch(&[sql!(
                "UPDATE app_login SET me = ?1, me_at = ?2",
                me,
                now.as_second(),
            )])
            .await?;
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;
    use jiff::SignedDuration;
    use serde_json::json;

    #[test]
    fn the_page_gets_the_reason_and_the_time() {
        let store = Store::in_memory().unwrap();
        let at = |second| Timestamp::from_second(second).unwrap();
        let login = |error, second| ready(store.app_login(error, at(second))).unwrap();
        let shown = || {
            let row = ready(store.page(SignedDuration::from_hours(4), at(100))).unwrap();
            json!([row["app_error"], row["app_failed_since"]])
        };
        assert_eq!(shown(), json!([null, null]));
        login(Some("no"), 10);
        login(Some("no"), 20);
        assert_eq!(shown(), json!(["no", 10]));
        // Another reason, but it hasn't worked in between.
        login(Some("still no"), 30);
        assert_eq!(shown(), json!(["still no", 10]));
        login(None, 40);
        assert_eq!(shown(), json!([null, null]));
        login(Some("no"), 50);
        assert_eq!(shown(), json!(["no", 50]));

        assert_eq!(ready(store.me()).unwrap(), None);
        ready(store.save_me("me", at(60))).unwrap();
        assert_eq!(ready(store.me()).unwrap(), Some(("me".into(), at(60))));
    }
}
