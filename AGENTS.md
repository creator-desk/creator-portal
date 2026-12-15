# AGENTS.md

How to work in this repository. README.md says what the portal does and
why it is built this way; read it first.

## Layout

| File | What it owns |
|---|---|
| `src/main.rs` | The clap tree, text output, exit codes |
| `src/config.rs`, `src/paths.rs` | Settings (pk-cli-config) and the data directory |
| `src/runner.rs` | Running a platform tool: PATH lookup, `--json`, timeouts, the family's error document, per-platform locks, code-signature hashes |
| `src/platforms.rs` | One platform: `info` probe, the profile check, reads, the reply call, and the read-only adapter for `pixoo community`'s own documents |
| `src/profile.rs` | The profile each platform's tool is given: its refusals (state `profile`), and whether it is the account stored (state `account`) |
| `src/store.rs` | The SQLite store: migrations, backups, runs, posts, counts, accounts, holds, links, rechecks, reply attempts |
| `src/website.rs` | The brand site's visits from Cloudflare Web Analytics: the GraphQL read, the keychain token read with dialogs off on scheduled runs, `website.json`, the stored days and the `website` view |
| `src/health.rs` | The Health card: launchd jobs (`launchctl list`, `ps`, `sysctl` wake and boot times, heartbeat files), the sources' open stops, the line for the phone, and the once-per-incident alerts (`health-told.json`) |
| `src/affiliate.rs` | The Amazon Associates figures through `amz-assoc`: the once-a-day rule by exit code and `error.reason`, the three calls and their log (`affiliate-runs.jsonl`), `affiliate.json`, the stored days, the `affiliate` view and its phone copy (totals only) |
| `src/snapshot.rs` | One hourly snapshot and the rules that keep a scheduled run from raising a dialog |
| `src/recheck.rs` | `recheck <platform>`: one `accounts list` that clears a stopped platform's stop, at most once in 5 minutes per program, kept apart from the runs so the pace stands |
| `src/alert.rs` | A scheduled run's stops and returns, sent once through the configured alert tool; the checked, unattended call that `followers.rs` also makes |
| `src/notice.rs` | The words and the Slack card of a message about a problem: what is wrong, what it affects, what happens next. Alerts are for problems only, and never carry a tool's own message |
| `src/followers.rs` | The daily followers card: each platform's count and its change over 1 and 7 days, sent once a day through `followers_command`, the day sent kept in `followers-sent.json` |
| `src/import.rs` | A watcher's counts log into the store |
| `src/plan.rs` | `calendar.yaml` and publish ledgers; joining posts to designs |
| `src/views.rs` | The documents each view shows |
| `src/inbox.rs` | The inbox, and replies exactly once |
| `src/watcher.rs` | A community watcher's events log and state, read only |
| `src/server.rs` | `serve`: request checks, routes, confirmation tokens |
| `src/art.rs` | Finding a design's art through the configured path templates |
| `src/playlists.rs` | Playlists and custom pages joined to posts; the kept copies of the account's lists and the cut sizes; tunes |
| `src/people.rs` | One post's comments and one platform's follower lists, read when asked, or by the snapshot with `phone_people` (`snapshot_read`), and kept; everyone joined across them; `phone` shapes them for the phone copy without ids |
| `src/account.rs` | The account's own standing (`pixoo community rewards` and `contest`), read by the snapshot at `extra.rs`'s pace and kept, named fields only |
| `src/extra.rs` | The pace of the snapshot's Divoom reads beyond the posts: the gap, the wait after a refusal, and what each hour cost |
| `src/messages.rs` | The direct-message threads (`pixoo community messages`), read by the snapshot only with `phone_messages`, kept without user ids |
| `src/kept.rs` | Copies kept as JSON files in the data directory: tagged with a schema, replaced whole |
| `src/phone.rs`, `src/thumb.rs` | The phone's copy: one document from the store and files, and the art in it at 64 by 64 |
| `src/publish.rs` | Uploading that copy to the owner's Drive (pk-cli-drive) |
| `src/offsite.rs` | The store's newest daily backup on the owner's Drive (`backup_drive`), sent by the same job, its md5 checked, 7 kept (`offsite.json`); `backup restore` |
| `src/schedule.rs` | The launchd jobs |
| `web/` | The page, embedded at build time: `index.html`, `app.js` (reads the documents and mounts a skin), `core/` (what every skin shares, the Divoom, Playlists and People views, the comment thread and the player included), `skins/<id>/` (each look's `skin.js` and `skin.css`). `ASSETS` in `server.rs` lists every file; a test keeps it in step with the folder |
| `site/` | The phone page, published to GitHub Pages: what `site/build.mjs` (`make site`) lays over `web/`, with the home-screen icons `site/icons.mjs` draws from `icon.svg` and the file list `sw.js` keeps. `core/api.js` stands in for `web/core/api.js` and exports every name it does |

## Rules that hold everywhere

- **Library-specific data stays out of the code.** Plan, series, designs,
  ledgers and watcher files come from config paths.
- **Platform calls go through the platform's tool.** The portal holds no
  platform token, calls no platform API itself, and takes the per-platform lock for
  every call it makes. (`pixoo tune render` is not such a call: it makes a
  sound file offline, with no account, network or Keychain.)
- **A tool is given its platform's profile.** Every command that uses an
  account carries `PlatformCfg::profile_args` (`runner::argv` adds it; a
  call made another way adds it itself), and nothing is passed when none is
  set. `info` and `pixoo tune render` use no account and never carry it. A
  refused profile (exit 2) is not a refusal at the platform: no hold, no
  longer wait.
- **One account per platform.** Before something read with a profile is
  stored or kept, or a reply is sent, `profile::same_account` (a snapshot)
  or `profile::check` (any other call, under the platform's lock) says it is
  the account stored. It asks the tool each time: a name can be signed in to
  another account, so never keep the answer. A run of many calls checks
  again every minute (`profile::Watch`).
- **Unreported is not zero.** A count a platform does not report is null in
  the store, in every document and in the page. Never default it to 0.
- **History is never invented.** A view shows the age of each number and
  shows a missing hour as missing: shaded, with no number in the hover layer
  or the table. A chart joins the readings on either side, dashed or faded,
  because snapshots are hours apart (the owner's call); the join is drawing,
  never a value. A stacked total that includes a join or a carried-on reading
  says "about". Never present an old reading as current.
- **Unattended runs raise no dialog.** A scheduled run calls a platform
  tool's binary that has not run interactively (with the profile it is
  given now) only as `auth key --no-dialog --json`, which cannot raise a
  dialog. It accepts the build when that build read its key with grant
  `always`, and otherwise holds the platform, as it holds one whose call
  timed out (`snapshot.rs`). A build that could not be checked is neither:
  the run leaves it alone (`unchecked`, then `unverified` from the third run
  in a row), and nothing is held. A tool that refuses the profile there has read
  no key, so it is not held: the state is `profile`, and the next run that
  is due asks again. The alert tool and the followers card's command have no
  such check: a scheduled run calls only the command that has run
  interactively, through `alert::allowed`, `alert::send_and_allow` and
  `alert::call` (`alert.rs`, `followers.rs`). Keep it that way. Do not add
  a retry loop around a tool call.
- **Divoom's extra reads give way.** A call to Divoom a snapshot makes
  beyond accounts and posts goes through `extra::Pace::ask`, with the
  requests it makes counted. The first refusal ends them for that run.
- **The phone copy is the owner's own numbers**, unless the owner turns on
  `phone_people` or `phone_messages`. Then it also holds, for Divoom, other
  people's names and words (followers, comment threads, message threads'
  last messages), built in `people::phone` and `messages.rs` from named
  fields only. Either way it holds no id of anyone else (comment ids are
  replaced by their place in the thread) and nothing about this computer
  (a path, an error's words). Making it calls no platform tool. No data goes in this
  repository or in what Pages publishes, and the page runs no script but
  its own.
- **Replies are sent once.** A preview re-reads the thread and runs the
  tool's dry run. A send re-reads the thread under the lock and passes
  `--force` for exactly the previewed action. A send without a clear
  answer is looked up in the thread and never retried. Every attempt is
  recorded first.
- **Other people's words are text.** Comment text, names, titles and
  captions are set with `textContent`. No `innerHTML`, no inline script or
  style: the CSP forbids them and must stay strict.
- **Every request is checked** in `server.rs`: Host, secret, Origin and
  `--writes`. A new route goes behind the same `gate`. A route that changes
  anything is a `POST`. One that changes what a platform holds (a reply) or
  what a person decided (a link) also checks `writes`. One that only reads
  again and keeps what it read (`/api/snapshot`, `/api/playlists/refresh`,
  `/api/people/refresh`, `/api/thread`) does not: a read-only portal can
  still be brought up to date, and only when a person presses its button or
  opens a post (`readsByItself` in `thread.js` says which posts may be read
  on opening).
- **The store migrates forward only.** Never edit a migration that has
  shipped; append the next one. `Store::open` copies the file before each
  migration and refuses a schema newer than it knows.

## Tests

`make verify` must pass. It runs `cargo fmt --check`, `clippy -D warnings`,
the Rust tests, the web tests (Node's test runner, so Node must be
installed) and an offline smoke run.

- Unit tests sit beside the code. `tests/cli_surface.rs` drives the binary.
  `tests/serve.rs` starts `serve` on a free port and speaks HTTP to it.
  `tests/web/` tests the page's own logic with Node's test runner
  (`make web-test`), no packages.
  `tests/playlists.rs` drives `playlists` with stand-in Pixoo and plan
  tools that log every call, and `tests/people.rs` does the same for
  `comments` and `people`.
  `tests/fixtures/profiled/` stands in for a tool that requires
  `--profile`.
  `tests/no_personal_data.rs` scans tracked files.
- Platform tools are stand-ins: shell scripts that print fixture documents
  (`tests/fixtures/fake-social/`, and the ones written inside the tests).
  No test may run a real platform tool, read the owner's store or config,
  or touch the keychain.
- Every fixture is invented: `Commenter A`, `Example Studio`, ids
  `9000NN`, `1000000NN` or `dummy…`, hosts `.invalid` or `.example`.
  `fixtures_are_invented` checks this.
- A skin imports `core/` and nothing from another skin. Anything two skins
  need (a number's honesty rules, a reply, a link, a chart) belongs in
  `core/`, so it behaves the same in every look.
- Charts and the page: run `serve` against a throwaway store
  (`CREATOR_PORTAL_DATA`, `CREATOR_PORTAL_CONFIG`) and look at the page in
  light and dark before calling a change to `web/` done. Screenshots of a
  real account stay out of the repository (`*.png` is ignored).

## Publishing

This repository is public.

- Run `ppr check` before each push and each pull request.
- Every pull request is reviewed with `cr` (the piekstra-dev reviewer).
- Commits and PR bodies carry no personal data and no account values.
