# Phase Completion Workflow

User command convention: **"complete M<N>" / "finish M<N>" / "заверши M<N>"**
means "execute the whole milestone autonomously until its exit criteria are
met", not "start with a small slice and report back". Do not stop for
intermediate checkpoints; report only when the milestone is complete, or when
a genuine external blocker (daemon/login/network/asset gap) prevents it.

## Roles

- **Lead (main agent)**: reads status, defines the milestone checklist,
  decomposes work, assigns file ownership, implements shared/core interfaces,
  integrates subagent output, runs verification, updates docs, reports result.
- **`explore` subagent** (read-only, fast): map relevant C reference files and
  current Rust modules; report APIs, dependencies, tricky invariants, test
  gaps. Use for parallel reconnaissance.
- **`general` subagent** (implementation): owns a clearly scoped, disjoint set
  of files; implements code + focused tests; runs `cargo test`/`clippy` for
  its scope; returns changed files, commands, failures, follow-ups. Must not
  edit `doc/rust-port-plan.md` or shared integration files unless assigned.
- **Review pass** (main or a `general` subagent): after integration, review
  for parity traps, unsafe/casts, missed todos, regressions and missing tests.
- **Oracle harness** (`general` subagent or lead): build/trace the original C
  game in Linux Docker when C parity is part of the milestone exit criteria.

## Lead procedure per milestone

1. Confirm the milestone's tasks and exit criteria from
   `doc/rust-port-plan.md` and the current **Implementation status** table.
   Write an explicit checklist for yourself (features, parity gates, tests,
   docs/status update, user-visible commands).
2. Recon in parallel: launch one or more `explore` subagents (e.g. C renderer
   modules vs Rust gaps; platform/audio/network requirements; existing test
   coverage). Do not start coding before the interface map is clear.
3. Split into 2–4 independent workstreams with explicit file ownership. Keep
   shared types/APIs and cross-cutting integration with the lead. Parallelize
   independent work with `general` subagents; give each the exact files,
   requirements, commands, and constraint not to touch unrelated files/docs.
4. Implement/iterate until every checklist item is verified:
   - `cargo fmt --all`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
   - milestone-specific checks (golden traces/frame hashes, save/load
     round-trip, demo playback, local networking, performance, manual smoke).
   - If C parity is required, use the Docker oracle (Linux container;
     32-bit/emulated as needed) and record derived fixtures under
     `tests/golden/` (never WAD bytes).
5. Update the plan status table/milestone notes and `AGENTS.md` module/command
   map. Verify `git diff` contains no unrelated changes and no WAD/demo
   binaries.
6. Final response: short summary, what changed, verification results, and a
   **Try it** block with exact copy-paste commands + expected output so the
   user can touch/see the phase result (CLI previews, generated images, demo
   commands, tests, etc.). Do not send checkpoint-only replies.

## Subagent prompt template

```text
Read AGENTS.md and doc/rust-port-plan.md. Task: <specific workstream>.
Scope (files you own): <paths>. Do not edit: <shared files, doc/status>.
Reference C files: <paths>. Requirements: <bullets + parity rules>.
Run: cargo test -p <crate>, cargo clippy -p <crate> --all-targets -- -D warnings.
Return: summary, files changed, tests run/results, remaining risks.
```

## Milestone-specific guidance

- **M2 parity closure**: C oracle traces in Docker, exotic actions, exact
  `p_spec` edge cases; keep demo golden hashes stable.
- **M3 renderer/window**: parallel streams: (a) Explore mapping of
  `r_bsp/r_segs/r_plane/r_draw/r_things/r_data` + palette/colormap/texture
  composition; (b) implementation of texture/flat/patch compositing and
  resources; (c) software renderer view/seg/plane/sprite pipeline; (d)
  platform window/presentation/input + 35 Hz tic / up-to-120 Hz loop; (e)
  frame-hash/look tests + manual visual preview. Lead owns shared view/render
  state interfaces and final integration.
- **M4 audio**: port `sounds.c`/`sndserv` mixer vs `cpal` backend in parallel;
  deterministic mixer golden buffers + manual playback.
- **M5–M7**: config/save/demo/CLI parity, UDP networking/interoperability,
  CI/fuzz/performance hardening.

## Background subagent visibility

While any subagent is still running in the background, end the visible reply
with a prominent banner (and repeat it in the next turn until the result is
integrated) so the user does not miss that work is still in flight:

```text
╔══════════════════════════════════════════════╗
║ ⏳ SUBAGENT RUNNING: <short task name>       ║
║    результат придёт автоматически; фаза ещё  ║
║    не закрыта                                ║
╚══════════════════════════════════════════════╝
```

Use the actual task name/status; remove/replace the banner with the completion
result once the background result arrives.

## Guardrails

- Preserve existing user work; never commit/delete WADs, demos or `.idea/`.
- Keep the original C tree as the reference; build it in Docker when needed.
- Do not let subagents edit the same files concurrently; lead resolves
  integration and owns status/docs updates.
- If blocked externally: report the exact failing command/error, what was
  completed, and the minimal action the user must take (e.g. start Docker
  daemon), then stop only that blocked workstream.
