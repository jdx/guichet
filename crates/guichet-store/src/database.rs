//! Where the statements run: D1, through guichet's Worker, or SQLite in memory
//! for tests. Both run the same SQL.

use eyre::{Result, WrapErr, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::time::Duration;
#[cfg(feature = "sqlite")]
use std::{cell::Cell, rc::Rc};

pub type Row = Map<String, Value>;

#[derive(Debug, Serialize)]
pub struct Statement {
    pub sql: &'static str,
    pub params: Vec<Value>,
}

/// A [`Statement`] with its parameters.
macro_rules! sql {
    ($sql:expr $(, $param:expr)* $(,)?) => {
        $crate::database::Statement {
            sql: $sql,
            params: vec![$(serde_json::json!($param)),*],
        }
    };
}
pub(crate) use sql;

pub trait Database {
    /// Run all the statements in one transaction, or none of them. Returns the
    /// rows of each.
    fn batch(&self, statements: &[Statement]) -> Result<Vec<Vec<Row>>>;
}

/// guichet's Worker, which passes statements on to its D1 database.
pub struct Worker {
    agent: ureq::Agent,
    url: String,
    authorization: String,
}

impl Worker {
    pub fn new(url: &str, token: &str) -> Result<Self> {
        let local = ["http://localhost:", "http://127.0.0.1:"];
        if !url.starts_with("https://") && !local.iter().any(|l| url.starts_with(l)) {
            bail!("the address of the Worker has to start with https://");
        }
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            // A redirect leads to a login page or to another server. Neither
            // should get notifications.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build()
            .into();
        Ok(Self {
            agent,
            url: format!("{}/batch", url.trim_end_matches('/')),
            authorization: format!("Bearer {token}"),
        })
    }
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

impl Database for Worker {
    fn batch(&self, statements: &[Statement]) -> Result<Vec<Vec<Row>>> {
        let mut res = self
            .agent
            .post(&self.url)
            .header("authorization", &self.authorization)
            .header("content-type", "application/json")
            .send(serde_json::to_string(statements)?)
            .wrap_err("could not reach the database")?;
        let status = res.status().as_u16();
        let body = res
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_string()
            .wrap_err("the database's answer broke off")?;
        match status {
            200 => {}
            401 => bail!("the database refused the token"),
            _ => match serde_json::from_str::<Refusal>(&body) {
                Ok(refusal) => bail!("the database answered {status}: {}", refusal.error),
                Err(_) => bail!("the database answered {status}"),
            },
        }
        let results: Vec<Vec<Row>> =
            serde_json::from_str(&body).wrap_err("the database's answer is unreadable")?;
        if results.len() != statements.len() {
            bail!("the database's answer is incomplete");
        }
        Ok(results)
    }
}

#[cfg(feature = "sqlite")]
pub struct Memory {
    db: rusqlite::Connection,
    /// Fail while this is set.
    down: Rc<Cell<bool>>,
}

#[cfg(feature = "sqlite")]
impl Memory {
    pub fn new(down: Rc<Cell<bool>>) -> Result<Self> {
        let db = rusqlite::Connection::open_in_memory()?;
        // As in D1.
        db.pragma_update(None, "foreign_keys", true)?;
        Ok(Self { db, down })
    }
}

#[cfg(feature = "sqlite")]
impl Database for Memory {
    fn batch(&self, statements: &[Statement]) -> Result<Vec<Vec<Row>>> {
        use rusqlite::types::{Value as Sql, ValueRef};
        if self.down.get() {
            bail!("the database is down");
        }
        let tx = self.db.unchecked_transaction()?;
        let mut results = Vec::new();
        for Statement { sql, params } in statements {
            let params = params.iter().map(|param| match param {
                Value::Null => Sql::Null,
                Value::Bool(b) => Sql::Integer((*b).into()),
                Value::Number(n) => Sql::Integer(n.as_i64().expect("a whole number")),
                Value::String(s) => Sql::Text(s.clone()),
                other => panic!("D1 has no type for {other}"),
            });
            let mut stmt = tx.prepare(sql)?;
            let names: Vec<String> = stmt.column_names().map(String::from).collect();
            let mut rows = stmt.query(rusqlite::params_from_iter(params))?;
            let mut result = Vec::new();
            while let Some(row) = rows.next()? {
                let mut out = Row::new();
                for (i, name) in names.iter().enumerate() {
                    let value = match row.get_ref(i)? {
                        ValueRef::Null => Value::Null,
                        ValueRef::Integer(n) => n.into(),
                        ValueRef::Text(s) => std::str::from_utf8(s)?.into(),
                        other => bail!("unexpected {} in {name}", other.data_type()),
                    };
                    out.insert(name.clone(), value);
                }
                result.push(out);
            }
            results.push(result);
        }
        tx.commit()?;
        Ok(results)
    }
}
