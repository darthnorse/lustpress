# darthnorse/lustpress fork

Branch `hls` is the deployed fork: upstream lustpress plus HLS stream links, the
web listing routes for Backroom (see README "Web routes (fork)"), upstream
retry and idle-timeout handling, and the activity log. `master` mirrors
upstream. No upstream PRs.

Upstream's `AGENTS.md` engineering rules apply to fork code too. This file is
fork-only so upstream merges never conflict on it.

## Gate

There is no local Rust toolchain; run everything in the image upstream CI uses:

```sh
docker run --rm -v "$PWD":/src -w /src -v lustpress-cargo:/usr/local/cargo/registry \
  rust:1.96-slim-bookworm sh -c 'rustup component add rustfmt clippy >/dev/null &&
  cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test --locked'
```

## Deploy

```sh
scripts/deploy.sh <tag>          # e.g. 9.1.16-hls10
```

It builds `lustpress:<tag>`, loads it on 192.168.1.52, and runs
`scripts/smoke-web.sh` on .52 against a throwaway container on port 3001 that
copies the live container's environment minus `ACTIVITY_LOG`. Only when all
five sites pass does it set the tag in `/opt/lustpress/compose.yml` (keeping
`compose.yml.bak-<old tag>`) and recreate the live container. A failed smoke
test leaves production untouched.

The smoke test must run on .52: Pornhub stream links are bound to the IP that
fetched them. It covers lists, page 2, search, field fill rates, details
(tags, uploader), related, uploader lists, and fetches the first HLS segment
with the live `USER_AGENT` and the site's Referer.

Never send test requests to the live port 3000: they land in the user's
activity log (`/opt/lustpress/logs/activity.jsonl`), which is never edited
or truncated.

Rollback: on .52, `cd /opt/lustpress && cp compose.yml.bak-<tag> compose.yml && docker compose up -d`.

## Merging upstream

Merge, don't rebase: `hls` is pushed and the fork's commits touch the same
scraper files many times, so a rebase replays every conflict.

```sh
git fetch upstream                       # upstream = github.com/sinkaroid/lustpress
git log --oneline hls..upstream/master   # what's new
git checkout hls && git merge upstream/master
```

Expected conflicts:

- `src/providers/{pornhub,redtube,youporn,xnxx,xvideos}/parse.rs`: largely
  rewritten here. Keep the fork's version and port the upstream fix by hand
  only if the smoke test shows the site broken without it.
- `src/fetch.rs`: the fork adds the pool idle timeout and one retry on
  transient errors; keep both when merging upstream fetch or proxy changes.
- Files the fork only extends (`config.rs`, `main.rs`, `state.rs`,
  `routes/mod.rs`, `util.rs`, other providers): usually clean or trivial.

Then run the gate, deploy under a new tag, and push `hls` (a plain push; the
merge keeps history).

## Kept in step elsewhere

The browser user agent (`USER_AGENT` in `/opt/lustpress/compose.yml`) must
match `Site.BROWSER_USER_AGENT` in the Backroom app, because Pornhub's CDN
checks the agent and IP of whoever plays a stream link.
