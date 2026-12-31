# Changelog

## [0.3.0] - 2026-12-31

### Added

- *(client)* reach the Worker through a credential proxy ([#86](https://github.com/jdx/guichet/pull/86))
- *(worker)* take events from GitHub ([#87](https://github.com/jdx/guichet/pull/87))
- *(pr)* use finished copies longer where events arrive ([#90](https://github.com/jdx/guichet/pull/90))
- *(wait)* wait for a pull request's checks and reviews ([#91](https://github.com/jdx/guichet/pull/91))
- *(wait)* leave out checks that only hold pull requests ([#93](https://github.com/jdx/guichet/pull/93))

### Fixed

- *(status)* forget the result of a retired independent check ([#89](https://github.com/jdx/guichet/pull/89))

## [0.2.0] - 2026-12-31

### Added

- *(worker)* look things up with a GitHub App's own limit ([#81](https://github.com/jdx/guichet/pull/81))
- *(pr)* read each pull request once for all agents ([#85](https://github.com/jdx/guichet/pull/85))

### Fixed

- *(ci)* let only the job that needs octroi's token get it ([#83](https://github.com/jdx/guichet/pull/83))

### Other

- *(agents)* make .claude/skills a link to .agents/skills ([#84](https://github.com/jdx/guichet/pull/84))

## [0.1.0] - 2026-12-30

### Added

- save every GitHub notification and show whether any can be missing ([#1](https://github.com/jdx/guichet/pull/1))
- *(worker)* show the status on a page and deploy it from main ([#4](https://github.com/jdx/guichet/pull/4))
- *(worker)* check GitHub from the Worker ([#5](https://github.com/jdx/guichet/pull/5))
- keep track of who works on what ([#8](https://github.com/jdx/guichet/pull/8))
- *(worker)* [**breaking**] stop accepting SQL ([#9](https://github.com/jdx/guichet/pull/9))
- *(worker)* show work in progress and the independent check ([#11](https://github.com/jdx/guichet/pull/11))
- *(approve)* approve pull requests with a passkey ([#10](https://github.com/jdx/guichet/pull/10))
- *(approve)* approve a pull request with one tap ([#13](https://github.com/jdx/guichet/pull/13))
- *(worker)* show who is waiting for the user ([#12](https://github.com/jdx/guichet/pull/12))
- *(worker)* link to where pull requests are approved ([#14](https://github.com/jdx/guichet/pull/14))
- *(approve)* approve a stack of pull requests at once ([#16](https://github.com/jdx/guichet/pull/16))
- *(worker)* see how far along the user's pull requests are ([#18](https://github.com/jdx/guichet/pull/18))
- *(worker)* list what is ready to merge and what is stuck ([#19](https://github.com/jdx/guichet/pull/19))
- *(approvals)* support self-hosting passkey approvals on Cloudflare ([#25](https://github.com/jdx/guichet/pull/25))
- *(status)* name what the independent check found missing ([#33](https://github.com/jdx/guichet/pull/33))
- *(approve)* choose and confirm pull requests on one page ([#22](https://github.com/jdx/guichet/pull/22))
- *(worker)* take what needs no answer off the list ([#27](https://github.com/jdx/guichet/pull/27))
- *(worker)* know the size of pull requests and what they are on top of ([#28](https://github.com/jdx/guichet/pull/28))
- *(worker)* show what needs the user on one page ([#29](https://github.com/jdx/guichet/pull/29))
- *(approve)* say at once what is being read, and lead back to guichet ([#23](https://github.com/jdx/guichet/pull/23))
- *(approvals)* guide passkey enrollment with a private link ([#36](https://github.com/jdx/guichet/pull/36))
- *(approvals)* decide what an earlier go-ahead still covers ([#37](https://github.com/jdx/guichet/pull/37))
- *(approve)* show what merging it when it's done would wait for ([#38](https://github.com/jdx/guichet/pull/38))
- *(approve)* take a go-ahead for merging it when it's done ([#40](https://github.com/jdx/guichet/pull/40))
- *(approve)* merge a pull request when it's done ([#45](https://github.com/jdx/guichet/pull/45))
- *(approvals)* approve several and stacks on Cloudflare ([#49](https://github.com/jdx/guichet/pull/49))
- *(worker)* offer several approvals at once for Cloudflare too ([#50](https://github.com/jdx/guichet/pull/50))
- *(approvals)* lead to withdrawing an approval ([#58](https://github.com/jdx/guichet/pull/58))
- *(approvals)* list what is open on the start page of the Worker ([#57](https://github.com/jdx/guichet/pull/57))
- *(approvals)* confirm a waiting release preview with a passkey ([#59](https://github.com/jdx/guichet/pull/59))
- *(approvals)* merge a pull request when it's done on Cloudflare ([#63](https://github.com/jdx/guichet/pull/63))
- *(approvals)* list what merges when it's done on Cloudflare ([#64](https://github.com/jdx/guichet/pull/64))
- *(approvals)* discover selected repositories from the GitHub App ([#66](https://github.com/jdx/guichet/pull/66))
- *(inbox)* read the page from a command ([#68](https://github.com/jdx/guichet/pull/68))
- *(page)* leave releases out of the lists ([#69](https://github.com/jdx/guichet/pull/69))
- *(claims)* end a claim when its item is closed ([#70](https://github.com/jdx/guichet/pull/70))
- *(page)* show replies that whoever works on it left for hours ([#72](https://github.com/jdx/guichet/pull/72))
- *(done)* mark something as done from a command ([#74](https://github.com/jdx/guichet/pull/74))
- *(ignore)* never list something again, whoever writes there ([#75](https://github.com/jdx/guichet/pull/75))
- *(skill)* tell agents how to use guichet ([#76](https://github.com/jdx/guichet/pull/76))

### Fixed

- *(approve)* only take real lock files for dependency changes ([#26](https://github.com/jdx/guichet/pull/26))
- *(worker)* keep up with many pull requests ([#32](https://github.com/jdx/guichet/pull/32))
- *(approvals)* serve the browser script without Worker bundle helpers ([#35](https://github.com/jdx/guichet/pull/35))
- *(approvals)* avoid truncating enrollment responses in macOS terminals ([#39](https://github.com/jdx/guichet/pull/39))
- *(approvals)* label passkeys and explain how to finish enrollment ([#42](https://github.com/jdx/guichet/pull/42))
- *(approvals)* keep a confirmation for its two minutes ([#43](https://github.com/jdx/guichet/pull/43))
- *(approvals)* explain why a pull request review could not start ([#52](https://github.com/jdx/guichet/pull/52))
- *(approvals)* support enrollment over SSH and reuse the Worker owner ID ([#51](https://github.com/jdx/guichet/pull/51))
- *(approvals)* reject GitHub redirects on the pinned Workers runtime ([#54](https://github.com/jdx/guichet/pull/54))
- *(approve)* leave out cancelled checks that a newer run replaced ([#53](https://github.com/jdx/guichet/pull/53))
- *(approvals)* show what waits for an update after a push calmly ([#55](https://github.com/jdx/guichet/pull/55))
- *(check)* don't report calls in ignored repositories as missing ([#60](https://github.com/jdx/guichet/pull/60))

### Other

- Initial commit
- set up Entire and keep Clippy out of the Git hooks ([#3](https://github.com/jdx/guichet/pull/3))
- check guichet against GitHub independently ([#2](https://github.com/jdx/guichet/pull/2))
- give each job its own build cache ([#7](https://github.com/jdx/guichet/pull/7))
- migrate from eyre to jdx-err ([#17](https://github.com/jdx/guichet/pull/17))
- build a site for guichet.jdx.dev ([#21](https://github.com/jdx/guichet/pull/21))
- run the macOS tests once a day instead of on pull requests ([#34](https://github.com/jdx/guichet/pull/34))
- *(ci)* automate updates to the approval Worker ([#31](https://github.com/jdx/guichet/pull/31))
- *(deps)* update usage to v8 ([#44](https://github.com/jdx/guichet/pull/44))
- *(approvals)* share what reads GitHub between both programs ([#46](https://github.com/jdx/guichet/pull/46))
- *(approvals)* share the page between both programs ([#47](https://github.com/jdx/guichet/pull/47))
- *(approvals)* share the marking between both programs ([#48](https://github.com/jdx/guichet/pull/48))
- don't run the tests again when deploying the approval Worker ([#56](https://github.com/jdx/guichet/pull/56))
- *(approvals)* share what decides a later merge ([#61](https://github.com/jdx/guichet/pull/61))
- *(approvals)* share the loop of "merge when it's done" ([#62](https://github.com/jdx/guichet/pull/62))
- *(catch)* look up only the threads of a page when saving it ([#67](https://github.com/jdx/guichet/pull/67))
- *(skill)* cover done and ignore ([#79](https://github.com/jdx/guichet/pull/79))
- prepare releases with a signed packslip ([#77](https://github.com/jdx/guichet/pull/77))
- get the release token from octroi ([#80](https://github.com/jdx/guichet/pull/80))
