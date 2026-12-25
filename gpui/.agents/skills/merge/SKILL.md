---
name: merge
description: >-
  Land a GPUI change on main: rebase onto the latest upstream main, verify
  locally, open or update the pull request, and watch CI until it passes,
  fixing failures the change caused. Invoke only when the user has explicitly asked to merge or land the
  change (Merge Change, /merge, or equivalent wording), not for review,
  preparation, getting checks to pass, or installing this skill.
disable-model-invocation: true
metadata:
  delta-action: land
---

# Merge a change into GPUI

Invoking this skill is the user's request to merge. Carry it through without
asking for permission again. Stop and report instead of guessing whenever a
step below says to stop.

The upstream repository is `zed-industries/gpui`. Changes reach `main` only
through a pull request that a maintainer adds to GitHub's merge queue. This
skill gets the pull request ready and its CI green; it never queues or merges
the PR itself. The user may be a maintainer
working in the upstream repository or an outside contributor working from a
fork. Pass `--repo zed-industries/gpui` to every `gh` command that acts on the
pull request or the repository, because `gh` may otherwise default to a fork.

## 1. Check the tools

Require `git`, `cargo` and an authenticated `gh`:

```sh
git --version && cargo --version && gh auth status
```

Stop if any of them fails. `bash` (for `./script/check-todos`) and `npx` (for
prettier) are optional. If either is missing, note the checks you skipped and
rely on CI for them.

## 2. Find the remotes and the user's role

Remote names vary, so discover them instead of assuming `origin`:

- **Upstream remote:** run `git remote -v` and pick the remote whose URL points
  at `zed-industries/gpui` on GitHub, over HTTPS or SSH. If none does, add one
  named `upstream` with `git remote add upstream https://github.com/zed-industries/gpui`
  (pick another name if `upstream` is taken).
- **Role:** `gh api repos/zed-industries/gpui --jq .permissions` shows whether
  the user can push (`push`) and is a maintainer (`maintain` or `admin`).
- **Push remote:** if the current branch already tracks a remote branch
  (`git rev-parse --abbrev-ref --symbolic-full-name @{push}`), push to that
  remote. Otherwise, a user with push access pushes to the upstream remote. A
  user without it pushes to the remote whose URL points at their own fork of
  `zed-industries/gpui` (check with `gh repo view <owner>/<repo> --json isFork,parent`).
  If they have no fork remote, stop and ask whether to fork the repository
  with `gh repo fork --remote`; forking creates a repository on their account.

Below, `<upstream>` and `<push-remote>` stand for the names you found.

## 3. Preflight

1. Run `git fetch <upstream>`, and also `git fetch <push-remote>` if it's
   different.
2. Find the change: `git log --oneline <upstream>/main..HEAD` plus any
   uncommitted work in `git status`.
3. Commit uncommitted work that belongs to the change. Stop if the worktree
   holds unrelated work you can't separate safely.
4. Stop if the change is empty or already on `<upstream>/main`.
5. A PR should be about one thing (`CONTRIBUTING.md`). Stop if the change
   mixes unrelated features or refactoring, and suggest how to split it.
6. If applications using GPUI could notice the change (see the top of
   `RELEASE_NOTES.md`), make sure it adds an entry under **Unreleased**. Write
   one from the diff if it's missing and commit it with the change. Once the PR
   is open, link it from the entry and push that too.

## 4. Branch and rebase

- On `main` or a detached HEAD, create a topic branch with a short descriptive
  name. Otherwise use the current branch.
- Run `git rebase <upstream>/main` non-interactively.
- On conflicts, resolve them when the intended result is clear from both
  sides, keeping unrelated upstream work intact, then `git rebase --continue`.
  When the intent is ambiguous, run `git rebase --abort` and report the
  conflicting files and why you stopped.

## 5. Verify locally

Scale the checks to what the change touches. These mirror
`.github/workflows/run_tests.yml` and `native.yml`.

- Always: `cargo fmt --all -- --check`, and `./script/check-todos` if `bash` is
  available.
- Rust changes, on the affected crates (`-p <crate>`):
  - `cargo clippy --locked --release --all-targets --all-features -- --deny warnings`
  - `cargo nextest run --locked` if nextest is installed, otherwise
    `cargo test --locked`.
  - Follow `AGENTS.md`: build or test on the affected platform target, and
    check `x11` and `wayland` independently when touching Linux feature gates,
    e.g. `cargo check --locked -p gpui_platform --no-default-features --features x11`.
    If you can't build for the affected target here, record it as a testing
    gap.
- Docs changes (`docs/`): `npx --yes prettier@3.5.0 --check src/` from `docs/`
  if `npx` is available.
- Web gallery changes (`crates/gpui_platform_web/examples/hello_web`): test from that
  directory; it has its own workspace and toolchain.

Never skip, silence or work around a failing check. Fix failures your change
caused and commit the fix. Stop if you can't fix one, and report failures your
change didn't cause with evidence.

## 6. Write the pull request

Follow `CONTRIBUTING.md` and `.github/pull_request_template.md`.

- **Title:** follow "Pull request titles" in `CONTRIBUTING.md`: prefix with the
  crate or directory the change centers on (`ci:` for `.github/`), or no prefix
  for cross-cutting changes, then an imperative, sentence-case description with
  no trailing period and identifiers in backticks, e.g.
  `gpui_platform_windows: Apply mouse wheel setting changes without restarting`.
- **Summary:** what problem the change solves, how, and why it matters. Write
  it from the diff and the user's request. If the PR already has a summary,
  keep it and update it only where the change has moved on. Add `Closes #N` for
  each resolved issue. Public API changes must link the prior discussion.
- **Testing:** list the checks you actually ran, the platforms and display
  backends they ran on, and any gaps. Visual changes need screenshots or a
  video; stop and ask the user for them if none were provided.
- **Self-review:** tick a box only after the user has confirmed it. Leave it
  unticked otherwise.
- If the user isn't a GPUI maintainer, confirm the CLA is signed and that
  feature or public API work has maintainer agreement in an issue or
  discussion. Stop if either is missing.

## 7. Push and open the PR

- Push the branch to `<push-remote>`. After a rebase, use
  `git push --force-with-lease` on this branch only. Never force-push `main`
  or someone else's branch.
- Find an existing PR with
  `gh pr list --repo zed-industries/gpui --head <branch> --state open`. If one
  exists, update its title or body with `gh pr edit` only where you changed
  something.
- Otherwise open one with
  `gh pr create --repo zed-industries/gpui --base main --head <head> --body-file <file>`,
  where `<head>` is `<branch>` when pushing to upstream and
  `<fork-owner>:<branch>` when pushing to a fork.

## 8. Watch CI

The required check is `tests_pass`, the aggregate job in
`.github/workflows/run_tests.yml`. If the repository's rulesets now name other
required checks, watch those too.

- Watch all checks on the PR's current head commit with
  `gh pr checks <number> --repo zed-industries/gpui --watch`, then read the
  required ones with `--required` once the watch ends. Right after a push,
  `tests_pass` doesn't exist yet because it runs last, so `--required --watch`
  exits at once with "no required checks reported". Treat that as pending,
  not as success.
- Only a successful run on the current head counts. Pending, missing, skipped,
  cancelled or unverifiable checks never count as success.
- CI on a first-time contributor's PR may wait for a maintainer to approve the
  workflow run. Report that as pending, not as a failure.
- If a check fails, read the failing job's log
  (`gh run view <run-id> --repo zed-industries/gpui --log-failed`). If your
  change caused the failure, fix it, verify locally, push, and watch again. If
  it didn't, or you can't fix it, stop and report the failing run's URL.

## 9. Report

Report the PR URL, the state of its required checks on the current head, the
checks you ran locally, and any testing gaps. Say that the PR is ready for a
maintainer to add to the merge queue. Don't add it to the queue or merge it
yourself, and leave the pushed branch in place.
