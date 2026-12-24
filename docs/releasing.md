# Releasing

A new version is published to crates.io by the `Publish` workflow
(`.github/workflows/publish.yml`). **It starts only when a person publishes a release in GitHub.** A push,
a merge, a tag created by other means, a draft and a pre-release do not start it.

## One-time setup

1. **crates.io: add the trusted publisher.** The first version of a crate has to be published by hand
   (`cargo publish` with an API token); that has been done for 0.1.0. Then open the crate on crates.io →
   *Settings* → *Trusted Publishing* → add a GitHub publisher with:
   * repository owner: `vlad-public-code`
   * repository name: `org.json-kula.jsonata2rust`
   * workflow filename: `publish.yml`
   * environment: `crates-io`

   The entered values must match the running workflow exactly, or crates.io refuses the token exchange.
2. **GitHub: create the environment.** *Settings* → *Environments* → *New environment*, named `crates-io`
   (the name used by the `publish` job). Adding yourself as a *required reviewer* makes every publish wait
   for your approval in the Actions tab; this is recommended, because a published version cannot be
   changed or deleted afterwards.
3. Revoke the API token that was used for the manual 0.1.0 publish (crates.io → *Account Settings* →
   *API Tokens*). The workflow does not use a stored token: it asks GitHub for a short-lived one, which
   is revoked when the job ends.

## Releasing a version

1. Change `version` in `Cargo.toml` (semantic versioning; before 1.0 a minor bump may change the API) and
   add a `## [X.Y.Z] - YYYY-MM-DD` section to `CHANGELOG.md`.
2. Merge that change into `main` and wait for the `CI` workflow to pass. The release workflow refuses a
   commit without a successful `CI` run.
3. In GitHub: *Releases* → *Draft a new release* → *Choose a tag* → type `vX.Y.Z` and *Create new tag on
   publish*, with *Target* set to `main` → title `X.Y.Z` → paste the CHANGELOG section as the notes →
   *Publish release*. Leave *Set as a pre-release* unticked (a pre-release is not published to crates.io).
4. Open the *Actions* tab → `Publish`. The `verify` job checks that
   * the tag is exactly `v` + the version in `Cargo.toml`,
   * `CHANGELOG.md` has a section for that version,
   * the tagged commit is on `main` and has a successful `CI` run,
   * `cargo publish --dry-run` succeeds.

   Then the `publish` job runs `cargo publish`. If the `crates-io` environment has reviewers, approve it
   here.
5. Check https://crates.io/crates/jsonata2rust and, a few minutes later, the documentation build at
   https://docs.rs/jsonata2rust.

## If something fails

* **`verify` fails:** nothing was published. Delete the release and its tag in GitHub (*Releases* →
  the release → *Delete*, then *Tags* → delete the tag), fix the cause on `main` and release again.
* **`cargo publish` fails:** read the job log. A version number that crates.io has already accepted can
  never be published again, even if the upload was only partly seen; check the crate page first.
* **A version turns out to be broken after publishing:** `cargo yank --version X.Y.Z` stops new projects
  from picking it (existing lock files still work), then release `X.Y.(Z+1)`.

## Local check before releasing

```
cargo publish --dry-run
```

packages the crate and builds the packaged copy without uploading anything. The `verify` job runs the
same command.
