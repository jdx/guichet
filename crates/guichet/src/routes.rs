//! What the commands ask the Worker for. A proxy that holds the token has to let all of it
//! through, so a test compares this list with the rule in `docs/start.md`.

macro_rules! routes {
    ($($name:ident = $path:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub enum Route { $($name,)* }

        impl Route {
            #[cfg(test)]
            const ALL: &[Self] = &[$(Self::$name,)*];

            /// Without the slash in front.
            pub fn path(self) -> &'static str {
                match self { $(Self::$name => $path,)* }
            }
        }
    };
}

routes! {
    Activity = "activity",
    AgentInbox = "agent-inbox",
    Approvals = "integrations/v1/approvals",
    ApprovalHistory = "integrations/v1/approvals?history=1",
    Builds = "integrations/v1/builds",
    Done = "done",
    Feed = "feed",
    FeedRead = "feed-read",
    Ignore = "ignore",
    Inbox = "inbox",
    Incident = "incident",
    Jobs = "jobs",
    List = "list",
    Owners = "owners",
    Pull = "pr",
    Queues = "queues",
    Read = "read",
    Report = "report",
    ReportRevision = "report-revision",
    Run = "run",
    Signals = "signals",
    Start = "start",
    Status = "status",
    Stop = "stop",
}

#[cfg(test)]
mod tests {
    use super::Route;
    use std::collections::BTreeSet;

    const GUIDE: &str = include_str!("../../../docs/start.md");

    fn guide() -> &'static str {
        let (_, guide) = GUIDE
            .split_once("## Keep the token on another computer\n")
            .unwrap();
        guide.split_once("\n## ").unwrap().0
    }

    /// The `paths` of the rule.
    fn listed() -> BTreeSet<String> {
        let (_, rest) = guide().split_once("paths = [").unwrap();
        let (paths, _) = rest.split_once(']').unwrap();
        let paths = paths
            .split(',')
            .map(str::trim)
            .filter(|path| !path.is_empty());
        paths.map(|path| path.trim_matches('"').into()).collect()
    }

    #[test]
    fn the_proxy_rule_in_the_docs_allows_every_command() {
        // fnox compares the path without what is after the `?`.
        let paths = Route::ALL.iter().map(|route| route.path());
        let paths = paths.map(|path| path.split('?').next().unwrap());
        let called: BTreeSet<_> = paths.map(|path| format!("/{path}")).collect();
        assert_eq!(listed(), called, "docs/start.md has other paths");
    }

    #[test]
    fn the_docs_say_what_each_route_allows() {
        for path in listed() {
            let row = format!("| `{path}` | ");
            assert!(
                guide().contains(&row),
                "docs/start.md doesn't explain {path}"
            );
        }
    }
}
