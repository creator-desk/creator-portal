# Security

## What creator-portal keeps

| What | Where |
|---|---|
| Settings: paths to the plan, ledgers, watcher files and design art, the port, the platform list, the profile name each platform's tool is given, the alert and followers commands | `~/.config/creator-portal/config.json` |
| The snapshot store: posts, hourly counts, follower counts, each run's outcome, links (made by hand, or by confirming a suggestion), holds, each platform's last recheck, accepted tool binaries (path, code signature, and the file's inode, size and times), and every reply attempt with its text | `portal.db` in the data directory (owner-only) |
| The account's playlists as last read (names, items, other authors' post titles and names), the cut sizes, the posts handed to the plan tool, and rendered tunes | `playlists-live.json`, `playlists-flow.json`, `playlists-posts.json` and `tunes/` in the data directory |
| How many Divoom calls each of the last two weeks' hours made beyond the posts, and the tool's message when one was refused | `extra/<platform>.json` in the data directory |
| Comments on your posts (names, account ids and words of the people who wrote them) and your follower lists (names and account ids), as last read, by you or, with `phone_people`, by the hourly snapshot. `people forget <platform>` deletes them | `people/<platform>.json` (and `people/<platform>.set-aside-*.json`) in the data directory |
| With `phone_messages`: your newest 10 direct-message threads, each with the other person's name, its time and its last message, as the hourly snapshot last read them. The next snapshot with it off deletes them, and so does `people forget <platform>` | `messages/<platform>.json` in the data directory |
| Your Divoom level, points, missions and the running contest, as last read | `account/<platform>.json` in the data directory |
| When the phone copy was last uploaded and why it was not; and how many comments waited on each platform when the Inbox was last read (numbers and times only) | `published.json` and `inbox-seen.json` in the data directory |
| If you set up the Website section: the site's visits and page views per UTC day, in total and by page path, referring site and country (counts only), the Cloudflare account id and host they were read for, and when they were last read and why not. The phone copy carries the counts and when they were read, not the account id or why a read failed | `portal.db` and `website.json` in the data directory |
| If you set up the Affiliate section: the Amazon Associates figures per local day (clicks, items ordered and shipped, returns, revenue and earnings), the store id and currency they are of, the figures by product (ASIN and title) and Amazon's notices as last read, and each `amz-assoc` call's time, exit code and reason. The phone copy carries only the totals and when they were read | `portal.db`, `affiliate.json` (and `affiliate.json.unusable-*`, a copy this build could not use) and `affiliate-runs.jsonl` in the data directory |
| If you set up the Website section: a Cloudflare API token that can only read the one account's analytics | the Keychain, service `piekstra.creator-portal`, account `cloudflare-analytics` |
| If you set up the phone copy: a Google sign-in for the `drive.file` permission, and the client it uses | a sealed vault of the portal's own, its key in the Keychain |
| Backups of the store | `backups/` in the data directory (owner-only) |
| If you set `backup_drive`: which backup was last uploaded, its size, md5 and time, and why the last upload failed | `offsite.json` in the data directory |
| Which platforms the alerts last told stopped and in which state, the alert command that told them, and the last attempt (its hour, platform names, whether it was sent and why not) | `alerts-told.json` in the data directory |
| Which background-job incidents and stops the health alerts last told (job labels, and each in a line), and the alert command that told them | `health-told.json` in the data directory |
| The day the followers card was last sent, the followers command that sent it, and the last attempt (its day, outcome and why it was not sent) | `followers-sent.json` in the data directory |
| The scheduled job's log | `logs/` in the data directory |

The data directory is `~/Library/Application Support/creator-portal` on
macOS. The portal keeps no platform credential; the one token it reads
itself is the Cloudflare analytics token above, sent only to
`api.cloudflare.com`. Each platform's tool keeps
its own sign-in, in its own keychain item or vault. The name set with
`config set profile.<platform>` only says which of a tool's sign-ins to use.

## The local web server

- `serve` listens on 127.0.0.1 only.
- Every request must name that listener in `Host`.
- Every API request must carry a secret that is made at each launch and
  appears only in the page the server serves.
- Design art (`/art/<art|face>/<slug>`) is the one exception: an `<img>`
  cannot send the secret. It is served only to this page or a typed
  address (`Sec-Fetch-Site` of `same-origin` or `none`), never to another
  site or another local port; the slug must be lowercase letters, digits
  and hyphens; and the file must match one of your `art` or `art_face`
  templates, be a GIF, PNG, WebP or JPEG, and be at most 16 MB. A template
  can name any folder your account can read, so point it only at art.
- Tunes (`/tune/<id>`) follow the same rule as art: no secret, this page
  or a typed address only, and an id of lowercase letters, digits and
  hyphens. The first request for a tune runs `pixoo tune render` once
  (offline, no sign-in) and keeps the WAV in the data directory.
- Reading the account's playlists signs in with the Pixoo tool's Keychain
  item. It runs only when you ask (`playlists refresh --live`, or the
  page's button with that choice), never from the hourly job or a page
  view, and its result is kept as a copy in the data directory.
- A post's comments and an account's follower lists are read by the
  platform's tool with its own sign-in: comments when you open a post or
  press a button, follower lists only at a button or by `people refresh`.
  Neither is read by the hourly job. The results are kept as copies in the
  data directory; a page view of People reads only those.
- A change must also be a JSON `POST` from the page's own origin.
- Replies and links need `serve --writes`. The refresh buttons do not:
  reading the platforms, their comments and followers, measuring the cuts
  and reading the account's playlists change nothing on a platform, only the copies kept in the data
  directory. They are `POST`s with the secret from the page's own origin,
  like any change, and one refresh of the playlists runs at a time.
- The page's Content-Security-Policy allows scripts and styles from the
  portal only, and forbids framing.
- Text from the platforms is rendered as text.

The secret protects against other web pages in the same browser, not
against other programs running as you. Anything running under your
account can read the page and the store, as it can any file of yours.

## The phone copy

Nothing is uploaded unless you set it up (README, "On your phone").

- **What leaves your computer.** One gzipped JSON file, to your own Google
  Drive: your designs, posts and plan, the counts each platform reported
  with their times, each platform's state, how many comments wait, and the
  art at 64 by 64 pixels, and your own Divoom level, missions and the
  running contest, with the Website section the site's counts per day,
  page, referring site and country, and with the Affiliate section the
  Associates totals (clicks, items, earnings) for 7, 30 and 90 days, and the Health line with the names of the jobs that need attention, of the open stops and of the warnings (a job's last label part, a stop's or warning's scope and source; not why it stopped). It holds no path or error text of your computer (a calendar
  slot carries its state and reason, never the scheduler's error), and no
  id of anyone else. Unless you turn them on, it holds no comment and no
  name of a person who commented or follows you:
  - `phone_people` adds, for Divoom, each follower's and followed person's
    name, whether each follows back, and each kept comment thread's names
    and words, with the comments still waiting for your answer.
  - `phone_messages` adds the name, time and last message of your newest 10
    direct-message threads.
  - Either one also makes the hourly snapshot read what it adds. Unlike the
    computer's own store, the Drive file syncs to Google and to every device
    signed in to it, and something deleted on the platform stays in it until
    the next hourly upload. Turning one off leaves it out of the next upload.
- **What the sign-in can reach.** `drive.file`: the files this app made.
  Not the rest of your Drive.
- **The page** at `creator-desk.github.io/creator-portal/` is fixed files built
  from this public repository, with no data, no third-party script, and a
  Content-Security-Policy that lets it contact only itself and
  `www.googleapis.com`. The policy is in the page, since Pages sets no
  headers, so it cannot forbid framing; the page does not run inside
  another.
- **On the phone**, the sign-in lasts an hour and is kept in the tab's
  session storage; the account's address is kept so that Google need not
  ask for it. The copy is not stored.
- **The kept files.** A service worker (`site/sw.js`) keeps the page's own
  files, so that it opens with no connection. It answers only for those
  addresses, from the network first. Google's sign-in, the Drive copy and
  every other address pass it by, and nothing they send is stored.
- Other pages at `creator-desk.github.io` share the page's storage and its kept
  files, so publish nothing there that you do not trust.
- **The hourly upload** raises no Keychain dialog: where it would need one,
  it stops.

## The store's copy on Drive

No backup is uploaded unless you set `backup_drive` (README, "A copy off
this computer").

- **What leaves your computer.** The newest daily backup of the store,
  whole and gzipped but not encrypted by the portal, to your own Google
  Drive. That is more than the phone copy: every post and hourly reading,
  the site's and the Associates' figures day by day, the text of every
  reply you sent from the portal, each run's outcome with the tool's own
  message (which can hold a path), and the paths of the tools. It holds no
  comment, message, commenter or follower: those are in other files, which
  are not uploaded.
- **Who can read it.** You, and what is signed in as this app to your
  account: the portal on your computer, and the phone page for the hour its
  sign-in lasts. Nothing is uploaded while the folder itself is shared with
  anyone.
- **How long.** The newest 7 copies, and 30 days in Drive's trash after.
- **A restore** takes only a whole store of a schema this version knows, and
  keeps this computer's own list of the builds that scheduled runs may call,
  its holds, and every reply tried from it. A backup from elsewhere cannot
  add a build.

## The hourly snapshot

The scheduled job calls no tool in a
way that could raise a Keychain dialog.

- **A new build of a platform's tool**, one that has not run here before
  with the profile it is now given, is first asked
  `auth key --no-dialog --json`. That reads the tool's own
  key with the keychain's dialogs turned off, so macOS refuses rather than
  asks. Only when that build read its key with grant `always`, and named
  itself by the same code signature as the binary found, does the job
  accept it and read the platform. An answer that names no build, or a
  binary with no signature, is not taken. Any other answer holds the
  platform until an interactive run. No answer in 30 seconds leaves it alone
  for that run. A tool
  that refuses the profile (missing, unknown, or too old for `--profile`) has
  read no key and is not held: the platform shows as "Profile to set", and
  the next run that is due asks again the same way.
- **A signature that could not be read** (`codesign` gave no answer in 5
  seconds) is not taken for a new build, nor accepted. Only then is the tool
  known by its file instead: device, inode, size, and modification and
  change times, all as when its signature was last read. The system sets the
  change time on every write, so a replaced or re-signed program does not
  pass. A signature that was read always decides. With neither, the tool is
  not called in that run.
- **A call that runs out of time** holds its platform the same way.
- **The alert and followers commands** are called only as they last ran
  interactively (below).

## Alerts

Nothing is sent unless you set `alert_command` (README, "Alerts").

- **What leaves your computer.** A scheduled run with news, a platform
  that stopped or reads again since the alerts last told, passes one
  message to the program you name, as its last argument: each such
  platform's name, why it stopped in the portal's own words, when it was
  last read and is read next, the name of its tool, and the command that
  clears it. No tool's own message is sent, so no error's words, path or
  profile name. A refusal of Divoom's reads beyond the posts, and their
  return, is news the same way. A health alert names each launchd job that
  turned red (when it last ran, how often it runs, and its label in the
  command that restarts it) and each stop no other alert tells, with the
  command that clears it (for Amazon's sign-in, one that names the
  `amz-assoc` profile). With `alert_blocks` on, the
  same as Block Kit cards on its standard input, through a file in the
  data directory that is removed after the call. One left by a call that
  never returned is removed by the next card's call. Where it goes from there,
  a Slack channel say, is that program's doing.
- **When.** Only from a scheduled run, and at most once per run. An
  interactive run sends nothing.
- **No dialog.** The command is called only as it last ran interactively
  with `creator-portal alert`, which has it read its key and posts
  nothing: the same binary, by path and code
  signature, and the same arguments. A call that runs out of time (30
  seconds) loses that permission.

The daily followers card follows the same rules through its own setting,
`followers_command`, allowed with `creator-portal followers --send`.
Nothing is sent unless it is set. It passes, once a day, each platform's
follower count, its change over 1 and 7 days, and when each platform was
last read. With `followers_blocks` on, the same goes as a Block Kit card
on standard input, through a file in the data directory removed after the
call.

## Replies

A reply is sent only after a preview, which runs the platform tool's own
dry run, and a confirmation of exactly that reply. The tool's `--force`
is passed for that one action and nothing else. With a profile set, a reply
goes out only when the tool, asked just before, says that profile is the
account whose posts are stored.

## Reporting

Report a vulnerability privately through GitHub's "Report a
vulnerability" on this repository.
