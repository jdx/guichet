# Feed scale test

Run `mise run test-feed-scale` from the repository root. It builds the real
Worker and starts a separate local entry point with a disposable D1 database.
Use `GUICHET_TEST_PORT` to change the default port of 19871. Let it finish
before editing the Worker so Wrangler won't reload it mid-run.

The test advances a simulated clock by a minute for each call to the feed
collector. One installation has 1,000 public repositories, each with 50 open
issues and 50 open discussions. The test substitutes the installation list
and GitHub query responses. It makes no calls to GitHub, needs no credentials
and uses the production scheduler, migrations and SQL. D1 batch metadata
measures rows read and written. The test reports aggregate feed reads
separately from scheduled work.

## Baseline

With Wrangler 4.177.0, all 100,000 summaries were included at minute 1,000
(16 hours 40 minutes). One aggregate page returned 100 entries, read 4,520
rows and wrote none. The rolling peak was 240 GraphQL queries in an hour.

| Simulated day | Catalog listings | GraphQL queries | Rows read | Rows written |
| --- | ---: | ---: | ---: | ---: |
| First sync | 144 | 3,438 | 3,339,878 | 803,164 |
| No changes | 144 | 4,000 | 4,437,212 | 812,144 |

Each catalog listing would take ten pages of 100 repositories, or 60 page
requests per hour. This excludes installation discovery and authentication.
The GraphQL query requests one page and a comment count per entry. Using
[GitHub's point estimate](https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api),
budget about one point per query here. Only GitHub can report the actual
charge. The test counts queries and does not simulate throttling.

Even unchanged lists have their scan markers rewritten during reconciliation.
At the second day's rate, 30 days would use about 24.4 million row writes
and 133 million row reads. Compare those numbers with the account's
[Cloudflare D1 allowances](https://developers.cloudflare.com/d1/platform/pricing/).
Local metadata is an estimate of production usage. Other Workers, storage,
queue deliveries, personal notifications and interactive traffic are outside
this measurement. Repositories with multiple pages and webhook bursts can
require more work.
