# Releasing the OCAP filter fork

This guide releases the library packages from
[hartsock/brush](https://github.com/hartsock/brush). The fork follows the static
`CmdExecFilter` / `SourceFilter` architecture proposed in
[upstream PR #1314](https://github.com/reubeno/brush/pull/1314), with the behavior
needed by capability-confined embedders. Fork publication, Newt integration,
and an upstream contribution are separate steps, in that order.

This is a release procedure, not a record that its checks or uploads have run.
Record the actual release commit, package checksums, test results, registry
versions, and GitHub release URLs when performing it.

## Package set

| Package | Candidate version | Rust library name | Fork dependencies |
| --- | --- | --- | --- |
| `brush-ocap-parser` | `0.5.0-rc.1` | `brush_parser` | None |
| `brush-ocap-core` | `0.6.0-rc.2` | `brush_core` | Parser |
| `brush-ocap-winnow-args-adapter` | `0.1.0-rc.1` | `brush_winnow_args_adapter` | Core |
| `brush-ocap-builtins` | `0.3.0-rc.2` | `brush_builtins` | Core, adapter, parser |
| `brush-ocap-coreutils-builtins` | `0.2.0-rc.2` | `brush_coreutils_builtins` | None |

This candidate updates core, builtins and coreutils, and adds the argument
parsing adapter, which builtins needs since upstream moved off clap. The filter
API shares parser types across packages, so each consumer must use the same
parser release.

> **Before publishing:** the parser's manifest still says `0.5.0-rc.1`. That
> version is already on crates.io, built from sources older than the upstream
> ones this branch is based on. Give the parser a new version and pin it here,
> or core will resolve to the old parser once it is published.

The manifests use these five package names and versions while preserving the
Rust library names. Dependency aliases throughout the workspace keep existing
import and feature names stable. For example, the core's parser dependency is:

```toml
brush-parser = { package = "brush-ocap-parser", version = "=0.5.0-rc.1", path = "../brush-parser" }
```

This candidate's other fork dependencies also use exact prerelease versions.
Repository metadata points to the fork, and the shared README describes the
filter API and migration from the former interceptor API. Application,
interactive, experimental, test, fuzz, and xtask packages are marked
`publish = false`; they remain workspace consumers outside this library release.

## Validate the distributable packages

Use a clean, committed release candidate with a reviewed lockfile. Run the
repository's normal `cargo xtask ci full` gate, including the new filter,
terminating-refusal, file-open, serialization, and execution-contract tests.
Record any unavailable platform or external check explicitly. Cross-platform
claims need Linux, macOS, and Windows evidence; a host-only pass is not that
evidence.

Use Rust 1.89 or later to check all the changed packages together.

```sh
cargo package --locked --registry crates-io \
  -p brush-ocap-core@0.6.0-rc.2 \
  -p brush-ocap-winnow-args-adapter@0.1.0-rc.1 \
  -p brush-ocap-builtins@0.3.0-rc.2 \
  -p brush-ocap-coreutils-builtins@0.2.0-rc.2 \
  --target-dir target/fork-release
```

Cargo verifies the extracted archives. Inspect each archive's normalized
`Cargo.toml`, README, license, and `.cargo_vcs_info.json`. Confirm the fork
package identities and prerelease dependency requirements, the intended commit,
and the absence of local source overrides. Preserve archive checksums with the
release evidence. Exercise `serde` and the carried coreutils feature set used
by Newt in addition to default-feature checks.

Packaging several interdependent crates together allows Cargo to prepare their
dependency lockfiles for the selected registry. If the installed Cargo cannot
verify the unpublished dependency set, resolve that with a compatible Cargo or
a staging registry before uploading; do not replace verification with
`--no-verify`. See the [Cargo packaging reference](https://doc.rust-lang.org/cargo/commands/cargo-package.html).

## Publish the fork

Authenticate through Cargo's credential provider or interactive `cargo login`.
Check publisher permissions for all the packages without displaying tokens. The
adapter is a new package name. Upload from the verified commit in this order,
waiting for each index entry before publishing the next.

```sh
cargo publish --locked --registry crates-io -p brush-ocap-core@0.6.0-rc.2
cargo publish --locked --registry crates-io -p brush-ocap-winnow-args-adapter@0.1.0-rc.1
cargo publish --locked --registry crates-io -p brush-ocap-builtins@0.3.0-rc.2
cargo publish --locked --registry crates-io -p brush-ocap-coreutils-builtins@0.2.0-rc.2
```

For subsequent releases, `release-plz.toml` disables processing, registry
publication, and tags by default, then enables only the five fork package
names. It targets `hartsock/brush`, uses package-prefixed tags, and marks
prereleases from their versions. GitHub releases start as drafts, following
the existing maintainer workflow; those drafts do not make a crates.io upload
private. See the [release-plz configuration reference](https://release-plz.dev/docs/config).

After manual uploads, create the corresponding
`<package>-v<version>` tags at the validated commit and GitHub prereleases in
`hartsock/brush`, with the test results and archive checksums. For release-plz
uploads, review and publish its generated drafts. Keep prereleases out of the
GitHub latest-release designation. The inherited binary distribution workflow
handles upstream `brush-shell` releases and is not this library publication
path.

## Prove Newt against the published fork

Resolve all five versions from the registry in a fresh consumer build with no
path or git patches for Brush. Update Bridle's core, builtins and coreutils
pins to the second candidates listed above. Keep the parser at
`=0.5.0-rc.1` across consumers so filter signatures share one parser type.
Verify the exact versions in the downstream manifest and lockfile.

Run the real Newt worker fixtures for native Cargo pipelines and formatting,
pre-execution permission denial with no effects, sibling filesystem denial,
complete retained output within the capture limit, explicit capture-loss
reporting above it, and scratch ownership through completion and cancellation.
Then rebuild/install Newt and rerun the Lab and Knowledge assignments using the
normal operator permissions and prompts. Record the installed source identity
and results separately from library tests.

Only after that proof, prepare the upstream contribution. Submit the reusable
filter behavior and tests against `reubeno/brush`; keep fork package names,
prerelease bookkeeping, and Newt-specific integration out of that change.
Do not claim an upstream merge or a released upstream replacement until each
has happened. Retire the fork dependency only after the upstream release
provides the required behavior and passes the same consumer tests.

Model: gpt-6.3-astra | Harness: Codex CLI | Operator: Shawn Hartsock | Time: 22:38 EST | Date: 2026-12-25
