# Decision Inbox

A local desktop app that lists only what is waiting on you: asks in Slack, mail
that needs an answer, and pull requests waiting for your review. Everything
else is filtered out, and the filtered rows stay visible in their own view so
the filter can be audited.

Rust + Tauri v2. The UI is assembled from shadcn/ui (Radix), cmdk, TanStack
Query, react-hotkeys-hook, sonner and date-fns. State lives in a SQLite file on
this machine. The app only reads from its sources; it never sends or replies.

## Run

```bash
pnpm install
pnpm tauri dev      # development
pnpm tauri build    # src-tauri/target/release/bundle/macos/Decision Inbox.app
cd src-tauri && cargo test
```

## Sources

| Source | How it is read | Needs |
|--------|----------------|-------|
| Gmail  | `gog gmail search` and `gog gmail thread get`, last 4 days of the inbox | `gog` signed in |
| GitHub | `gh search prs --review-requested=@me --state=open` | `gh` signed in |
| Slack  | a snapshot file, `slack-snapshot.json`, in the data folder | someone to write it |

`gog` and `gh` are resolved to absolute paths through your login shell, so the
bundled app works when launched from Finder.

Slack has no credential on this machine, so the app does not call Slack. It
imports a snapshot on every refresh. The sidebar shows the snapshot's age.

## Data folder

`~/Library/Application Support/io.github.prajnak.decision-inbox/`

- `inbox.sqlite3`: items and their state.
- `slack-snapshot.json`: the Slack import (format below).
- `rules.toml`: optional. Copy `src-tauri/rules.default.toml` here to change
  the filter. Rules run top to bottom; the first match decides. Rules that
  name your workplace's own systems (internal report senders, ticket queues,
  vendor feeds) go here, so the repo stays generic.

## Rule placeholders

`{my_domain}` in any pattern is replaced with the domains of the accounts
you are signed in with in `gog`. The default "Colleague mail" rule uses it
(`from = '@{my_domain}>?$'`), so mail from your own organisation is kept
without naming it anywhere in the code. With no signed-in account it matches
nothing.

## Snapshot format

```json
{
  "source": "slack",
  "generated_at": "2026-12-15T15:20:00+05:30",
  "items": [
    {
      "id": "slack:<channel id>:<message ts>",
      "kind": "decision",
      "who": "Sender name",
      "title": "The ask in one line",
      "detail": "Context needed to answer without opening Slack",
      "suggestion": "Optional recommended answer",
      "due": "2026-12-17",
      "url": "https://<workspace>.slack.com/archives/<channel>/p<ts>",
      "ts": 1797321089,
      "sensitive": false
    }
  ]
}
```

`kind` is one of `reply`, `decision`, `review`, `approval`, `task`, `mention`. A snapshot
is the full list for its source: an open item missing from the next snapshot is
closed. Include a thread only when the last person to speak in it is not you.

## What is stored

- Every string is redacted on the way in: URL share keys and token parameters,
  known token prefixes, and long mixed-case runs are replaced with `[redacted]`.
- `sensitive: true` (set by the "People matter" rule for mail) only labels the
  row. Its excerpt is stored like any other mail, in this local file only.
- Filtered mail keeps its subject and the reason it was filtered, never a body.

## State rules

- Done survives a refresh, and reopens when the thread gets new activity.
- Dismissed never comes back.
- Snoozed returns at its wake time.
- An item moved out of Filtered by hand stays in the inbox.
- An open item its source stops listing (PR reviewed, mail archived) is closed.

## Keys

`J`/`K` move, `O` or Enter open in the source, `E` done, `S` snooze,
`X` dismiss, `U` move to inbox, `R` refresh, `1`-`4` views, `Cmd+K` commands.
