//! A provider never reuses an ID. A cancellation and a decision race for
//! the same pending row, including when an old confirmation is still open.
use crate::{Store, database::sql};
use jdx_err::Result;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    Key {
        owner: String,
    },
    Enroll {
        owner: String,
        credential: String,
    },
    Advance {
        owner: String,
        credential: String,
        counter: u32,
    },
    Reserve {
        owner: String,
        id: String,
    },
    Begin {
        owner: String,
        id: String,
        ceremony: String,
    },
    Take {
        owner: String,
        id: String,
    },
    List {
        history: bool,
    },
    Get {
        provider: String,
        id: String,
    },
    Create {
        provider: String,
        id: String,
        request: String,
        expires: i64,
    },
    Withdraw {
        provider: String,
        id: String,
        state: String,
    },
    Close {
        provider: String,
        id: String,
        request: String,
        state: String,
        receipt: Option<String>,
    },
}

impl Store {
    pub async fn approvals(&self, op: Operation, now: i64) -> Result<Value> {
        let mut batch = Vec::new();
        let (provider, id) = match op {
            Operation::Key { owner } => {
                let rows = self
                    .db
                    .batch(&[sql!(
                        "SELECT credential FROM approval_keys WHERE owner=?1",
                        owner
                    )])
                    .await?;
                return Ok(rows[0]
                    .first()
                    .map(|r| r["credential"].clone())
                    .unwrap_or_default());
            }
            Operation::Enroll { owner, credential } => {
                let rows = self
                    .db
                    .batch(&[sql!(
                        "INSERT INTO approval_keys VALUES(?1,?2,0)
                    ON CONFLICT DO NOTHING RETURNING 1",
                        owner,
                        credential
                    )])
                    .await?;
                return Ok(json!(!rows[0].is_empty()));
            }
            Operation::Advance {
                owner,
                credential,
                counter,
            } => {
                let rows=self.db.batch(&[sql!("UPDATE approval_keys SET counter=?3
                    WHERE owner=?1 AND credential=?2 AND (counter<?3 OR (counter=0 AND ?3=0)) RETURNING 1",
                    owner,credential,counter)]).await?;
                return Ok(json!(!rows[0].is_empty()));
            }
            Operation::Reserve { owner, id } => {
                self.db
                    .batch(&[sql!(
                        "INSERT OR REPLACE INTO approval_prompts VALUES(?1,?2,?3,'')",
                        owner,
                        id,
                        now + 120
                    )])
                    .await?;
                return Ok(Value::Null);
            }
            Operation::Begin {
                owner,
                id,
                ceremony,
            } => {
                let rows = self
                    .db
                    .batch(&[sql!(
                        "UPDATE approval_prompts SET ceremony=?3 WHERE owner=?1 AND id=?2
                    AND ceremony='' AND expires>?4 RETURNING 1",
                        owner,
                        id,
                        ceremony,
                        now
                    )])
                    .await?;
                return Ok(json!(!rows[0].is_empty()));
            }
            Operation::Take { owner, id } => {
                let rows = self
                    .db
                    .batch(&[sql!(
                        "DELETE FROM approval_prompts WHERE owner=?1 AND id=?2
                    AND expires>?3 RETURNING ceremony",
                        owner,
                        id,
                        now
                    )])
                    .await?;
                return Ok(rows[0]
                    .first()
                    .map(|r| r["ceremony"].clone())
                    .unwrap_or_default());
            }
            Operation::List { history } => {
                let query = if history {
                    // Merge two indexed ranges before taking the page. A long-lived
                    // request can expire more recently than a shorter one was decided.
                    sql!(
                        "SELECT provider,id,request,state,updated,expires FROM provider_approvals
                         WHERE request IS NOT NULL AND state!='pending'
                         UNION ALL
                         SELECT provider,id,request,'expired',expires AS updated,expires FROM provider_approvals
                         WHERE state='pending' AND expires<=?1
                         ORDER BY updated DESC,provider,id LIMIT 101",
                        now
                    )
                } else {
                    sql!(
                        "SELECT provider,id,request,state,updated,expires FROM provider_approvals
                     WHERE state='pending' AND expires>?1 ORDER BY expires,provider,id LIMIT 101",
                        now
                    )
                };
                let mut rows = self.db.batch(&[query]).await?.remove(0);
                let truncated = rows.len() > 100;
                rows.truncate(100);
                return Ok(json!({"rows":rows,"truncated":truncated}));
            }
            Operation::Get { provider, id } => (provider, id),
            Operation::Create {
                provider,
                id,
                request,
                expires,
            } => {
                batch.push(sql!(
                    "INSERT INTO provider_approvals(provider,id,request,expires,state,updated)
                    VALUES(?1,?2,?3,?4,'pending',?5) ON CONFLICT(provider,id) DO NOTHING",
                    provider,
                    id,
                    request,
                    expires,
                    now
                ));
                (provider, id)
            }
            Operation::Withdraw {
                provider,
                id,
                state,
            } => {
                jdx_err::ensure!(
                    matches!(state.as_str(), "cancelled" | "superseded"),
                    "invalid withdrawal"
                );
                // If delivery is still in flight, reserve the ID before it arrives.
                batch.push(sql!(
                    "INSERT INTO provider_approvals(provider,id,state,expires,updated)
                    VALUES(?1,?2,?3,?4,?4) ON CONFLICT(provider,id) DO UPDATE
                    SET state=excluded.state,updated=excluded.updated
                    WHERE provider_approvals.state='pending' AND provider_approvals.expires>?4",
                    provider,
                    id,
                    state,
                    now
                ));
                (provider, id)
            }
            Operation::Close {
                provider,
                id,
                request,
                state,
                receipt,
            } => {
                jdx_err::ensure!(
                    matches!(state.as_str(), "approved" | "denied"),
                    "invalid decision"
                );
                batch.push(sql!(
                    "UPDATE provider_approvals SET state=?4,receipt=?5,updated=?6
                    WHERE provider=?1 AND id=?2 AND request=?3 AND state='pending' AND expires>?6",
                    provider,
                    id,
                    request,
                    state,
                    receipt,
                    now
                ));
                (provider, id)
            }
        };
        batch.push(sql!(
            "SELECT provider,id,request,expires,receipt,
              CASE WHEN state='pending' AND expires<=?3 THEN expires ELSE updated END AS updated,
              CASE WHEN state='pending' AND expires<=?3 THEN 'expired' ELSE state END AS state
              FROM provider_approvals WHERE provider=?1 AND id=?2",
            provider,
            id,
            now
        ));
        Ok(self
            .db
            .batch(&batch)
            .await?
            .pop()
            .unwrap()
            .pop()
            .map(Value::Object)
            .unwrap_or_default())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::ready;
    #[test]
    fn only_the_first_matching_transition_wins() {
        let store = Store::in_memory().unwrap();
        let send = |op, now| ready(store.approvals(op, now)).unwrap();
        let create = |id: &str| Operation::Create {
            provider: "forge".into(),
            id: id.into(),
            request: "first".into(),
            expires: 30,
        };
        let close = |id: &str, request: &str, state: &str| Operation::Close {
            provider: "forge".into(),
            id: id.into(),
            request: request.into(),
            state: state.into(),
            receipt: None,
        };
        let withdraw = |id: &str| Operation::Withdraw {
            provider: "forge".into(),
            id: id.into(),
            state: "cancelled".into(),
        };
        send(withdraw("late"), 1);
        assert_eq!(send(create("late"), 2)["state"], "cancelled");
        send(create("a"), 1);
        assert!(ready(store.approvals(close("a", "first", "pending"), 2)).is_err());
        assert_eq!(send(close("a", "other", "approved"), 2)["state"], "pending");
        send(withdraw("a"), 3);
        assert_eq!(
            send(close("a", "first", "approved"), 4)["state"],
            "cancelled"
        );
        assert_eq!(send(create("a"), 5)["updated"], 3);
        send(create("b"), 6);
        send(create("c"), 7);
        send(withdraw("c"), 8);
        assert_eq!(
            send(Operation::List { history: true }, 30)["rows"][0]["updated"],
            30
        );
        assert_eq!(send(close("b", "first", "denied"), 30)["state"], "expired");
        assert_eq!(
            send(Operation::List { history: false }, 30)["rows"],
            json!([])
        );
        assert_eq!(
            send(Operation::List { history: true }, 30)["rows"][0]["state"],
            "expired"
        );
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[test]
fn slower_preparation_cannot_displace_a_later_prompt() {
    let store = Store::in_memory().unwrap();
    let send = |op, now| crate::ready(store.approvals(op, now)).unwrap();
    let reserve = |id: &str| Operation::Reserve {
        owner: "owner".into(),
        id: id.into(),
    };
    let begin = |id: &str| Operation::Begin {
        owner: "owner".into(),
        id: id.into(),
        ceremony: "snapshot".into(),
    };
    let take = || Operation::Take {
        owner: "owner".into(),
        id: "new".into(),
    };
    send(reserve("old"), 0);
    send(reserve("new"), 1);
    assert_eq!(send(begin("new"), 2), true);
    assert_eq!(send(begin("old"), 3), false);
    assert_eq!(send(take(), 4), "snapshot");
    assert!(send(take(), 5).is_null());
    send(reserve("new"), 6);
    assert_eq!(send(begin("new"), 7), true);
    assert!(send(take(), 126).is_null());
}
