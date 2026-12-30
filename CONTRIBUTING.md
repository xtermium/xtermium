# Contributing to xtermium

Thanks for helping. Bug reports, fixes and features are all welcome. For anything large, open an
issue first so we can agree on the approach before you write it.

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md); report problems to
abuse@xtermium.com.

## Branches and pull requests

- Nobody pushes to `main`, maintainers included. Every change reaches it as a pull request from a
  `feat/<topic>` or `fix/<topic>` branch, and the branch is merged with a merge commit. Squash and
  rebase merges are off, and the merged branch is deleted.
- Start the branch from an up-to-date `main`. Outside contributors: fork, branch in your fork, and
  open the pull request against `xtermium/xtermium`'s `main`.
- One topic per pull request. Keep the diff to the change: don't reformat or reorder code you
  didn't touch.
- A change that adds, changes, removes, breaks or deprecates a feature needs its documentation in
  the wiki (https://github.com/xtermium/xtermium/wiki), this repository's GitHub wiki and the only
  one. Its pages are in the wiki's own git repository, not in this tree, so say in the pull
  request what the wiki should say (what it does, where it is, its limits, what changed); a
  maintainer updates it once the change ships. Keep the README a light overview: no new detail
  there.
- Run the checks before you open it. A plain `cargo` command needs the RDP helper built once:
  run `npm run rdp` first.

  ```sh
  sh scripts/check.sh        # on Windows from Git Bash; its top names the tools it needs
  ```

  That is the lint and every test. `sh scripts/check.sh all` adds coverage, mutants, audits, Miri, fuzzing,
  benchmarks and the built app end to end; run the stage your change touches (`security` with a new
  dependency, `fuzz` with what reads a server's bytes, `performance` with a busy path).

- Have a Mac, Linux, two Pro accounts or an xrdp host? `docs/QA.md` lists what has shipped
  but hasn't been tested on those yet.

## Commits and release notes

Each commit has a short summary line, then a body of bullets saying what changed. The pull
request's title and those bullets become the release notes (`scripts/changelog.mjs`), so write
them for a developer reading what changed.

## Versions

Leave the version alone (`Cargo.toml`, `package.json`). A merge that raises it publishes a
release (`.github/workflows/release.yml`), and maintainers do that, seldom: what is merged
reaches people first as a nightly build (`.github/workflows/nightly.yml`, the rolling `nightly`
pre-release), is used there for a while, and a release follows once it has held up.

## Conventions

`CLAUDE.md` holds the project's conventions; it's written for coding agents, but they apply to
everyone. `DESIGN.md` covers the UI. `npm test` enforces some of them, such as the spacing scale
and the locale files.

## What never goes into a commit

Nothing personal and nothing secret, in any xtermium repository, public or private:

- a path with your user name or machine in it (`C:\Users\<you>\…`, `/home/<you>/…`, a hostname): a
  tool that writes hooks or snapshots for one machine (`.codex/`, `.claude/settings.local.json`,
  `.impeccable/critique/`) is ignored, and an example path uses the demo user `sotiris` or `~`;
- API tokens, passwords, the recovery key, session or sync tokens, cookies;
- SSH keys, certificates with their private keys, keystores;
- confidential files: customer data, logs with other people's data, anything under NDA.

`npm test` fails on a tracked file that carries a home folder with a user name, a private key, a
certificate or a known token format (`scripts/private.test.mjs`). If something got through, take
it out and **rotate the secret**: history keeps every commit, and a force push can't be relied on
to reach every clone.

## Security problems

Don't open a public issue. Report them privately: **Security › Report a vulnerability** on the
repository, or by email to abuse@xtermium.com. [SECURITY.md](.github/SECURITY.md) says what to include and what is in scope.

## Licence

Your contribution is licensed under the project's licence, the Apache License 2.0 (`LICENSE`).
"xtermium" and its logo are trademarks of the author; forks must use another name.
