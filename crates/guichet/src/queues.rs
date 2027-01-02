//! Which jobs of GitHub Actions wait for a runner, for a terminal.
use crate::inbox::visible_lines;
use jdx_err::Result;
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::Value;
use std::fmt::Write as _;

#[derive(Deserialize)]
struct Queues {
    configured: bool,
    events: bool,
    runners: Vec<Runner>,
    held: Vec<Job>,
    problems: Vec<Problem>,
    behind: usize,
    truncated: bool,
}

#[derive(Deserialize)]
struct Runner {
    runner: String,
    usual: Option<i64>,
    waiting: Vec<Job>,
    running: Vec<Job>,
}

#[derive(Deserialize)]
struct Job {
    repo: String,
    workflow: Option<String>,
    job: Option<String>,
    branch: Option<String>,
    since: i64,
    url: String,
}

#[derive(Deserialize)]
struct Problem {
    repo: String,
    why: String,
}

/// Such as `1h 20m`.
fn lasted(seconds: i64) -> String {
    let s = seconds.max(0);
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h {}m", s / 3600, s / 60 % 60),
        _ => format!("{}d {}h", s / 86400, s / 3600 % 24),
    }
}

fn list(out: &mut String, state: &str, jobs: &[Job], now: i64) -> Result<()> {
    for job in jobs {
        let name = [&job.workflow, &job.job].into_iter().flatten();
        let name = name.map(String::as_str).collect::<Vec<_>>().join(" / ");
        let branch = job.branch.as_deref().unwrap_or_default();
        let time = lasted(now - job.since);
        let line = format!("  {state} {time}  {}  {name}  {branch}", job.repo);
        writeln!(out, "{}\n    {}", line.trim_end(), job.url)?;
    }
    Ok(())
}

pub fn text(answer: Value, now: Timestamp) -> Result<String> {
    let found: Queues = serde_json::from_value(answer)?;
    let now = now.as_second();
    if !found.configured {
        return Ok(
            "CI queues need a GitHub App: https://guichet.jdx.dev/start#a-limit-of-its-own\n"
                .into(),
        );
    }
    let mut out = String::new();
    for at in &found.runners {
        let (waiting, running) = (at.waiting.len(), at.running.len());
        write!(out, "{}  {waiting} waiting, {running} running", at.runner)?;
        if let Some(oldest) = at.waiting.first() {
            write!(out, ", longest wait {}", lasted(now - oldest.since))?;
        }
        if let Some(usual) = at.usual {
            write!(out, ", usually {}", lasted(usual))?;
        }
        out.push('\n');
        list(&mut out, "waiting", &at.waiting, now)?;
        list(&mut out, "running", &at.running, now)?;
    }
    if !found.held.is_empty() {
        writeln!(out, "Waiting for another run or job: {}", found.held.len())?;
        list(&mut out, "waiting", &found.held, now)?;
    }
    if out.is_empty() {
        out.push_str("No known jobs are waiting or running.\n");
    }
    if found.truncated {
        out.push_str("Only the first 500 jobs are shown.\n");
    }
    if !found.events {
        out.push_str(
            "No job events arrived in the last day, so jobs can be missing: \
             https://guichet.jdx.dev/builds#ci-queues\n",
        );
    }
    if found.behind > 0 {
        writeln!(
            out,
            "Repositories that weren't checked in time: {}. Jobs can be missing or over.",
            found.behind
        )?;
    }
    for Problem { repo, why } in &found.problems {
        writeln!(out, "{repo} couldn't be read completely: {why}")?;
    }
    Ok(visible_lines(&out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn it_says_who_waits_and_what_it_does_not_know() {
        let now = Timestamp::from_second(1_800_004_800).unwrap();
        let job = json!({"repo": "example/widget", "workflow": "perf", "job": "count", "branch": "main",
            "since": 1_800_000_000, "url": "https://github.com/example/widget/actions/runs/1/job/1"});
        let mut answer = json!({"configured": true, "events": true, "behind": 0, "truncated": false, "problems": [],
            "held": [], "runners": [{"runner": "large", "usual": 9, "waiting": [job], "running": []}]});
        assert_eq!(
            text(answer.clone(), now).unwrap(),
            "large  1 waiting, 0 running, longest wait 1h 20m, usually 9s\n  \
             waiting 1h 20m  example/widget  perf / count  main\n    \
             https://github.com/example/widget/actions/runs/1/job/1\n"
        );
        answer["runners"] = json!([]);
        answer["behind"] = json!(2);
        answer["problems"] = json!([{"repo": "example/widget", "why": "GitHub answered 500"}]);
        let unsure = text(answer, now).unwrap();
        assert!(unsure.contains("checked in time: 2"));
        assert!(unsure.contains("GitHub answered 500"));
    }
}
