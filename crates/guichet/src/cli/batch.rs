//! Independent pinned waits sharing one client and one deadline.
use super::{asked, client};
use crate::routes::Route;
use crate::wait::{Asked, BUSY_PAUSE, PAUSE, PUSH_SHOWS};
use guichet_core::{Link, Need, PullAnswer, ReadAnswer, ReadRequest};
use jdx_err::{Result, bail, bail_exit};
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Wait for several public pull requests at exact commits
///
/// Repeat --pr example/widget#7@SHA with a full 40-digit hexadecimal head SHA.
/// Each wait ends independently on failure, an open bot finding, a changed head,
/// closure, merge or completion. Finished means checks and reviews have settled,
/// without guaranteeing mergeability. Nothing on GitHub changes.
/// Exits with 1 if any outcome is other than finished or merged.
#[derive(Debug, usage_rs::Args)]
pub(super) struct Args {
    /// Pull request link or owner/repo#number followed by @ and the full SHA
    #[usage(long, value_name = "LINK@SHA")]
    pr: Vec<String>,
    /// Ignore this check across the batch. Can be repeated
    #[usage(long, value_name = "CHECK")]
    except: Vec<String>,
    /// Total time for the batch, such as 30m (default) or 2h
    #[usage(long, value_name = "TIME")]
    timeout: Option<String>,
    /// Print one array in input order, including pending checks and findings
    #[usage(long)]
    json: bool,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Finished,
    Failed,
    Findings,
    Changed,
    Closed,
    Merged,
    Timeout,
    Error,
}

#[derive(Debug, Serialize)]
struct Row {
    link: String,
    commit: String,
    outcome: Outcome,
    head: Option<String>,
    read_at: Option<Timestamp>,
    merge_state: Option<String>,
    waiting_for: Vec<String>,
    failed: Vec<Need>,
    findings: Vec<Need>,
    missing_reviews: Vec<String>,
    error: Option<String>,
}

fn parse(pins: &[String]) -> Result<Vec<Row>> {
    if pins.is_empty() {
        bail!("wait-batch needs at least one --pr LINK@SHA");
    }
    let mut seen = HashSet::new();
    pins.iter()
        .map(|pin| {
            let Some((text, sha)) = pin.rsplit_once('@') else {
                bail!("expected LINK@SHA, got {pin:?}")
            };
            let Some(link) = Link::parse(text).filter(|link| !link.discussion) else {
                bail!("invalid pull request {text:?}")
            };
            if sha.len() != 40 || !guichet_core::is_commit(sha) {
                bail!("expected a full head SHA for {text:?}")
            }
            let link = format!("{}#{}", link.repo, link.number);
            if !seen.insert(link.to_ascii_lowercase()) {
                bail!("duplicate pull request {link}");
            }
            Ok(Row {
                link,
                commit: sha.to_ascii_lowercase(),
                outcome: Outcome::Timeout,
                head: None,
                read_at: None,
                merge_state: None,
                waiting_for: vec![],
                failed: vec![],
                findings: vec![],
                missing_reviews: vec![],
                error: None,
            })
        })
        .collect()
}

enum Next {
    Done,
    Confirm,
    Retry,
    Busy,
}

impl Row {
    // Confirm a matching snapshot with a latest read. In particular a queued retry can
    // replace a cancellation between the cached copy and the last look.
    fn observe(
        &mut self,
        answer: ReadAnswer,
        request: &ReadRequest,
        except: &[String],
        elapsed: Duration,
    ) -> Result<Next> {
        self.error = None;
        if let ReadAnswer::OtherCommit { newest, read_at } = answer {
            let seen_pin = self.head.as_ref() == Some(&self.commit);
            self.head = Some(newest);
            self.read_at = Some(read_at);
            self.waiting_for.clear();
            self.failed.clear();
            self.findings.clear();
            self.missing_reviews.clear();
            self.merge_state = None;
            if !seen_pin && elapsed < PUSH_SHOWS {
                return Ok(Next::Retry);
            }
            self.outcome = Outcome::Changed;
            return Ok(Next::Done);
        }
        let (pull, mut waiting, mut failed, findings) = match asked(answer, request)? {
            Asked::Busy => return Ok(Next::Busy),
            Asked::Read {
                pull,
                waiting_for: Some(waiting),
                failed: Some(failed),
                findings: Some(findings),
                ..
            } => (pull, waiting, failed, findings),
            _ => bail!("the Worker needs to support waiting for checks and findings"),
        };
        if pull.head != self.commit {
            bail!("Worker returned a different head for a pinned read");
        }
        waiting.retain(|name| !except.contains(name));
        // The Worker removes superseded cancellations, while keeping real failures.
        failed.retain(|check| !except.contains(&check.name));
        self.missing_reviews = pull
            .checks
            .iter()
            .filter(|check| pull.is_open() && !except.contains(&check.name))
            .filter_map(|check| check.missing_review())
            .map(|warning| warning.to_string())
            .collect();
        self.head = Some(pull.head);
        self.read_at = Some(pull.read_at);
        self.merge_state = Some(pull.merge_state);
        self.failed = failed;
        self.findings = findings.open;
        self.waiting_for = waiting;
        let outcome = match pull.state.as_str() {
            "MERGED" => Outcome::Merged,
            "CLOSED" => Outcome::Closed,
            "OPEN" if !self.failed.is_empty() => Outcome::Failed,
            "OPEN" if !self.findings.is_empty() => Outcome::Findings,
            "OPEN" if self.waiting_for.is_empty() => Outcome::Finished,
            "OPEN" => return Ok(Next::Retry),
            _ => bail!("unknown pull request state"),
        };
        if !request.latest {
            self.waiting_for.push("a last look at GitHub".into());
            return Ok(Next::Confirm);
        }
        self.outcome = outcome;
        Ok(Next::Done)
    }
}

fn wait(
    rows: &mut [Row],
    except: &[String],
    timeout: Duration,
    read: impl Fn(&ReadRequest, Duration) -> Result<ReadAnswer> + Sync,
) {
    let start = Instant::now();
    let workers = rows.len().min(4);
    // Requeue pending reads by due time so all pins get a turn before
    // any slow check gets its next poll. Rows start as timeouts and stay
    // that way if the shared deadline expires before confirmation.
    let queue = Mutex::new(
        rows.iter_mut()
            .map(|row| (Duration::ZERO, row, false))
            .collect::<Vec<_>>(),
    );
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let (due, row, latest) = {
                        let mut queue = queue.lock().unwrap();
                        let Some((index, _)) =
                            queue.iter().enumerate().min_by_key(|(_, (due, _, _))| *due)
                        else {
                            return;
                        };
                        queue.swap_remove(index)
                    };
                    std::thread::sleep(due.min(timeout).saturating_sub(start.elapsed()));
                    let left = timeout.saturating_sub(start.elapsed());
                    if left.is_zero() {
                        return;
                    }
                    let request = ReadRequest {
                        link: row.link.clone(),
                        commit: Some(row.commit.clone()),
                        wait: true,
                        latest,
                        ..Default::default()
                    };
                    let answer = read(&request, left);
                    let elapsed = start.elapsed();
                    // The request already had a time limit. Keep a completed
                    // answer even if the thread resumed at the deadline.
                    if elapsed >= timeout && answer.is_err() {
                        return;
                    }
                    let result =
                        answer.and_then(|answer| row.observe(answer, &request, except, elapsed));
                    let (delay, latest) = match result {
                        Ok(Next::Done) => continue,
                        Ok(Next::Confirm) => (Duration::ZERO, true),
                        Ok(Next::Busy) => (BUSY_PAUSE, latest),
                        Ok(Next::Retry) => (PAUSE, false),
                        Err(err) => {
                            row.error = Some(format!("{err:#}"));
                            if !crate::client::temporary(&err) {
                                row.outcome = Outcome::Error;
                                continue;
                            }
                            (PAUSE, false)
                        }
                    };
                    let next = start.elapsed() + delay;

                    queue.lock().unwrap().push((next, row, latest));
                }
            });
        }
    });
}

pub(super) fn run(args: Args) -> Result<()> {
    let mut rows = parse(&args.pr)?;
    let Some(timeout) = args
        .timeout
        .as_deref()
        .unwrap_or("30m")
        .parse::<SignedDuration>()
        .ok()
        .and_then(|time| Duration::try_from(time).ok())
    else {
        bail!("--timeout needs a time like 30m or 2h")
    };
    let client = client()?;
    wait(&mut rows, &args.except, timeout, |request, left| {
        let answer: PullAnswer = client.post_within(Route::Pull, request, left)?;
        Ok(answer.answer)
    });
    if args.json {
        println!("{}", crate::inbox::json(&rows)?);
    } else {
        for row in &rows {
            println!(
                "{}@{} {:?} (head {}, merge state {})",
                row.link,
                row.commit,
                row.outcome,
                row.head.as_deref().unwrap_or("unknown"),
                row.merge_state.as_deref().unwrap_or("unknown")
            );
            for need in row.failed.iter().chain(&row.findings) {
                println!(
                    "  {:?} {} {}",
                    need.what,
                    need.name,
                    need.url.as_deref().unwrap_or("")
                );
            }
            for warning in &row.missing_reviews {
                println!("  Missing review: {warning}");
            }
            if !row.waiting_for.is_empty() {
                println!("  Waiting for {}", crate::wait::list(&row.waiting_for));
            }
            if let Some(error) = &row.error {
                println!("  {error}");
            }
        }
    }
    if rows
        .iter()
        .any(|row| !matches!(row.outcome, Outcome::Finished | Outcome::Merged))
    {
        bail_exit!(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const NOW: &str = "2026-01-01T00:00:00Z";

    #[test]
    fn validate_the_whole_batch() {
        for pin in ["example/widget#2", "example/widget#2@abc1234", "bad@bad"] {
            assert!(parse(&[format!("example/widget#1@{SHA}"), pin.into()]).is_err());
        }
        assert!(
            parse(&[
                format!("example/widget#1@{SHA}"),
                format!("https://github.com/Example/widget/pull/1@{SHA}")
            ])
            .is_err()
        );
        assert!(parse(&[]).is_err());
    }

    fn snapshot(state: &str, waiting: &[&str], failed: bool, finding: bool) -> ReadAnswer {
        let checks = json!([{"name":"bot","state":"SKIPPED","ended":true,"required":false,
            "unreviewed":if state=="OPEN" {None}else{Some("Review rate limited")}},
            {"name":"test","state":"CANCELLED","ended":true,"required":false},
            {"name":"test","state":if failed {"FAILURE"}else{"SUCCESS"},"ended":true,"required":false}]);
        serde_json::from_value(json!({
            "result":"read","pull":{"repo":"example/widget","number":1,"title":"","url":"","state":state,
            "draft":false,"branch":"topic","onto":"main","mergeable":"MERGEABLE","merge_state":"UNSTABLE",
            "head":SHA,"read_at":NOW,"head_at":NOW,"updated_at":NOW,"checks":checks,"reviews":[],"comments":[],"threads":[]},
            "waiting_for":waiting,"failed":if failed {json!([{"what":"check","name":"test"}])}else{json!([])},
            "findings":{"open":if finding {json!([{"what":"findings","name":"bot"}])}else{json!([])},"reviewing":[]}
        })).unwrap()
    }

    #[test]
    fn keep_the_last_confirmation_and_missing_reviews_at_the_deadline() {
        let mut rows = parse(&[format!("example/widget#1@{SHA}")]).unwrap();
        wait(
            &mut rows,
            &["hold".into()],
            Duration::from_millis(500),
            |request, left| {
                let mut answer = snapshot("OPEN", &[], false, false);
                if request.latest {
                    let ReadAnswer::Read { pull, .. } = &mut answer else {
                        unreachable!()
                    };
                    for name in ["review", "hold"] {
                        pull.checks.push(
                            serde_json::from_value(json!({
                                "name":name,"state":"SKIPPED","ended":true,"required":false,
                                "unreviewed":"Review rate limited"
                            }))
                            .unwrap(),
                        );
                    }
                    std::thread::sleep(left);
                }
                Ok(answer)
            },
        );
        assert_eq!(rows[0].outcome, Outcome::Finished);
        assert_eq!(rows[0].missing_reviews.len(), 1);
        assert!(rows[0].missing_reviews[0].contains("Review rate limited"));
    }

    #[test]
    fn one_deadline_and_independent_results() {
        use Outcome::*;
        let pins: Vec<_> = (1..=32)
            .map(|n| format!("example/widget#{n}@{SHA}"))
            .collect();
        let mut rows = parse(&pins).unwrap();
        let calls = Mutex::new(Vec::new());
        wait(
            &mut rows,
            &["hold".into()],
            Duration::from_secs(1),
            |request, _| {
                assert_eq!(request.commit.as_deref(), Some(SHA));
                assert!(request.wait);
                calls.lock().unwrap().push(request.clone());
                Ok(match request.link.split_once('#').unwrap().1 {
                    "1" | "2" | "3" | "4" => snapshot("OPEN", &["optional"], false, false),
                    "5" => snapshot("OPEN", &["optional"], true, true),
                    "6" => snapshot("OPEN", &[], false, true),
                    "7" => snapshot("CLOSED", &[], false, false),
                    "8" => snapshot("MERGED", &[], false, false),
                    "9" => ReadAnswer::Private,
                    "10" if request.latest => ReadAnswer::OtherCommit {
                        newest: "b".repeat(40),
                        read_at: NOW.parse().unwrap(),
                    },
                    "11" => ReadAnswer::Busy,
                    _ => snapshot("OPEN", &["hold"], !request.latest, false),
                })
            },
        );
        assert_eq!(rows[0].waiting_for, ["optional"]);
        assert!(rows[6].missing_reviews.is_empty());
        assert!(rows[7].missing_reviews.is_empty());
        assert_eq!(rows[4].findings.len(), 1);
        assert_eq!(rows[4].failed.len(), 1);
        assert_eq!(rows[9].head, Some("b".repeat(40)));
        assert!(rows[9].failed.is_empty());
        let expected = [
            Timeout, Timeout, Timeout, Timeout, Failed, Findings, Closed, Merged, Error, Changed,
            Timeout,
        ];
        for (row, outcome) in rows.iter().zip(expected) {
            assert_eq!(row.outcome, outcome, "{row:?}");
        }
        assert!(rows[11..].iter().all(|r| r.outcome == Finished));
        assert_eq!(calls.into_inner().unwrap().len(), 32 * 2 - 6);
    }
}
