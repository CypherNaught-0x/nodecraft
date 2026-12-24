# Releasing

Releases are GitHub releases built by [`.github/workflows/release.yml`](../.github/workflows/release.yml).
It follows the layout of the shared Craft release workflow
(`storytold/craft-common-actions`) but is our own, so that **missing signing secrets don't block a
release**: it runs this repository's `packaging/` scripts on every platform and drafts a release
`NodeCraft vX.Y.Z` with all artifacts, `SHA256SUMS.txt`, and `packaging/release-notes.md` (how to
open unsigned builds) above the generated changelog.

## Cutting a release

1. `cargo xtask version set X.Y.Z` (or `X.Y.Z-rc.N` for a pre-release), commit, merge to `main`.
2. Merge `main` into the `release` branch and push. The workflow builds a **draft** release.
3. Check the draft's artifacts, then publish it (publishing creates the tag `vX.Y.Z`).

Only the `release` branch drafts a release, and only when the version, update key, macOS, Windows,
Linux and Flatpak jobs all succeeded. The web build is a preview: if it fails, the draft is made
without it and says so in the run's summary. After a temporary failure, such as a download that
broke off, re-run the failed jobs. A re-run builds the same commit again, so a fix (or a smaller
build) has to be pushed to `release`, which builds everything again and updates the draft. Or publish
without it.

Before anything is uploaded, the workflow starts what it can and checks that it reports the version
being released: the app and the CLI on macOS and from the Windows x64 portable folder, the .deb and
the AppImage on a clean Ubuntu 22.04 with nothing but the package's own dependencies, and the CLI
inside the Flatpak. **It never starts the Windows ARM64 build, and never installs the .rpm or an
MSI**, so try those by hand before you publish.

A test build without signing: Actions › Release › Run workflow, on any branch other than
`release`, optionally with a version override. Its artifacts stay on the run; it never creates or
changes a draft, and it uses the `release-test` environment, which holds no secrets (GitHub creates
it on first use).

## Owner checklist

Repository settings only the owner can change. Until the first three are done, releases still
build: the app tells people about a new version and links its notes, and can't install it.

1. **Restrict the `release` environment to the `release` branch** (Settings › Environments ›
   release › Deployment branches and tags) before storing any secret in it. Without that rule,
   anyone who can push a branch can read the secrets from a changed workflow.
2. **Create the update key**: `cargo xtask update-key <file outside the repository>`. Commit the
   public key it adds to `packaging/update-key.pub`, and in the same change take the "can't install
   updates yet" note out of [`install.md`](install.md#updates).
3. **Store the private key**:
   `gh secret set NODECRAFT_UPDATE_SIGNING_KEY --env release < <file>`, keep a copy somewhere safe
   offline, and delete the file. If the key is lost, people have to install a version with a new one
   by hand. Do steps 2 and 3 before the same release: with only one half the release stops in the
   *Update signing key* job, which says what is missing. Copies released before the key stay
   without in-app updates.
4. **Turn on Dependabot alerts** (Settings › Code security) so that an advisory also reaches you as
   an alert. The *Dependencies* workflow checks every day regardless.
5. **Certificates** (#100): the Apple and Windows secrets below.
6. **Sign the template index**: [the steps below](#signing-the-template-index).

## Signing

Signing is optional. Each secret below, set in the repository's `release` environment, switches
on its step; without them the scripts print a warning and the release still builds:

- macOS (Developer ID signing + notarization): `APPLE_CERTIFICATE` (base64 .p12),
  `APPLE_CERTIFICATE_PASSWORD`, `KEYCHAIN_PASSWORD`, `APPLE_ID`, `APPLE_PASSWORD` (app-specific),
  `APPLE_TEAM_ID`. Without them the app is ad-hoc signed and not notarized.
- Windows (Authenticode): `WINDOWS_CERTIFICATE` + `WINDOWS_CERTIFICATE_PASSWORD`, or the Azure
  Trusted Signing set (`AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET`,
  `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT`, `AZURE_CERT_PROFILE`). Without them the MSI
  and executables are unsigned.

- Update feed (#540): `NODECRAFT_UPDATE_SIGNING_KEY`, the Ed25519 key `cargo xtask update-feed`
  signs `nodecraft-update.json` with; the [owner checklist](#owner-checklist) creates it. Without
  either half the release has no feed and the app only links its release notes. The *Update signing
  key* job stops a release that has only one half, or two that don't belong together (`cargo xtask
  update-key --check` runs the same check). To rotate, add the new key, ship a release carrying both
  public keys, then switch the secret; drop the old public key only once nobody runs a version that
  lacks the new one.

### Signing the template index

The app can require the templates repository's `index.json` to be signed
([decision](decisions/2026-12-22-signed-template-index.md)). No key exists yet, so it doesn't. To turn
it on, in this order:

1. `cargo xtask template-key <file outside the repository>`. It writes the private key to that file
   and adds the public key to `packaging/template-index-key.pub`. Don't commit that yet.
2. In the templates repository, store the key
   (`gh secret set NODECRAFT_TEMPLATES_SIGNING_KEY --repo CypherNaught-0x/nodecraft-templates < <file>`),
   keep a copy somewhere safe offline, and delete the file.
3. In that repository's publishing workflow, sign the index whenever it changes and commit
   `index.json.sig` beside it. The workflow already checks out a pinned NodeCraft commit for its
   validator; move the pin to one that has `template-sign`, and build before the key is in the
   environment:

   ```sh
   cargo build -p xtask --locked --release
   NODECRAFT_TEMPLATES_SIGNING_KEY="$KEY" target/release/xtask template-sign <templates checkout>/index.json
   ```

   Between a new index and its signature, apps keep the templates they have.
4. Once `index.json.sig` is published, commit the public key here. The next release asks for the
   signature.

Every later change to `index.json` has to be signed, or updates are refused by apps with the key. To
rotate, add the new public key, ship a release carrying both, then switch the secret.

Unsigned builds show a first-launch warning; [`install.md`](install.md) explains how users get past
it, and every release's notes link there. When signing lands (#100), drop the warning from
`packaging/release-notes.md` and `install.md`.

## Packaging checks

The *Packaging lint* workflow runs on every change to `packaging/`: shellcheck, the scripts' own
tests, and a comparison of the two Flatpak manifests. The nightly workflow builds the web package,
so its size (below) shows up before a release needs it, and starts it in headless Chrome
([`cargo xtask web-boot`](development.md#starting-the-packaged-browser-app)). The release does the
same before it uploads the zip.

No file of the web package may exceed 25 MiB, the per-file cap of common static hosts
(`packaging/web/package.sh`, which warns from 90%). The `.wasm` is the one that comes near it, so it
also has a size budget below the cap, `WASM_BUDGET_BYTES` in the same script: 25,000,000 bytes, where
the cap is 26,214,400. Over it, packaging warns and the nightly workflow fails, which asks for one of
two things: find what grew and shrink it, or raise the budget in a commit that says what the room went
to. Neither stops a release. What keeps the module down, and what to try next, is in the decision records
([first](decisions/2026-12-22-web-build-size.md), [second](decisions/2026-12-23-smaller-browser-build.md)).

## Artifacts

| Platform | Built by | Files |
|---|---|---|
| macOS Apple Silicon (arm64 only) | `packaging/macos/package.sh --arch arm64` | `nodecraft-<v>-macos-arm64.dmg`, `nodecraft-cli-<v>-macos-arm64.zip`, `nodecraft-<v>-macos-arm64.app.zip` (the update payload) |
| Windows x64, arm64 | `packaging/windows/package.ps1 -Arch <arch>` | `.msi`, `-portable.zip` (both binaries) |
| Linux x86_64, aarch64 | `packaging/linux/package.sh` | `.AppImage` (+ `.zsync`), `.deb`, `.rpm`, `.tar.gz` |
| Linux Flatpak | `packaging/linux/flatpak-bundle.sh` (repackages the tarball) | `.flatpak` |
| Web (preview) | `packaging/web/package.sh` | `nodecraft-web-<v>.zip` (a static site) |
| Update feed | `cargo xtask update-feed artifacts <v>` in the release job | `nodecraft-update.json` + `.sig`: the `.app.zip`, AppImages and MSIs, signed |

Not targets: Intel macOS (x86_64, dropped with the universal build: [decision](decisions/2026-12-18-macos-apple-silicon-only.md)), Windows x86, Linux riscv64 and FreeBSD (the shared Craft workflow builds those for other apps).

## Local packaging

```sh
packaging/macos/package.sh --arch arm64       # ad-hoc signed DMG, CLI zip and .app.zip in dist/release/
packaging/linux/package.sh --formats tar      # on Linux; deb/rpm need nfpm
pwsh packaging/windows/package.ps1 -Arch x64  # on Windows; needs WiX v5
packaging/web/package.sh                      # static site zip; needs trunk, wasm-bindgen-cli
packaging/web/package.sh --serve              # dev build, rebuilt on change, http://127.0.0.1:8080
packaging/icons.sh                            # after editing assets/app-icon/nodecraft.svg
```

The scripts read the version from `Cargo.toml` and stamp `NODECRAFT_BUILD_SHA` and
`NODECRAFT_BUILD_DATE` into the binaries (`packaging/env.sh`).
