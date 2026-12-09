# Release checklist — 4.0.0-alpha.1 Community

Linux source-install alpha. Run every command from the repository root; paths in angle
brackets are operator-supplied. The contracts are in `ARCHITECTURE.md` and `THREAT_MODEL.md`,
the host and Git profile in `README.md`, the observer launch and frame rules in
`crates/metatron-mcp/README.md`, the edition boundary in `FEATURE_MATRIX.md`, and the alpha
gate definition in `ROADMAP.md`. This checklist names commands and expected results only; it
does not restate those documents.

## 1. Preconditions

```sh
cargo --version && rustc --version
python3 --version
test -x /usr/bin/git && /usr/bin/git --version
git status --porcelain
```

Expected: Cargo and Rust present (`1.99.1` was used for this alpha), Python present, Git
executable at `/usr/bin/git`, and an empty `git status --porcelain`. The declared Rust 1.89
and Python 3.9 floors are not exercised by this checklist.

## 2. Workspace gates

```sh
cargo test --workspace --locked --offline
cargo clippy --workspace --all-targets --locked --offline -- -D warnings
cargo fmt --all -- --check
git diff --check
```

Expected: every test target reports `test result: ok` with no failures (204 tests on
2026-12-10; the count grows with new tests), and the last three commands exit 0. `clippy`
writes nothing to stdout; cargo's `Checking ...` progress lines (only when it rebuilds) and
its final `Finished ...` status line go to stderr. `fmt --check` and `git diff --check`
print nothing on either stream.

## 3. Source archive and checksum

```sh
sh scripts/release.sh --output dist
cd dist && sha256sum -c SHA256SUMS && cd ..
tar -tzf dist/metatron-4.0.0-alpha.1.tar.gz | grep -x metatron-4.0.0-alpha.1/LICENSE
```

Expected: `Archive: dist/metatron-4.0.0-alpha.1.tar.gz (<bytes> bytes)` and
`Checksum: dist/SHA256SUMS`, then `metatron-4.0.0-alpha.1.tar.gz: OK`, then the exact member
`metatron-4.0.0-alpha.1/LICENSE`. A dirty worktree exits 1 and an unknown argument exits 2,
each with a plain message and no archive. The script reads the version from
`[workspace.package]` and does not build, install, sign or use the network.

## 4. Install from the archive into a temporary prefix

```sh
prefix=$(mktemp -d)
tar -xzf dist/metatron-4.0.0-alpha.1.tar.gz -C "$prefix"
cargo install --path "$prefix/metatron-4.0.0-alpha.1/crates/metatron-cli" \
  --locked --offline --root "$prefix/install"
cargo install --path "$prefix/metatron-4.0.0-alpha.1/crates/metatron-mcp" \
  --locked --offline --root "$prefix/install"
export PATH="$prefix/install/bin:$PATH"
command -v metatron metatron-mcp
```

Expected: two `Installed package ... v4.0.0-alpha.1` lines, and both `metatron` and
`metatron-mcp` resolve under `$prefix/install/bin`. `--offline` assumes the locked dependencies
are already cached; the same install without it is unproven for this alpha.

## 5. First-run workflow

Provision the detached linked worktree and the private `0700` directory as described in
`README.md`, then:

```sh
metatron validate <PLAN>
metatron init <PLAN> --source <SOURCE> --baseline <BASELINE> \
  --repo <WORKTREE> --state <PRIVATE_DIR> --run-id <ID>
metatron status --source <SOURCE> --baseline <BASELINE> \
  --repo <WORKTREE> --state <PRIVATE_DIR> --run-id <ID>
```

Expected: `validate` exits 0 and prints `{"valid":true}` on stdout; `init` prints
`{"revision":0}`; `status` prints `revision` 0, `state` `running`, `ready` holding the first
batch, and a seven-element `observerCommand`. A second `init` on the same directory prints
`{"error":{"code":"state_not_empty",...}}` and exits 1. Refusal codes are listed in
`README.md` and `CHANGELOG.md`.

## 6. Observer check

Copy the emitted `observerCommand` array and append nothing; its last argument is the object
format. Take a checksum of the checkpoint first, then drive both protocol families exactly as
`crates/metatron-mcp/README.md` describes.

Expected: with principal `observer`, `tools/list` advertises `status` only; `status` returns
the same six ledger fields as the CLI plus `publicationUncertain: false` and no
`observerCommand`; a `pause` attempt returns `isError` with code `forbidden`; the checkpoint
checksum is unchanged. A fresh process must reopen the same checkpoint and report the same
revision.

## 7. OpenCode discovery check

```sh
opencode mcp list
```

Expected: the configured `metatron-mcp` server is listed as connected, and its protocol family
(legacy, modern or auto) is reported. This check makes no model turn. Host capability evidence,
including why discovery differs from a live session, is in `docs/probes/opencode-sdk-1.19.3.md`.

## Not covered by this checklist

- Rust 1.89 and Python 3.9 floors, and non-Linux hosts.
- Unattended worker effects: no worker, host mutation or model turn is qualified.
- `cargo install` without `--offline`, and any published-registry install path.
