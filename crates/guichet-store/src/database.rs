//! Where the statements run: D1, or SQLite in memory for tests. Both run the
//! same SQL.

use jdx_err::Result;
use serde::Serialize;
use serde_json::{Map, Value};
use std::pin::Pin;

pub type Row = Map<String, Value>;

/// The rows of each statement, once they are there.
pub type Answer<'a> = Pin<Box<dyn Future<Output = Result<Vec<Vec<Row>>>> + 'a>>;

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
    /// Run all the statements in one transaction, or none of them.
    fn batch<'a>(&'a self, statements: &'a [Statement]) -> Answer<'a>;
}

#[cfg(feature = "sqlite")]
pub use memory::{Memory, ready};

#[cfg(feature = "sqlite")]
mod memory {
    use super::*;
    use jdx_err::bail;
    use std::task::{Context, Poll, Waker};
    use std::{cell::Cell, rc::Rc};

    /// The result of a future that never has to wait, as in tests.
    pub fn ready<T>(future: impl Future<Output = T>) -> T {
        let mut cx = Context::from_waker(Waker::noop());
        match std::pin::pin!(future).poll(&mut cx) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("it has to wait"),
        }
    }

    pub struct Memory {
        db: rusqlite::Connection,
        /// Fail while this is set.
        down: Rc<Cell<bool>>,
    }

    impl Memory {
        pub fn new(down: Rc<Cell<bool>>) -> Result<Self> {
            let db = rusqlite::Connection::open_in_memory()?;
            // As in D1.
            db.pragma_update(None, "foreign_keys", true)?;
            Ok(Self { db, down })
        }

        fn run(&self, statements: &[Statement]) -> Result<Vec<Vec<Row>>> {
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

    impl Database for Memory {
        fn batch<'a>(&'a self, statements: &'a [Statement]) -> Answer<'a> {
            Box::pin(std::future::ready(self.run(statements)))
        }
    }
}
