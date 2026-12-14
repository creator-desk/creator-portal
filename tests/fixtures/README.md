# Fixtures

Invented documents in the shapes the portal reads: `pixoo community`'s own
`pixoo-community-*` documents (read until pixoo ships `social/v1`), a plan
calendar in the shape pixoo-studio's plan tool writes, and publish ledgers:
the gallery's (`ledger.json`) and the posting job's (`ledger-social.json`).
Every name, id, title and time is a dummy (`Commenter A`, ids `9000NN` and
`1000000NN`, `group1/M00/00/00/dummyN`); none was captured from an account.

`playlists/` holds an invented plan playlists file, a library file and a
flow document, with `pixoo.sh` (the account's lists and tunes) and
`flow.sh` (the plan tool) standing in for the real tools; both log their
calls beside them.

`kept/` holds copies as earlier releases wrote them, which the portal must
go on reading: add one for a new format, and never edit one.

`people/` holds two invented threads and follower lists, with `pixoo.sh`
standing in for the Pixoo tool; it logs its calls beside it.

`fake-meta/` is a stand-in `posts list` that keeps meta's rules for
`--limit`, for the tests of how many posts the portal asks a tool for.

`fake-social/` is a stand-in `social/v1` command-line tool for the inbox
tests: `cli.sh` answers `info`, `comments list` and `comments reply` from
the JSON beside it, and keeps its state (whether our reply is in the
thread, how a send ends, every call) in that directory.

`profiled/` is a stand-in for a tool that refuses every command but `info`
without `--profile <NAME>`: `cli.sh` logs each call beside it and hands it,
without the flag, to the script the test wrote for that profile
(`tool-work`, `tool-home`).

`associates-*.json` are invented `amz-assoc` documents (`associates-daily/v1`,
`associates-items/v1`, `associates-status/v1`, and an exit-3 error) for a
dummy store `examplestore-20`, with dummy products (`B00000000N`) and
notices; none was captured from an account.
