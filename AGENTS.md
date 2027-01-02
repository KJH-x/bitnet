# BitNet implementation

## Product direction and change records

- Optimize for current user tasks and the most practical design. Do not maintain legacy interaction patterns, command aliases, mixed-version operation or data migration solely for backward compatibility. Protect existing files and credentials from unintended changes.
- Document every change in the affected guides and docs/dev/STATUS.md. Record the decision, behavior, user impact and verification status. Flag breaking changes for release notes.
- The next public release after v0.3.7, including a pre-release, must explicitly state this compatibility policy. Check the Chinese text and actual upgrade steps in [发布兼容性说明](docs/dev/RELEASE.md#兼容性说明) before tagging and on the published page.

## GitHub Release and Pre-release

- Before pushing a release tag, dispatching or rerunning a publish workflow, or approving publication, follow [GitHub 发布页验收](docs/dev/RELEASE.md#github-发布页验收). Check the workflow at the target commit. Stop before triggering publication if it uploads internal records or uses generated notes in place of the reviewed Chinese description.
- Read the previous public release and compare the full tag range. Lead with a linked OS/architecture download matrix, then a user-facing comparison table covering all major changes, upgrade guidance, known limitations and verification instructions.
- Publish only the approved packages and `SHA256SUMS` plus `SHA256SUMS.minisig2`. The seven Full targets yield 38 packages and 40 uploaded assets. Keep build metadata, evidence, SBOMs, logs and intermediate files in CI or local archives. Sign the exact public package list. Verify the draft and the live page independently, including names, digests, download links, notes and release channel.

## Development

The accepted design is in docs/dev/ARCHITECTURE.md (index: docs/README.md). Keep daemon, GUI, CLI and maintenance dependencies isolated. GUI and CLI use the same Command/Reply model; never add independent authentication loops to either frontend.

- Never run real campus login/logout or alter host networking during development. Use loopback fixtures and explicit simulation.
- Never log passwords, challenge tokens, protocol info, full authentication URLs, decrypted credential stores, or request bodies. Secret Debug must remain redacted.
- Authentication status, network environment and internet health are independent. A failed probe is never permission to log out.
- Service endpoints, trust roots and executable paths are administrative configuration. Public management cannot return saved passwords.
- System service installation/startup is tested only in disposable environments; do not register production services on the user's host for routine tests.
- Do not put files outside this project. Build products, test state and downloaded tools belong under ignored target/, build/, dist/ or .local/.
- Do not mark untested platform support, installers, signing, live campus behavior, or soak tests as verified. Record evidence and gaps in docs/dev/STATUS.md.
- Keep the documentation current in the same batch as the code: before any commit the user asks to sign and push, re-read docs/ and update every document the change made stale (docs/dev/STATUS.md evidence and version, docs/dev/RELEASE.md version and output paths, README version claims, install/upgrade behaviour in docs/INSTALL.md, docs/dev/UPDATES.md maintenance actions, docs/dev/FRONTENDS.md and docs/dev/PLATFORM-PARITY.md, feature matrix rows that moved). State which documents were touched; a stale document blocks the push.
- Keep `docs/README.md` as the index that separates current documents from historical records. Historical material (dated investigations, validation snapshots, superseded plans) is **untracked**: move the files to `.local/archive/docs-archive-<date>/`, drop them from the index's "current" list into its "history" list, and keep references working by linking to the last commit that tracked them. Do not delete local copies.
- Remove temporary handover documents after all their requirements pass. Keep them while any gap or compromise still needs work.
- After receiving a request, completing the code, and finishing checks to a ready-to-commit state, remove the temporary debug artifacts produced by the task before reporting completion (including PDB files, crash dumps, and temporary debug logs/output). Retain artifacts needed for further debugging or postmortem analysis only when the completion report states the reason and location; cleanup must not delete source files, release artifacts, or user data. Do not report ready to commit until cleanup is complete.
- Package only when explicitly requested. Increase the patch version once per packaging round, including development packages. Use a larger version increase for a major change or refactor, at the user's request, or after the user agrees to a proposal. Include the version in package and output directory names; add a rendering suffix such as `vello-cpu` only when two rendering implementations actually exist in the same round and the suffix distinguishes their builds.
