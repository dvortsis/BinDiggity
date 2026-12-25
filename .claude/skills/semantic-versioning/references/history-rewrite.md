# Auditing and rewriting commit history

Read this reference before proposing or performing retroactive commit-message changes. Rewording a commit changes its SHA and every descendant SHA. **Always require explicit user approval before running any history rewrite or force-push.**

## Prefer an audit first

Export history and inspect each actual diff before proposing messages:

```bash
git log --reverse --format='%H|%ad|%an|%s' --date=short
git show --stat --summary <sha>
git show <sha>
```

Build a reviewed table with: old SHA, original subject, actual change, proposed Conventional Commit message, breaking-change status, and notes. Never infer `feat`, `fix`, or `chore` from a vague subject alone (`update` becoming `chore: update` is cosmetic noise and produces unreliable release notes).

## When NOT to rewrite

Do **not** rewrite history when existing SHAs are referenced by:

- public or distributed releases and Git tags;
- deployments, digests, SLSA attestations, or rollback records;
- signed commits or tags;
- external links, CVEs, issue/PR cross-references, or downstream forks;
- active collaborator branches or open pull requests;
- audit or compliance records.

**Squash-merge tip:** On repositories that squash-merge PRs, messy commits inside an unmerged feature branch never land on `main`. Do not rewrite feature branch history solely for Conventional Commits — enforce PR titles instead.

For mature or shared branches, declare a policy cutoff commit/date and enforce Conventional Commits going forward.

## Safety gate before a justified rewrite

1. Require explicit user approval, a clean working tree (`git status --porcelain` is empty), and a paused release/deployment pipeline.
2. Fetch all remote state and record the exact target repository, branch name, and current remote SHA (`OLD_SHA=$(git rev-parse origin/<branch>)`).
3. Create an **external recovery backup** outside the working clone (critical before `git filter-repo`, which rewrites ALL refs including in-repo backup branches/tags):
   ```bash
   git bundle create ../<repo>-backup-<date>.bundle --all
   # or: git clone --mirror <repo-url> ../<repo>-backup-<date>.git
   ```
4. Store the old-SHA-to-new-SHA map outside the rewritten branch.
5. Notify collaborators and agree on a cutover window.

## Path A: Interactive rebase (small ranges)

- **Small linear range:** `git rebase -i HEAD~<count>` — change `pick` to `reword` only for commits whose messages need updating.
- **Entire history without merges:** `git rebase -i --root`.
- **History with merges (preserve topology):** `git rebase -i --rebase-merges --root`.
- Create an in-repo backup branch first (`git branch backup/pre-conventional-commits-<date>`) — required for the diff check below.
- Abort with `git rebase --abort` if conflicts or scope become uncertain.
- Compare the rewritten tree (`git diff backup/pre-conventional-commits-<date> HEAD`), verify topology and tests, fetch again, and push (**if rulesets block force-pushes, obtain an approved temporary bypass and restore the rule immediately after**):
  ```bash
  git push --force-with-lease --force-if-includes origin <branch>
  ```

## Path B: `git filter-repo` (large programmatic rewrites)

Use [`git filter-repo`](https://github.com/newren/git-filter-repo) (for example `--message-callback`). Do **not** use deprecated `git filter-branch`.

Because `git filter-repo` **rewrites all refs (including backup branches/tags), removes `origin`, expires reflogs, and prunes old objects**:

1. Create the external backup bundle/mirror (Step 3 above) **first** and record `OLD_SHA`.
2. Run `git filter-repo` inside a **fresh separate clone** of the repo, never your primary working checkout.
3. Verify zero unintended code changes against the external bundle/mirror (`git fetch ../<repo>-backup-<date>.bundle 'refs/heads/<branch>:refs/remotes/backup/<branch>' && git diff backup/<branch> HEAD`).
4. Re-run the test suite and audit tags separately.
5. Re-add the remote (`git remote add origin <repo-url>`), coordinate a temporary bypass if branch rulesets block force-pushes (restore the rule immediately after), then push the exact target branch using an explicit expected lease SHA (since `--force-if-includes` needs a remote-tracking ref that `filter-repo` removed):
   ```bash
   git push --force-with-lease=<branch>:<OLD_SHA> origin <branch>
   ```

## Post-rewrite rules (both paths)

- Never use blind `--force` and never force-push all tags (`--tags --force`). Recreate or move only explicitly approved tags.
- Rewriting invalidates commit signatures and existing attestations tied to old SHAs.
- Give collaborators exact recovery commands (`git fetch` + `git rebase --onto` or fresh re-clone) and state how long external backups will be retained.
