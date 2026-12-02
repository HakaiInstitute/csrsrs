---
name: publish
description: Cut a csrsrs release (or alpha/beta/rc prerelease) to PyPI and crates.io by pushing a version tag, then point the ras-trx conda-forge recipe at it.
disable-model-invocation: true
---

# Publish a release

A release is a pushed git tag. The tag alone drives everything: two workflows fire on it, each rewrites
`Cargo.toml` to the tag's version (`scripts/set-version.sh`) and publishes through OIDC trusted
publishing. No version-bump commit and no tokens are involved.

| Workflow                              | Environment | Publishes                         |
|---------------------------------------|-------------|-----------------------------------|
| `.github/workflows/pypi-publish.yml`  | `pypi`      | `csrsrs` wheels + sdist to PyPI   |
| `.github/workflows/crates-publish.yml`| `crates-io` | `csrsrs`, then `csrsrs-cli`       |

`ras-trx` is not in either: it goes to conda-forge from `packaging/conda-forge/recipe.yaml`, which
step 6 points at the new tag.

A published version is permanent on both registries: it can never be re-uploaded, even after a yank.
Treat the tag push as a one-way door.

## Steps

1. **Pick the version.** Find the latest tag (`git tag --sort=-v:refname | head`) and ask the user for
   the next version if they haven't given one. The tag is `v` + a version in exactly one of these
   forms (`scripts/set-version.sh` holds the rules and the PyPI spelling of each):
   - `vX.Y.Z` release
   - `vX.Y.Z-alpha.N`, `vX.Y.Z-beta.N`, `vX.Y.Z-rc.N` prerelease. The dot before `N` is required:
     `v0.2.0-rc1` matches no workflow trigger, so pushing it publishes nothing and reports nothing.

   Done when: the tag is well-formed, sorts above every existing tag, and is absent locally and on
   `origin` (`git ls-remote --tags origin`).

2. **Check `main` is releasable.** `git fetch origin`, then confirm on `origin/main`'s head commit:
   the `tests` and `zizmor` runs are green (`gh run list --branch main --limit 5`), and any PR the
   user expects in the release is merged.

   Done when: every check on `origin/main` HEAD has passed.

3. **Confirm with the user.** State the exact tag, the commit (short SHA + subject), and what lands
   where (e.g. `v0.2.0-rc.1` → PyPI `0.2.0rc1`, crates.io `0.2.0-rc.1`). Proceed only on an explicit
   yes.

4. **Tag and push.** Always tag `origin/main`, never a local or feature branch:
   ```bash
   git tag -a vX.Y.Z -m "vX.Y.Z" origin/main
   git push origin vX.Y.Z
   ```

5. **Watch both runs to completion.** `gh run list --branch vX.Y.Z` shows a `Publish` and a
   `Publish crates` run (they can take a minute to appear). Follow each with
   `gh run watch <id> --exit-status`. The wheel builds take several minutes.

   Done when: both runs succeeded and the version is live on both registries:
   `https://pypi.org/pypi/csrsrs/<pep440-version>/json` and
   `https://crates.io/api/v1/crates/csrsrs-cli/<version>` return 200 (crates.io wants a
   `User-Agent` header). Report both URLs to the user.

6. **Point the conda-forge recipe at the new tag.** `packaging/conda-forge/recipe.yaml` builds
   `ras-trx` from the tag's GitHub tarball, so its `tag` and `sha256` must follow each release.
   On a branch from `origin/main`:
   ```bash
   git switch -c release/conda-vX.Y.Z origin/main
   scripts/update-conda-recipe.sh vX.Y.Z
   git commit -am "conda recipe: vX.Y.Z"
   ```
   Then push and open a PR. The recipe stamps the version into `Cargo.toml` at build time (as the
   release workflows do), so nothing else needs editing.

   Done when: the PR is open, and its diff changes only `tag` and `sha256` in the recipe. Once the
   `conda-forge/ras-trx-feedstock` exists, also tell the user to expect (and merge) the
   conda-forge bot's update PR there for `vX.Y.Z` releases. The bot skips prereleases.

## When a run fails

Read the failed job's log (`gh run view <id> --log-failed`) and match it:

- **Nothing was uploaded** (a wheel/sdist build failed, so the PyPI publish job never started; or the
  crates job failed before `Uploading`): fix on `main` through a PR. The tag now points at broken
  source, so cut the next version (e.g. `-rc.2`) instead of moving the tag.
- **Partly uploaded** (crates.io has `csrsrs` but not `csrsrs-cli`): a rerun fails on the existing
  `csrsrs`. Ask the user which way to go: cut the next version, or have them publish the missing
  crate by hand (needs a crates.io API token) from the tagged commit after
  `scripts/set-version.sh <version>`, with `cargo publish -p csrsrs-cli --allow-dirty`.
- **Flaky infrastructure** (runner, network, registry 5xx): `gh run rerun <id> --failed`.
- **Trusted publishing rejected** (`invalid-publisher` on PyPI; "no Trusted Publishing config" or an
  environment mismatch on crates.io): the registry's publisher config must name owner
  `HakaiInstitute`, repo `csrsrs`, the workflow file above, and its environment. The user fixes this
  on the registry website; then rerun the failed jobs.
- **`set-version.sh` rejected the tag**: the tag is malformed. Delete it
  (`git push origin :refs/tags/<tag>` and `git tag -d <tag>`) and go back to step 1. This is the one
  case where deleting a tag is safe, because nothing was published.
