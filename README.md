# creator-portal

A local web portal for one creator's posts across Divoom's gallery,
Instagram, Facebook, Threads, TikTok and YouTube: each design with every
post of it and its numbers, the posting plan against what went out, how
posts are received over time, and the comments waiting for an answer.

It runs on your own computer, on 127.0.0.1 only. It holds no platform
credential: it reads each platform through that platform's own command-line
tool, run with `--json`, and every reply goes through that tool's own
`--dry-run` and `--force`.

Unofficial; not affiliated with or endorsed by Divoom, Meta, TikTok or
Google.

## What it shows

| View | What it is | Where it comes from |
|---|---|---|
| Content | Each design, every post of it on every platform, and each post's newest views, likes, comments, shares and saves with the age of the reading | the snapshot store, joined to designs by your publish ledgers, your calendar and links you make by hand |
| Calendar | Each planned post against what went out, from evidence: posted (with its link and when it was found), planned, due, failed or not confirmed yet (with the reason), minutes early or late, and an unlinked post published near the planned time as a suggestion; each post nothing planned, on the day it went out; and when each platform and the scheduler were last checked | your plan's `calendar.yaml`, the store, and the posting scheduler's records |
| Reception | One chart per count (followers, views, likes and the rest) across platforms: stacked into their sum, or as lines on one axis, or one platform alone on its own axis; totals by series and the median by posting hour; each with a table view. Below them, when it is set up, the brand site's visits and page views per day, its pages (a design's own page, `/d/<design>/`, by its title), where its visits came from (each platform, direct, the site itself, other sites) and its countries; then, when `affiliate_profile` is set, the Amazon Associates clicks, items ordered and earnings per day and by product, with Amazon's notices | the store only; the site's counts from Cloudflare Web Analytics, read by the hourly snapshot; the Associates figures from `amz-assoc`, read by the hourly snapshot at most once a day |
| Inbox | Comments waiting for an answer on every platform, a reply box with the platform tool's dry run, and a community watcher's recent events | each platform's `comments unanswered`, read fresh |
| Divoom | Your level, points, experience to the next level and today's missions, and the gallery's running contest (its entries and artists, and how an entry is titled) with Divoom's announcements, each with the time it was read | copies the snapshot keeps from `pixoo community rewards`, `contest` and, with `phone_messages`, `messages` |
| Playlists | Each playlist and custom page in your plan's order, its items' art and newest counts summed (with the oldest reading time), the account's own list as last read (what is missing from it and what it has besides), how big each cut between neighbours is, and a preview that holds each design and fades through dark to the next, with its tune or the playlist's soundtrack | your plan's `playlists.json`, the store, and copies kept by `playlists refresh` |
| A post | Its counts and their history, and its whole comment thread: each comment's name, time, likes and replies, yours marked | the store, and the platform tool's `comments list` |
| People | On each platform, one row a person: who comments (how many, when last, on which posts), who follows you and whom you follow, with a filter for followers you have not followed back; and the community watcher's follow-backs | copies kept by `people refresh`, by opening posts and, with `phone_people`, by the snapshot |

A read-only copy of Content, Calendar, Reception and Divoom (and, when you turn on
`phone_people` or `phone_messages`, Divoom's People, comment threads and
messages) can be read on a phone
(On your phone, below).

The page comes in three looks over the same data and the same addresses,
switched from its header and remembered in the browser with your light or
dark choice: **Gallery**, where the animated art leads; **Console**, a dense
workspace of sortable tables, sparklines and a command palette (⌘K); and
**Panel**, each design in a device bezel with its numbers as read-outs.
Every view has an address (`#/content`, `#/design/<slug>`,
`#/post/<platform>/<id>`, `#/post/<platform>/<id>/<comment>`,
`#/calendar/<date>`, `#/reception/<days>`, `#/divoom`, `#/divoom/conversations`, `#/playlists`,
`#/people`, `#/inbox`), so a link from one look opens in another. The Inbox reads every
platform only when you open it and say so.

A count a platform does not report shows as "—" and is stored as null,
never 0. Every number carries the time it was read. Snapshots are hours
apart, so a chart joins one reading to the next across hours with no
snapshot. It shades those hours and draws the join dashed or faded, and the
hover layer and the table give no number for them: they say "no snapshot"
or "between readings".
A platform read every few hours draws a line from one reading to the
next. A platform's total at an hour is the sum over its posts, so an hour that
read only some of them (a watcher's log that follows new posts alone, a
list cut at `post_limit`) is a gap too, and the chart says how many hours it
left out. A headline total adds up each post's newest reading and shows the
oldest of their times. Headlines cover every platform; no platform leads.
Each platform's own numbers are in the strip at the top, a table with one row
per platform and one column per count, and in the charts.
A platform whose tool is missing, prints the wrong profile, timed out, needs
its sign-in renewed or has been blocked says so in its own words, and the others keep
working.

## The website

The brand site's visits come from Cloudflare Web Analytics, through
Cloudflare's GraphQL Analytics API (`rumPageloadEventsAdaptiveGroups`). One
request per run reads the last 30 days, which are Cloudflare's days in UTC. It
replaces what is stored for those days, so a day read while it was still
going is completed by the next read. A day no read covered stays missing,
never 0. The hourly snapshot reads it at most once an hour. Both the host
and its `www.` twin are counted.

Cloudflare counts visitors together and gives no per-visitor data. The
portal stores and shows totals per day, and per day by page path, by
referring site and by country. A referring site counts as its platform
(`l.instagram.com` as Instagram, and so on). Apps often send no referrer,
so some visits from a platform count as direct. Cloudflare's beacon does
not see a page's `#` part, so a design is counted by its own path,
`/d/<design>/`.

Setting it up:

1. In the Cloudflare dashboard, turn on Web Analytics for the site (for a
   Pages project: its Metrics tab, then redeploy), and make an API token
   with one permission, Account → Account Analytics → Read, for the one
   account.
2. Put the token in the keychain with `security`, which asks for it
   and it is never on a command line:
   `security add-generic-password -U -s piekstra.creator-portal -a cloudflare-analytics -w`
3. `creator-portal config set website_account <the account id>` and
   `creator-portal config set website_host <the site's host>`.
4. `creator-portal website read` yourself. A new build's first read of
   the token asks the keychain once; allow it always, and the hourly runs
   read it with dialogs off. Until then they say `allow` and read nothing.

Changing `website_account` or `website_host` drops the counts stored for
the old one at the next read, so two sites never add up; the store keeps 184
days. A read that stops (a token to renew, a keychain to allow, a failure)
is said through `alert_command` as the platforms' stops are, and when it
reads again.

## Affiliate

The brand's Amazon Associates figures come from
`amz-assoc`, a command-line tool for Amazon Associates. Amazon
publishes no reporting API for Associates, so `amz-assoc` reads the Reports
page in a minimized Chrome window on the owner's profile. Each call takes
about 6 s. A read makes three calls in a row:

- `report daily` for the last 90 local days: clicks, items ordered and
  shipped, returns, revenue and earnings per day, stored by day and replaced
  on each read, since Amazon's figures change as orders ship and return;
- `report items` for the last 30 days: the figures by product;
- `status`: Amazon's notices on the Associates home page (missing tax or
  payment information, for example).

The hourly snapshot reads at most once a day:

| Last scheduled call today (`report daily`) | Next scheduled run |
|---|---|
| Read (exit 0) | Waits for tomorrow |
| Exit 3: Amazon wants the owner to sign in again | Waits for tomorrow; the card keeps the last good figures and shows `amz-assoc`'s remedy |
| Exit 1: Chrome missing, no display, or a window that stayed in sight | Waits for tomorrow |
| Exit 5, "try later" | Tries again, at most 3 calls a day |
| Exit 5, `report_endpoint`: Amazon's address changed | Waits until the `amz-assoc` program changes (a new build) |

`creator-portal affiliate read` reads at once, whatever the table says. The
portal never signs in. On exit 3 the owner runs the remedy
(`amz-assoc auth login --profile <name>`), then `creator-portal affiliate
read` or waits for the next day. Every call is logged with its exit code and
reason in `affiliate-runs.jsonl` in the data directory. The section lists the
latest calls under "Recent reads".

The snapshot must run in the owner's login session (the LaunchAgent does),
because a read needs a desktop. A changed address, or `amz-assoc` not
installed, is said through `alert_command`. A sign-in is not, because Amazon
may ask for one on most days.

Setting it up: `creator-portal config set affiliate_profile <amz-assoc profile>`.
`affiliate_program` names another program than `amz-assoc` on `PATH`. The
store keeps 366 days. Figures of another store id or currency replace what is
stored. The phone copy carries only the totals for 7, 30 and 90 days, and
when they were read. An `affiliate.json` this build cannot use (a newer
build's, or a damaged one) is set aside as `affiliate.json.unusable-<time>`
and the card says so; the next read starts afresh.

## How it reads the platforms

Every platform tool speaks one shape, the `social/v1` profile of the
piekstra CLI family ([cli-common DESIGN.md §1.8](https://github.com/piekstra/cli-common/blob/main/DESIGN.md)):

| Platform | Tool | Command prefix |
|---|---|---|
| divoom | `pixoo` ([divoom-64-cli](https://github.com/creator-desk/divoom-64-cli)) | `pixoo community` |
| instagram, facebook, threads | `meta` ([meta-cli](https://github.com/creator-desk/meta-cli)) | `meta --platform <name>` |
| tiktok | `tiktok` ([tiktok-cli](https://github.com/creator-desk/tiktok-cli)) | |
| youtube | `youtube` ([youtube-cli](https://github.com/creator-desk/youtube-cli)) | |

The portal asks each tool `info --json` first. A tool that does not
declare `social/v1` is shown as unavailable rather than guessed at. One
exception: a `pixoo` that predates the profile is read through its own
`pixoo community posts` and `unanswered` documents, for reading only, so a
Divoom history can start before it is updated.

The portal calls `accounts list`, `posts list --limit N`,
`comments unanswered`, `comments list <post>` and
`comments reply <post> <comment> <text>`. For Divoom, each snapshot also
calls `pixoo community rewards` and `contest`, and more with the phone
switches on (below). `meta` lists at most 100 posts at
a time, so the portal asks it again, with `--until <day>`, for older ones;
it cannot read past a day of more than 100. Each tool keeps its own sign-in
and renews it under its own lock. The portal's lock covers only the
portal's own calls: one lock per platform, with a bounded wait that ends
in "busy".

### Profiles

A tool that keeps several accounts takes `--profile <NAME>` on every command
that uses one. Name each platform's profile once, as its tool lists them
(`pixoo profiles list`):

```sh
creator-portal config set profile.divoom <NAME>      # instagram, facebook, threads, tiktok, youtube alike
creator-portal config set profile.divoom ""          # no profile again
```

The portal then gives `--profile <NAME>` to every command it runs for that
platform, `auth key` and `pixoo playlist` included. `info` and
`pixoo tune render` use no account and get none. With no profile set the
tools are called without the flag, so a version that predates it keeps
working. `creator-portal status` shows each platform's profile.

- **A tool that wants a profile, or does not know the one set** (exit 2),
  shows as "Profile to set", with the command above. It is told once
  through the alerts, puts no hold on the platform and does not slow the
  next reads, so the next hourly run reads the platform once the profile is
  set. So does a version too old for the flag: update it, or clear the
  setting.
- **The store keeps one account per platform.** With a profile set, the
  portal compares the account's id, or else its posts, with what is stored.
  It asks the tool each time, before it keeps anything read and before every
  reply, since a name can be signed in to another account later. A run of
  many calls asks again every minute, before its next call.
  When neither is there it shows "Profile is another account", and keeps and
  sends nothing: no count, follower list or comment of one account is taken for
  the other's, and no reply goes out as it. The first snapshot of a
  platform with nothing stored takes any account; until then its inbox,
  people, playlists and replies give the command that makes it. Setting a profile for the account read until now changes
  nothing that is stored. Clearing the setting also ends the comparison.
- **Another account** needs a portal of its own: a data directory and a
  settings file named by `CREATOR_PORTAL_DATA` and `CREATOR_PORTAL_CONFIG`.
  The hourly jobs use the default data directory only.
- A watcher's counts log (`watcher_stats`) comes from the watcher's own
  sign-in, which this setting does not change.

## The snapshot store

The platforms report current counts only. The portal's history is a
SQLite database it fills once an hour, and nothing else:

- It lives in the user data directory:
  `~/Library/Application Support/creator-portal/portal.db` on macOS, or
  `$XDG_DATA_HOME/creator-portal` elsewhere. `CREATOR_PORTAL_DATA`
  overrides it.
- It runs in WAL mode with one writer at a time.
- It carries a schema version. Migrations only go forward, and the file is
  copied to `backups/` before each one. It is also copied once a day, and
  14 copies are kept. `creator-portal backup` makes one now. Those are on
  the same disk: [A copy off this computer](#a-copy-off-this-computer) is
  for the day it fails.
- A snapshot stores at most one reading per post per hour. A second run in
  the same hour keeps the first reading.
- Each run records, for each platform, whether it worked, with the tool's
  version and the reason when it did not. `creator-portal status` shows
  them.
- A community watcher that already reads one platform's counts every hour
  (`watcher_stats` and `watcher_platform`, below) is that platform's
  source, so the platform is not asked twice. Each snapshot imports the
  watcher's new log lines. The portal reads that platform itself only once
  the log's newest line is two hours old, which means the watcher has
  stopped. A log line never replaces a reading the portal took in the same
  hour.
- Divoom's snapshot also reads `pixoo community rewards` and `contest`,
  and keeps the account's level, points, experience, today's missions and
  the running contest in `account/divoom.json`, named fields only. A part
  that cannot be read is a warning on the run and keeps its last copy and
  reading time. A document missing the fields read, and a copy that cannot
  be written, are warnings too. A copy this build cannot use, such as a
  newer portal's, is set aside as `account/divoom.set-aside-<time>.json`
  and not written over.
- With `phone_people` on, the same snapshot also reads Divoom's two follow
  lists and the threads of the posts whose count of comments changed since
  their thread was read, newest first, at most 10 a run. With
  `phone_messages` on, it reads the newest 10 message threads. Off, it reads
  neither, and with `phone_messages` off it deletes `messages/divoom.json`.
  A people copy this build cannot use is set aside with a warning.
- Those reads beyond the posts are made only when the portal reads Divoom
  itself, after the posts are stored, and they give way first. Divoom
  publishes no limit on reads, so:
  - they run one at a time, 3 seconds apart, at most once an hour in
    scheduled runs, and each takes the platform's lock for itself;
  - the first one refused, or not answered in time, ends them for that run.
    Nothing is retried. The time to the next doubles, up to 6 hours, and
    halves again after each run with no refusal. A wait also holds for
    Refresh and for `snapshot --again`;
  - a thread that could not be read goes after the others, and after two
    failures is left for a day, with a warning on the run, unless its count
    changes or you read it yourself;
  - the alert command is told once ("Divoom refused some reads"), and once
    more when they work again;
  - `extra/divoom.json` keeps two weeks of hours with the calls made and the
    least number of requests they came to; `creator-portal status` prints
    the last 24 hours. A run makes 5 requests; `phone_people` adds
    3 and one for each changed thread (at most 10), and `phone_messages`
    adds one or more (at most 11). With a profile set, a run whose reads go
    on for a minute or more also asks whose account it is, about once a
    minute, and counts that too.
  The posts are read every hour either way.
- One Meta app reads Instagram, Facebook and Threads. When one of them
  answers that Meta has blocked the app, the rest of that run, scheduled or
  not, does not ask the others, and each shows as blocked. It is not a hold:
  the next run that is due asks again. A block is its own state, `blocked`, and not a
  sign-in to renew, which would not lift it. A reply refused by a block
  exits 5, not 3.

### The schedule

`creator-portal schedule install` adds a launchd job that runs
`creator-portal snapshot --scheduled` at minute 7 of every hour. An hourly
pace is plenty for counts.

Instagram, Facebook and Threads are read every 6 hours. One Meta app reads
all three, and Meta blocked it after a day of hourly reads. Every run,
scheduled or interactive, the portal's Refresh included, skips a platform
until its pace has passed since the last run that called its tool, and says
when it is next. A run whose tool refused its profile does not count. Only
`creator-portal snapshot --platform <name>` reads it before its turn.
`read_every` sets any platform's pace. Its numbers count as stale
two hours past its pace, and its chart joins one reading to the next. An
hour between them has no value of its own, and a longer wait is a gap, joined
dashed and shaded.

A scheduled run never calls a tool in a way that could put up a dialog:

- On macOS a newly built tool's first keychain read may ask for
  permission. So when a tool's binary has not run here before, the run
  first asks that build `auth key --no-dialog --json`, which reads the
  tool's key with the keychain's dialogs turned off and cannot put one up.
  If that very build read its key with grant `always`, the run accepts it
  and reads the platform, and the run's result says so. Otherwise (a key
  that would need a dialog, or a tool without that command) the portal holds that platform ("held for you") until an
  interactive run: `creator-portal snapshot`, or Refresh in the portal. A
  tool that refuses the profile (missing, unknown, or too old for
  `--profile`) is not held: the platform shows as "Profile to set", and the
  next run that is due asks again. A
  build is asked once per run and profile, however many platforms it
  reads. A changed profile counts as a new build, since it may read another
  keychain item.
- A build the portal could not check is not taken for a new one. When
  `codesign` gives no answer about a tool in 5 seconds (a Mac with too much
  to do), the tool still counts as the one that ran here if its file is
  untouched since its signature was last read: the same device, inode, size,
  and modification and change times. Otherwise, or when the key check
  itself gives no answer in 30 seconds, that run leaves the platform alone
  and the next hourly run tries again, with no hold and no alert. (A tool
  that cannot be started at all shows as "Failed".) After
  three such runs in a row it shows as "Tool could not be checked" and the
  alerts tell it once.
- When a call runs out of time, most likely on such a dialog, the platform
  is held the same way.
- An interactive run accepts the binary it finds and lifts the hold once
  the platform answers. `creator-portal release <platform>` lifts a hold
  by hand.

### Alerts

A scheduled run can say when it stops reading a platform, and when it
reads it again, through a tool of your choosing: set `alert_command` to a
program and its arguments, and the portal adds the message as the last
argument. For Slack through `slck`, that is
`creator-portal config set alert_command slck,--profile,<profile>,messages,send,<channel id>`.

For Slack cards, add `--blocks-stdin,--no-unfurl` to that command and
`creator-portal config set alert_blocks on`. The portal then also gives
the command the alert as Block Kit JSON on its standard input: for each
problem a header, what it affects, and what happens next. The text stays
the notification's fallback, and goes alone if the card cannot be written
to the data directory.

The channel is for problems only. Nothing is sent for a count, for a
warning or for a stop that is still the same, and setting the alerts up
sends no test. Each message is written for a person on a phone:

> Creator portal: Instagram, Facebook and Threads stopped updating.
> Meta has blocked the app the portal reads through. Their posts, views
> and followers in the portal stay as they were today at 9:07 AM.
> Next: the portal tries again today at 9:07 PM. Open
> developers.facebook.com/apps and confirm anything Meta asks for. A
> message follows when it works.

- It says what is wrong, what that affects and what happens next, with
  times in this computer's time zone. The tool's own message, its error
  codes and the state's name are left to the Health card.
- One message per scheduled run that has news. Platforms that stopped the
  same way through the same tool share one notice, and those that read
  again share one line ("TikTok is updating again").
- News is worked out against what the alerts last told. A platform is
  news when it stops in a state not yet told, and when it reads again
  after a stop that was told. It stays quiet while the platform stays
  stopped. A hold that follows a told timeout is part of the timeout, and a
  plain failure after any told stop is the same stop.
- What was told moves on only once a message has gone. So a stop a run
  could not send, or one recorded by a run that ended before sending, is
  news again for the next scheduled run, and nothing is told twice. A run
  calls the tool at most once: nothing is retried within a run. What was
  told belongs to the command that told it, so after a change of channel
  or tool the next run tells the new one what is stopped now.
- An interactive run sends nothing, since you see its results.
- The alert tool is called like a platform's tool. A scheduled run calls
  only the command, binary and arguments alike, that has run here in an
  interactive run. Run `creator-portal alert` after setting
  `alert_command`, after changing any of it, and after the tool is
  rebuilt. It has the tool read its key (`auth key --json`, with the
  command's own `--profile`), where the keychain may ask once: choose
  Always Allow. It posts nothing. For a tool with no `auth key`, or to see a
  message arrive in a new channel, `creator-portal alert "<text>"` posts
  that text and allows the command. When `codesign` gives no answer about
  the tool in 5 seconds, `alert` and `followers --send` stop before posting
  and allow nothing: run them again. One that runs out of time (30 seconds) is not called unattended
  again until it has run interactively once more.
- An alert that fails does not fail the run, and is in its output (`alert`
  in `--json`, a warning otherwise). `creator-portal status` says whether
  alerts can be sent, which platforms they last told stopped, and how the
  last attempt went: its run's hour, its platforms, and why it was not
  sent.

### Health

A pill in every page's bar says whether the background jobs run: "Jobs
healthy", or how many need attention, how many stops are open and how
many warnings stand. It
opens the Health card. `creator-portal health` (and `/api/health`) gives
the same.

- **Jobs.** The portal's own (the snapshot, the phone copy's upload and
  the page server, each once its plist is installed), and any others
  named with `config set health_jobs`, each as `label=every[@heartbeat
  file]`, `every` as `3m`, `1h` or `always`:
  `creator-portal config set health_jobs "com.example.poster=3m@~/poster/state.json, com.example.daemon=always"`.
  One whose heartbeat is the `scheduler_state` or `watcher_state` file is
  shown as "Posting scheduler" or "Community watcher".
  A job on a schedule is overdue once twice its interval has passed
  since its last run, and stuck when a run has lasted twice its interval
  and at least an hour (launchd starts no other while it lives). Its last run is the heartbeat file's change time,
  counted from the Mac's last wake or start if that is later, so a Mac
  that slept does not make a job overdue. A job kept running is down
  when launchd has no process for it. Not loaded, overdue, stuck and down
  are red. A last run that exited with an error is shown and not counted.
- **Open stops.** The posting scheduler's (`stopped` in its
  `scheduler_state` file, by scope; the scope `notify` is its own alerts), the community watcher's (`watcher_state`), and
  the portal's own: a platform in a stopped state (an app blocked, a
  sign-in to renew), the Website read waiting on its token, an
  Amazon Associates sign-in, and an `alert_command` or
  `followers_command` that scheduled runs leave alone: because this build
  of it has not had an interactive run yet (after an upgrade, say), which
  an interactive `creator-portal alert` or `creator-portal followers --send`
  clears, or because its program is not installed.
- **Clearing a platform's stop.** Each names `creator-portal recheck
  <platform>`, for once what stopped it is put right. It makes one
  `accounts list` call instead of waiting for the next snapshot (up to
  six hours for Meta's platforms). If the answer names the platform's
  account, the stop is cleared, any hold is lifted, and so are the stops
  of platforms the snapshot left unasked because this one's app was
  blocked. If not, the stop stays, with what the tool said now. It stores
  no counts and does not move the platform's next read; a platform whose
  numbers are old shows as stale until then, and the alert that it reads
  again goes with that read. A platform that is not stopped is not asked,
  and one program (`meta` reads three platforms) is rechecked at most
  once in five minutes. It is an interactive command: the tool's keychain
  may ask.
- **Warnings.** A platform whose last good read gave nine tenths of
  `post_limit` posts or more: past the limit its oldest posts are no
  longer read and their counts stop. At the limit it is an open stop.
  Both name `creator-portal config set post_limit` with twice the limit,
  at most 1000 (the most it may be; at 1000 they name none). Raising it
  makes each snapshot ask its tool for more posts, so it is the owner's
  call. `creator-portal health --json` and `/api/health` list warnings
  in `warnings`, apart from `stops`, and `ok` does not count them; the
  pill does.
- **The copy off this computer.** With `backup_drive` set, the card shows
  the last good copy on your Drive, and `--json` has it in `backup`. It is a
  warning until there is a first one, and an open stop once every upload has
  failed for a day ([A copy off this computer](#a-copy-off-this-computer)).
- **What it costs.** One `launchctl list`, one `ps` for the running jobs'
  start times, two `sysctl` reads for the last wake and start, one
  `codesign -dvvv` for each of `alert_command` and `followers_command`
  that is set (5 s at most each; one that gives no answer is "could not
  check"), and a few small files. Nothing it runs can raise a dialog.
- **Alerts.** A scheduled snapshot and a scheduled upload each check, so
  either one notices the other stopping. Through `alert_command` they
  tell each job that turns red, and each stop no other alert tells (the
  scheduler and the watcher send their own, and the snapshot its
  platforms'): an Amazon sign-in, the scheduler's own Slack pause, a
  followers command that may not run, and a platform at the post limit. A
  warning is only shown on the card. The messages are worded like the
  platforms' ([Alerts](#alerts)). An alert command that may not run is told by
  nothing, since it is the alert that stopped; the card says so.
  Each incident is told once and once more when it ends (a stop that only
  changed into another is not told as ended), on the same
  rules as the platforms' alerts (`health-told.json`). A check that could
  not see everything (launchd did not answer, a state file did not read)
  ends nothing, and is never shown as healthy: its line says "Could not
  check everything" and the pill is grey.
- **On the phone.** The copy carries the line and the names of what is
  not well (jobs, stops and warnings), as of the upload. Once that is over two and a half hours old
  the pill says "Health as of" its time instead of anything about now,
  since the upload itself may have stopped. On the computer the pill
  checks again every five minutes.

### Followers card

Once a day a scheduled run can send each platform's followers through a
second tool: set `followers_command` the way `alert_command` is set, for
another channel say, and add `--blocks-stdin,--no-unfurl` and
`creator-portal config set followers_blocks on` for a Slack card.
`creator-portal followers` prints the same table and sends nothing.

| Platform | Count | 1 day | 7 days |
|---|---|---|---|
| Each configured platform | Followers at its latest reading | Against the newest reading a day before that one | Against the newest reading 7 days before it |

- A change compares two readings the store holds. The earlier one is no
  more than the platform's pace plus 2 hours older than a day (or 7) before
  the latest. When there is none, or a count was not reported, the change
  is a dash, never 0, and nothing is filled in.
- The table keeps to plain ASCII, its dash a `-`, so each character takes
  one column in Slack's code font too. Each column is as wide as its widest
  cell. With counts under 100,000, six platforms come to 31 columns, narrow
  enough that the table should fit a phone's code block without wrapping.
- Under the table, when each platform was last read (in each reader's own
  time zone on Slack), and which platforms are read every few hours.
- It goes from the first scheduled run at or after `followers_hour`, local
  time (default 20), once a day. A day on which no platform's count changed
  over the day sends nothing. A send that fails is tried by the next
  scheduled run that day, and does not fail the run.
- A scheduled run calls only the command that has run here interactively:
  run `creator-portal followers --send` after setting `followers_command`,
  after changing any of it, and after the tool is rebuilt. Sent from
  `followers_hour` on, that is the day's card. `--json` gives the rows,
  the text and the card.
- `creator-portal status` says whether the card can be sent and how the
  last day's attempt went.

## Playlists

The plan's `playlists.json` is the source of each playlist's name,
description, items and their order; custom pages add how long each item
shows and whether it plays back and forth. Each item is joined to its post
in the store by gallery id or by title, and through the post to its design
and art. A playlist's totals add up the counts its items report and carry
the oldest reading among them; an item the store has never seen adds
nothing and is listed as not stored.

Two copies are kept in the data directory and change only when you ask
(`playlists refresh`, or the page's button):

- **Cut sizes.** `flow_tool` measures how big each step between neighbours
  is (`pixoo-studio-flow/v1`). The portal hands it the store's posts as a
  `pixoo-community-posts/v1` file, so it needs no sign-in. Exit 1 (a
  playlist's members differ from the library's) still keeps the document.
- **The account's lists** (`--live`). `pixoo playlist list` and `show` sign
  in with the Keychain, which may ask for permission, so they run only when
  you ask for them; never from the hourly job. The page shows when
  they were read, and which planned items each list lacks or has besides,
  by title and id.

The cuts chart marks the plan tool's own threshold for a jarring cut, and
has a table view like every chart. The preview holds each design 25
seconds (a custom page's own time when it sets one) and fades through dark
to the next; with reduced motion it shows stills and waits for you. With sound on (it starts muted), it plays the design's tune, or the
playlist's soundtrack: `pixoo tune render` makes a WAV the first time one
is asked for (offline, no sign-in) and keeps it in the data directory.

## Comments and people

**Divoom → Conversations** lists artwork with saved comments or a positive
comment count. The newest dated comment or reply puts its artwork first.
Expand a piece to read the saved discussion. Only replies grouped by the
source are indented. A comment you wrote is marked **You** even when its
parent is unknown. Divoom’s count and the number saved (including replies)
can differ. Each has its own reading time.

This view never calls a platform tool. On the phone, the words and names
appear only when the copy includes Divoom threads (`phone_people`).
Otherwise the list uses the artwork and counts alone.

Opening a post shows the copy of its comments last read, with that time,
and reads them again with the platform's tool. A platform whose last
snapshot did not come through (held for you, never read, a sign-in to
renew, a failure) waits for the "Read the comments" button instead, and so
does a post whose last count was 0.
Each Inbox item and each comment in the watcher's log links to its place in
its post's thread.

People joins those copies by account: two names with one account id are one
person. It asks no platform anything until you press a button:

- **Read every post's comments** runs `comments list` once for each post
  whose last count was not 0, newest first. It stops at the first sign-in
  problem, so a dialog is not raised once for each post.
- **Read the followers** runs `pixoo community followers` and `following`.
  The other tools have no such command, so those columns show a dash.

A dash is never a guess. Someone missing from a list that was cut short may
still be on it, and someone with no comment found may have one on a post
not read yet, so both show "—" and not "no" or 0. A post whose last count
was 0 stands as read only if it was counted at most three hours before the
comments beside it.

What was read stays in the data directory until it is read again. Reading
all of a platform's comments or followers again drops the comments of posts
the portal no longer has. `people forget <platform>` deletes all of it,
with the message threads kept for the phone. A
copy this version cannot use (a newer portal's, or a damaged file) is never
written over: the next such reading to come through sets it aside under
another name, and People says where.

## On your phone

A phone can read a copy of the portal from anywhere, and nothing on your
computer is open to the network for it:

- Once an hour, at minute 12, `creator-portal publish` puts the copy in one
  file in your own Google Drive, in place of the last one.
- <https://creator-desk.github.io/creator-portal/> holds the portal's page and
  no data. You sign in there with the same Google account, and the page
  reads that file from your Drive.

Each asks Google for one permission, `drive.file`: the files this app made
and no others.

| On the phone | On your computer only |
|---|---|
| Content, Calendar and Reception, in all three looks, with every number's reading time | Comments, the people who wrote them, and followers, unless `phone_people` is on |
| Each post's last seven days by the hour | Its history before that |
| How many comments waited on each platform when the Inbox was last read, and when that was | The Inbox itself |
| Divoom: your level, points, experience and today's missions, and the gallery's running contest with Divoom's announcements | |
| With `phone_people`: Divoom's People view, each post's comment thread, and the comments waiting for your answer; with `phone_messages`: the message threads | Ids of the people in them |
| Each design's art at 64 by 64 pixels, when its file is a GIF | Playlists and tunes |
| Health: its line, and the names of the jobs that need attention, of the open stops and of the warnings, as of the upload | Why each stopped, and the jobs' labels and times |
| | Refresh, links and replies |

The line at the top says when the copy was made, and stands out once that
is more than three hours ago. Making it calls no platform tool: it reads
the store and files on your computer. The hourly run raises no Keychain
dialog; when it would need one it stops, and `creator-portal publish
status` says so.

### On the home screen

The page installs as an app: in Safari on an iPhone, Share and then Add to
Home Screen; in Chrome on Android, Install app. It opens on its own, without
the browser's bars. On an iPhone the app keeps its own sign-in, apart from
Safari's, so it asks for the Google account once more the first time.

It keeps the page's own files, never the copy or anything Google sends, so
that it opens quickly, and opens from them when the network has not answered
within four seconds. With the phone offline, Sign in says there is no
connection, since the copy is in your Drive. On a connection that is up but
reaches nothing, such as public Wi-Fi before its own sign-in page, Sign in
still leaves for Google and ends on the browser's error page.

### Moving the page to another address

The page names no address of its own: the manifest, the kept files and the
sign-in all work from wherever it is served. When it moves (a new owner of
the repository, a fork), the web client in step 3 below needs the new
JavaScript origin and redirect URI, and the consent screen's branding the
new home page, privacy policy and authorized domain. The copy in Drive stays
readable, since the client is the same. A phone keeps a sign-in and a home
screen app per address, so add the page again from the new address and sign
in once.

### Setting it up

Once, signed in to the Google account whose Drive is to
hold the copy. A fork uses its own Pages address in place of this one.

1. **A project.** In the [Google Cloud console](https://console.cloud.google.com/projectcreate)
   make a project named "Creator portal", and turn on the
   [Google Drive API](https://console.cloud.google.com/apis/library/drive.googleapis.com)
   in it.
2. **Its consent screen**, in the [Google Auth Platform](https://console.cloud.google.com/auth/overview):
   - *Get started:* the app's name ("Creator portal"), your address, and
     the audience **External**.
   - *Branding:* the home page `https://creator-desk.github.io/creator-portal/`,
     the privacy policy `https://creator-desk.github.io/creator-portal/privacy.html`
     and the authorized domain `creator-desk.github.io`. No logo: a logo must be
     verified by Google.
   - *Data access:* add the scope `https://www.googleapis.com/auth/drive.file`.
   - *Audience:* **Publish app**, so that it is in production. While an app
     is in testing, a sign-in ends after seven days.
3. **Two clients**, in [Clients](https://console.cloud.google.com/auth/clients):
   - Type **Desktop app**, named "Creator portal Mac". Download its JSON file.
   - Type **Web application**, named "Creator portal phone", with the
     JavaScript origin `https://creator-desk.github.io` and the redirect URI
     `https://creator-desk.github.io/creator-portal/`, the last slash included.
     Copy its client ID. Its secret is not used.
4. **Your computer.**

   ```sh
   creator-portal drive login --client-file <the downloaded file>   # opens the browser
   creator-portal drive folder create "Creator portal"              # prints gdrive:portal/<id>
   creator-portal config set phone_drive gdrive:portal/<id>
   creator-portal publish                                           # the first copy
   creator-portal publish schedule install                          # then hourly
   ```

   The client is now in the portal's own vault: delete the downloaded file.
5. **The page.** In the repository's settings, under Pages, set the source
   to GitHub Actions. Then:

   ```sh
   gh variable set GOOGLE_WEB_CLIENT_ID --body <the web client's ID>
   gh workflow run pages.yml
   ```

To end it: `creator-portal publish schedule remove`, `creator-portal drive
logout`, and delete the folder from your Drive.

Signing out on the phone forgets the sign-in there. It does not end it at
Google, which would end your computer's as well. The page signs in by a
plain redirect that returns a token good for an hour. Google supports that
way for older apps and recommends its own script to new ones; this page
runs no script but its own.

## A copy off this computer

The platforms do not give the history back, and the phone copy cannot
either: it holds a week of readings. So the store's newest daily backup can
go to your own Google Drive as well, with the sign-in and the hourly job of
[the phone copy](#on-your-phone) (steps 1 to 4 there; the copy works with or
without `phone_drive` set):

```sh
creator-portal drive folder create "Creator portal backups"     # prints gdrive:portal/<id>
creator-portal config set backup_drive gdrive:portal/<id>
creator-portal backup upload                                    # the first copy
creator-portal publish schedule install                         # hourly, if not yet installed
```

- The hourly `publish` run uploads each new daily backup, gzipped, then
  checks that the md5 Drive holds is the file's own. The newest 7 stay; an
  older one goes to Drive's trash only after the new one is checked.
- It uploads nothing to a folder that anyone else can open, and no backup
  that SQLite finds damaged.
- A folder with copies that this store did not make (a new computer's, before
  the restore) is left alone, so an empty store never pushes the history out.
  `backup upload --adopt` goes on there all the same.
- The Health card says when the last good copy was checked. When every
  upload has failed for a day it is an open stop, told once by the health
  alert. `creator-portal backup status` says the same, and why.

### Putting one back

1. Install creator-portal. A backup holds the store alone: the settings
   (`config.json`), the plan and the platform tools' sign-ins are set up
   again by hand.
2. Get the backup back, one of two ways:
   - Download the newest `portal-<day>.db.gz` from the folder at
     drive.google.com, then `creator-portal backup restore <file>`. This
     needs no sign-in in the portal. It takes a file from `backups/` too.
   - With the Drive sign-in and `backup_drive` set up again (a client of the
     same Google Cloud project, or Drive hides the files from it):
     `creator-portal backup restore --drive`, with `--day YYYY-MM-DD` for an
     older one.
3. `creator-portal status` shows the history. Run `creator-portal alert` and
   one `creator-portal snapshot`, so that scheduled runs may call the tools
   here.

`--dry-run` fetches and checks a backup, says what it holds and changes
nothing. A restore checks it first too, keeps the store as it was in
`backups/` (`portal-before-restore-<time>.db`, there until you delete it; a
damaged store is set aside in the data directory), and replaces it in one step, with the portal open or
not. Which builds scheduled runs may call, which platforms are held, and
every reply tried from this computer stay as they were here. The rest is as
the backup has it: readings and links made after it are gone, and are in the
copy kept first. After restoring from
a downloaded file with `backup_drive` set on a new computer, run
`creator-portal backup upload --adopt` once.

## Replies, exactly once

Replies are off unless the portal was started with `serve --writes`.
Even then, each reply takes two steps that you see:

1. **Preview.** The portal reads the comment's thread again, then runs the
   tool's `comments reply --dry-run`. It shows you that dry run, plus any
   earlier attempt on the same comment.
2. **Send.** The portal takes the platform's lock and reads the thread once
   more. It sends with `--force` only if the comment is still unanswered by
   you, and only the exact reply you previewed: the preview's token is
   bound to the platform, post, comment, text and like, works once, and
   expires after ten minutes.

Every attempt is recorded locally with the comment it answers. Two outcomes
need care:

- **No clear answer.** A reply that times out, or ends in an upstream error
  or unreadable output, may still have been sent. The portal does not call
  it failed. It reads the thread again and reports "sent" if your reply is
  there, otherwise "unknown". It never sends again on its own.
- **Answered elsewhere.** A comment answered meanwhile, in the platform's
  app, by another tool or by a watcher, is reported as answered, and
  nothing is sent.

`creator-portal reply <platform> <post> <comment> <text>` does the same
from a terminal. `--dry-run` stops after the preview. Without a terminal
to ask in, a send needs `--force`, or it exits 6.

Likes go only on comments on your own posts, through the tools' official
APIs, with `--like` on the reply.

## Security

Any web page open in your browser can send requests to a port on
127.0.0.1, so every request is checked:

- **Listener.** The portal binds 127.0.0.1 only. The `Host` header must
  name it, which defeats DNS rebinding.
- **Secret.** Every `/api/` route needs `X-Portal-Secret`. The secret is
  random, made at each launch, and written only into the page the portal
  serves.
- **Changes.** A change is a `POST` of JSON carrying this page's own
  `Origin`. Cross-site fetches are refused.
- **Art and tunes.** `/art/<art|face>/<slug>` serves a design's image and
  `/tune/<id>` a tune, without the secret, since an `<img>` or `<audio>`
  cannot send one, and only to the portal's own page (see SECURITY.md).
- **Content.** The page runs under a strict Content-Security-Policy:
  scripts and styles only from the portal itself, no inline script, no
  framing. Comment text, names and captions are other people's words. They
  are rendered as plain text, never as markup.

See SECURITY.md for what the portal keeps and how to report a problem.

## Install

```sh
make install                    # signed, from Cargo.lock
creator-portal config set plan_dir ~/path/to/plan      # where calendar.yaml lives
creator-portal ledger add ~/path/to/published.json --platform divoom --id-key gallery_id
creator-portal snapshot         # the first run, interactive
creator-portal schedule install # then hourly
creator-portal serve agent install --port 8766  # a read-only server, kept running
creator-portal serve --open     # or by hand; add --writes to reply from the page
```

`serve agent install` adds a launchd agent, `com.piekstra.creator-portal.serve`,
that starts `creator-portal serve --port N` at login and again whenever it
stops. It is always read-only: replies still need `serve --writes`, started
by hand on another port. Its log is `serve.log` in the data directory's
`logs` folder. `make install` restarts a loaded agent on the new binary; to
restart it after installing any other way:

```sh
creator-portal serve agent restart
# or: launchctl kickstart -k gui/$(id -u)/com.piekstra.creator-portal.serve
```

`serve agent status` says whether the port answers. While another program
holds the port, the agent tries again every 10 seconds and writes one line
to `serve.log` each time.

`creator-portal config show` prints every setting with its default.
Settings live in `~/.config/creator-portal/config.json`
(`CREATOR_PORTAL_CONFIG` overrides it):

| Key | What it is |
|---|---|
| `plan_dir` | A folder with `calendar.yaml`: dated entries, each a design with its series and a planned time per platform (`pixoo-studio-calendar/v1`). Name the copy your posting job reads: in another checkout the plan can be days behind |
| `health_jobs` | Other launchd jobs the Health card watches, as `label=every[@heartbeat file]` separated by commas, `every` as `3m`, `1h` or `always`; a job on a schedule needs its heartbeat file (see "Health"). A set replaces the whole list and an empty value clears it; `config show` prints it as a list of `{label, every_minutes, heartbeat}` (no `every_minutes` for `always`) |
| `affiliate_profile`, `affiliate_program` | The `amz-assoc` profile whose Associates figures the Affiliate section shows (set, it turns the source on), and the program, `amz-assoc` by default (see "Affiliate") |
| `website_account`, `website_host` | The Cloudflare account whose Web Analytics count the brand site, and the site's host. Both set turn on the Website section (see "The website") |
| `scheduler_state` | The posting scheduler's state file (JSON with `posts` keyed `<platform>/<design>`: each send's state, error, post id and address, and `live` once the scheduler found the post on its platform). The calendar reads it as evidence, and its addresses join a post sent under another id (TikTok, through Buffer). A path that cannot be read is a warning, never "nothing sent" |
| `ledgers` | Publish ledgers (`ledger add`): JSON whose top-level keys are design slugs, with post ids under a key you name, at any depth |
| `watcher_log`, `watcher_state` | A community watcher's events log (`YYYY-MM-DD HH:MM KIND detail` lines) and its state file, shown beside the inbox |
| `watcher_stats`, `watcher_platform` | That watcher's counts log (JSON lines, `{"v": 1, "at", "followers", "posts": [...]}`), imported by each snapshot and used in place of the portal's own read while it is current; the platform it watches (default `divoom`) |
| `port` | `serve`'s port on 127.0.0.1 (default 8765) |
| `post_limit` | How many of each platform's newest posts a snapshot reads (default 200) |
| `read_every` | Hours between a platform's reads, in every run, the page's Refresh included (`snapshot --platform <name>` reads it before its turn), 1 to 24, as `platform=hours` separated by commas (default 6 for the platforms whose program is named `meta`, 1 for the rest; a wrapper under another name needs it set) |
| `profile.<platform>` | The account's profile in that platform's tool, given to it as `--profile` (see [Profiles](#profiles)). Kept under `profiles` in the file, so the built-in platform list stays as it is, and it outranks a `profile` in that platform's `platforms` entry. `""` clears both. Default none |
| `platforms` | Replaces the built-in platform list: each `{name, program, prefix, args, legacy, disabled, profile}` |
| `playlists` | The plan's playlists file (`pixoo-playlists/v1`): playlists and custom pages, each item a gallery id or the title of one of your posts |
| `playlist_library` | The design library's `designs/playlists.json` (`pixoo-design-playlists/v1`), for each playlist's soundtrack, matched by title |
| `flow_tool` | The plan tool that measures cuts, as a program and its leading arguments separated by commas (for example `~/plan/venv/bin/python,~/plan/plan.py`); `playlists refresh` runs it with `flow --json --suggest` |
| `phone_drive` | The Google Drive folder the phone copy goes to, `gdrive:<profile>/<folder id>` |
| `backup_drive` | The Google Drive folder the store's newest daily backup goes to ([A copy off this computer](#a-copy-off-this-computer)). Unset, no backup leaves this computer |
| `phone_people` | `on` puts Divoom's people in the phone copy: followers and those you follow by name, who follows back, every kept comment thread, and the comments waiting for your answer, with no one's id. The hourly snapshot then also reads both follow lists, and each post's thread whose count of comments changed (at most 10 a run). Default off |
| `phone_messages` | `on` puts your newest 10 Divoom message threads in the phone copy (each one's name, time and last message), read by the hourly snapshot. Default off |
| `alert_command` | The tool a scheduled snapshot tells its stops and returns through, as a program and its leading arguments separated by commas; the message is added as the last argument (see [Alerts](#alerts)) |
| `alert_blocks` | `on` to also give that tool the alert as Slack Block Kit cards on its standard input, for `slck … --blocks-stdin` (default `off`) |
| `followers_command` | The tool the daily followers card goes through, set like `alert_command` (see [Followers card](#followers-card)) |
| `followers_blocks` | `on` to also give that tool the card as Slack Block Kit on its standard input (default `off`) |
| `followers_hour` | The local hour, 0 to 23, from which a scheduled run sends the day's card (default 20) |
| `pixoo` | The Pixoo tool (default `pixoo`): `playlist list`/`show` for the account's lists, only with `playlists refresh --live`, and `tune render` for tunes, which needs no sign-in |
| `art`, `art_face` | Where each design's drawing and its clock-face version are: path templates with `{slug}` for the design, separated by commas, tried in order (for example `~/designs/gallery/{slug}-art.gif`). GIF, PNG, WebP or JPEG; the page shows them, and `publish` puts a 64 by 64 copy of each GIF in the phone copy |

A post is joined to its design by, in order:

1. a link you made (`creator-portal link`, or the page's link form);
2. a ledger entry, which names the post by its id, or by its address under
   `url` beside that;
3. the scheduler's record of the send (`scheduler_state`), by its post id
   or by the address the platform gave back;
4. a calendar post that names its post id or address;
5. a suggestion you confirmed (below), shown as joined by "suggestion".

A calendar slot's status comes from evidence. It is **posted** once a
snapshot found the post on its platform, or the scheduler did after sending
it (each with the link and the time it was found). It is **failed** only
when the scheduler recorded a failure and no post is found. Once its time
has passed with neither, it is **not confirmed yet**, with the reason: what
the scheduler recorded, and when the platform was last read. The calendar
says when each platform and the scheduler were last checked, and says
beside the view when the scheduler's records are more than three hours old
or cannot be read. The scheduler's own error text shows on this computer
only (`error`); the phone copy carries the state and the reason, not it.

A slot's `state` in `calendar --json` and the page's calendar is one of
`out`, `planned`, `due`, `failed` and `unconfirmed`. Before the scheduler's
records were read, a past slot with no joined post was `missed`; it is now
`unconfirmed`, or `failed` on a failure the scheduler recorded.

The portal never infers a design from a post's own title or caption. It
suggests, and you confirm: the calendar view offers a likely post for a
planned slot, and a post no record joins whose title is exactly one
design's title (or that title and " Clock Face") carries that design as
`suggested`. `creator-portal link --suggested` lists and links them after
asking (`--dry-run` only lists them), and the page's Link does the same
under `serve --writes`, each only if the post is still unjoined and still
suggests that design. A confirmed suggestion never replaces a link, and
any later ledger or calendar entry for the post outranks it.

## Commands

| Command | What it does |
|---|---|
| `serve [--port N] [--writes] [--open]` | The web portal |
| `snapshot [--scheduled] [--again] [--platform P]` | Read every platform and store this hour, and the website's last 30 days when it is set up (at most once an hour). `--platform website` reads only the site. With `affiliate_profile` set, a `--scheduled` run also reads the Amazon Associates figures, at most once a day; `--platform affiliate` reads them now. A platform read every few hours (`read_every`) is skipped until its turn, `--again` included; `--platform <name>` reads it now |
| `status` | Each platform's profile, state, last good reading and any hold; the schedule; what the reads beyond Divoom's posts cost in the last 24 hours and when they run next; whether alerts can be sent |
| `designs`, `posts [--platform P] [--unjoined]` | The content view |
| `history <platform> <post>` | One post's counts at every stored hour, gaps included |
| `reception [--days N]` | The reception view's numbers |
| `website [--days N]` | The site's visits: per day, by page, by where they came from and by country |
| `website read` | Read the site's last 30 days now (a new build may ask the keychain once). Exit 3 for `token` or `allow`, 5 when Cloudflare did not answer or answered something else |
| `affiliate [--days N]` | The Amazon Associates figures over the last N local days (at most 366): totals, per day, by product, Amazon's notices and the latest calls |
| `health` | Whether the background jobs run, which stops are open, which warnings stand, and the last good copy of the store on your Drive (see "Health"). Read-only, no dialogs. Exits 0 either way: `ok` in `--json` says whether no job is red and no stop is open; `warnings` lists what will stop unless you act |
| `affiliate read` | Read now through `amz-assoc` (three calls, a minimized Chrome window each). Exit 3 when Amazon wants a sign-in (`signin`), 5 for anything else that did not read |
| `calendar [--from D] [--to D]` | The calendar view: every entry dated in the range or with a post planned or made in it, each post with its own day, and the posts that went out with no entry (`unplanned`, with no `planned_local`; their `design` is null when no record joins them to one) |
| `comments <platform> <post> [--kept]` | One post's comments, read now and kept; with `--kept`, the copy last read |
| `people` | The People view's document |
| `people refresh <platform> [--comments] [--followers]` | Read every post's comments, the follower lists, or both; name at least one (signs in: run it yourself, never from the hourly job) |
| `people forget <platform> [--dry-run \| --force]` | Delete the comments, follower lists and message threads kept for a platform |
| `inbox [--platform P]` | Comments waiting for an answer, read now |
| `reply <platform> <post> <comment> <text> [--like] [--dry-run \| --force]` | Reply once |
| `link <platform> <post> <design>`, `link ... --remove` | Join a post to a design by hand |
| `link --suggested [--dry-run \| --force]` | Link every unjoined post to the design its title names |
| `playlists` | The playlists view's document |
| `playlists refresh [--live]` | Measure every cut again with `flow_tool`; with `--live`, also read the account's lists (signs in: run it yourself, never from the hourly job) |
| `release <platform>` | Lift a hold |
| `recheck <platform>` | Ask a stopped platform whether it answers again, with one `accounts list`, and clear its stop if it does (see [Health](#health)). `state` is `ok` (it answered), `not_stopped`, `waiting` (rechecked less than five minutes ago; `next_at` says from when) or `busy` (another call on it is running), these last three with `asked` false; else the state it is still stopped in, as `status` names it: `blocked`, `signin`, `missing`, `unavailable`, `timeout`, `failed`, `profile`, `account` or `unverified`. `cleared` lists the platforms whose stop ended |
| `backup` | Copy the store now, on this computer. The newest 5 made this way stay |
| `backup status`, `backup upload [--adopt]` | The last good copy on your Drive; upload the newest daily backup now |
| `backup restore <file>`, `backup restore --drive [--day YYYY-MM-DD]` | Put a backup in place of the store. `--dry-run` only checks it; `--force` does not ask |
| `schedule install \| remove \| status` | The hourly job |
| `serve agent install [--port N] \| remove \| status \| restart` | The launchd agent that keeps a read-only server running |
| `publish` | Make the phone copy and upload it to your Drive, and with `backup_drive` set the store's newest daily backup too. The exit code is the phone copy's; a backup that did not go is a warning here and shows in Health. `--out FILE` writes it there instead |
| `publish status`, `publish schedule install \| remove \| status` | When it was last uploaded; its own hourly job |
| `drive login \| status \| logout \| folder …` | The Google sign-in and folder the phone copy is uploaded with |
| `alert [text]` | Let scheduled runs send their alerts through `alert_command`: this build of the program, with these arguments. The program reads its key, which may ask, and nothing is posted. With a text, that text is posted instead, which is also how a tool with no `auth key` is allowed. In `--json`, `allowed` says scheduled runs may use the command and `sent` whether a message was posted (false without a text). Run it again after changing any argument or updating the program |
| `followers [--send]` | Each platform's followers and their change over 1 and 7 days. `--send` sends the card through `followers_command` now and lets scheduled runs run that exact command |
| `config show \| path \| set`, `ledger list \| add \| remove` | Settings |
| `info`, `completions <shell>` | Family conventions |

Every command takes `--json` and prints one document tagged
`creator-portal-<view>/v1`. Exit codes follow the family's conventions:

| Code | Meaning |
|---|---|
| 0 | ok |
| 1 | any other failure; for `recheck`, not asked now (`waiting`, `busy`): try again later |
| 2 | usage, or a platform's profile that is to be set, is another account's, or has no snapshot to be compared with yet; for `recheck`, `profile` or `account` |
| 3 | sign-in to renew; for `website read`, no Cloudflare token or one Cloudflare refused (`token`), or a keychain that asks before this build reads it (`allow`); for `affiliate read`, Amazon wants the owner to sign in again (`signin`); for `recheck`, `signin` |
| 4 | not found |
| 5 | upstream (a platform that has blocked the app among them); for `recheck`, still stopped in any state not named above; or a reply whose fate is unknown |
| 6 | confirmation needed |

## Why this stack

**A Rust binary on cli-common**, like the platform tools it reads. The
crate `pk-cli-social` defines the documents the platform tools print. The
portal reads them through the same crate, so a change to the profile shows
up as a compile error here instead of an empty column. It also gets the
family's conventions as a matter of course: `--json`, exit codes, `info`,
config, completions, signing. One `cargo install` gives one binary with no
runtime to manage.

The other parts:

- **tiny_http.** Already in the family through divoom-64-cli. A
  synchronous server with one thread per request suits one person on
  localhost, and nothing listens beyond 127.0.0.1.
- **pk-cli-drive**, the family's Google Drive crate, for the phone copy and the store's copy: the
  sign-in, its vault, and an upload that is checked and retried. It is most
  of the portal's dependencies (TLS, HTTP, the keychain). **gif** and
  **flate2** make the copy small.
- **SQLite through rusqlite, bundled.** One file in the data directory. WAL
  lets the page read while the hourly job writes. `VACUUM INTO` gives
  consistent copies for backups and before migrations.
- **jiff** for time zones. The calendar is written in local time, and the
  views compare it with instants. chrono's time-zone support pulls in
  crates with open maintenance advisories.
- **saphyr** reads `calendar.yaml` as plain Rust. The serde_yaml family
  carries unmaintained-crate advisories.
- **A static frontend**, embedded in the binary. It is plain JavaScript
  modules and SVG with no build step and no third-party script, which is
  what lets the CSP say `script-src 'self'`. `web/core/` is what every look
  shares (the API, the model, number formatting, charts, art, addresses,
  and the reply, link and refresh pieces); each look is a module and a
  stylesheet under `web/skins/`. The charts follow one design method:
  - a fixed colour per platform, validated for colour-vision deficiency in
    light and in dark;
  - one axis per chart. Followers and each post count are one chart, stacked
    by platform into their sum (labelled "all platforms": someone who follows
    on two platforms counts twice), or switched to lines on one axis to
    compare them. Tapping a platform's name or band shows it alone on its own
    axis, so a small account's growth is visible. Bands run steadiest at the
    bottom, reordered as little as needed so that no two colours the palette
    validator cannot tell apart touch (`CLASH` in `web/core/charts.js`);
  - direct labels, a table view for every chart, and a hover layer;
  - gaps shaded and joined by a dashed or faded stretch, which has no
    number of its own. A stacked platform's last reading is carried on,
    faded, until its next.
- **The phone page is that same frontend.** `make site` copies `web/` and
  lays `site/` over it: a sign-in page, and a `core/api.js` that answers
  from the copy instead of the portal.

## Development

```sh
make verify    # fmt-check, clippy -D warnings, tests, web tests (Node), an offline smoke run
```

The tests run offline. They call stand-in platform tools (shell scripts
under `tests/fixtures/fake-social`) and use a fresh data directory and
config, so no test reads your store, your config or a real platform. The
fixtures are invented (`tests/fixtures/README.md`). A test walks every
tracked file for the shapes personal data takes.

## License

Copyright (C) 2026 Caleb Piekstra. Licensed under the GNU Affero General
Public License, version 3 only (AGPL-3.0-only); see LICENSE.
