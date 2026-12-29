//! Who runs this command.

use guichet_core::Worker;
use jdx_err::{Result, bail};

/// Agents say so in their environment.
pub fn worker(agent: Option<&str>, var: impl Fn(&str) -> Option<String>) -> Result<Worker> {
    let var = |name| var(name).filter(|value| !value.is_empty());
    let (known, session) = if let Some(session) = var("CODEX_THREAD_ID") {
        (Some("codex"), session)
    } else if let Some(session) = var("CLAUDE_CODE_SESSION_ID") {
        (Some("claude"), session)
    } else {
        (None, String::new())
    };
    let Some(agent) = agent.or(known) else {
        bail!("guichet can't tell who is asking; say it with --agent");
    };
    Ok(Worker {
        agent: agent.into(),
        session,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_recognized() {
        let env = |name: &'static str| move |n: &str| (n == name).then(|| "abc".to_string());
        let worker = |agent, var| worker(agent, env(var)).map(|w| (w.agent, w.session));
        let who = |agent: &str, session: &str| (agent.to_string(), session.to_string());
        assert_eq!(
            worker(None, "CLAUDE_CODE_SESSION_ID").unwrap(),
            who("claude", "abc")
        );
        assert_eq!(
            worker(None, "CODEX_THREAD_ID").unwrap(),
            who("codex", "abc")
        );
        assert_eq!(worker(Some("me"), "OTHER").unwrap(), who("me", ""));
        assert!(worker(None, "OTHER").is_err());
    }
}
