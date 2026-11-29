# Upstream sync conflict record

Merge target: `d409bd8a87f7addd21afa0df33a54ac117bcd71d`, into fork main `1ef101c`. This is a local merge commit, never a rebase or a main push. Exactly 31 files originally conflicted.

The following describes the conflict edits; qualification is recorded separately. No passing suite is implied by this record.

| Conflicted file | Kept from each side |
|---|---|
| `Cargo.lock` | Retain upstream dependency graph; retain fork sha2 and regenerate the lock through Cargo. |
| `apps/filmcraft/src/control_server.rs` | Retain upstream authentication, bounded shared framing, readiness/timeouts and disabled-listener diagnostics; preserve bounded pushed Poema journal subscriptions and headless Session transport, authenticating before subscription. |
| `apps/filmcraft/src/main.rs` | Keep upstream startup/readiness and UI wiring; share the actual Session command journal with the authenticated listener. |
| `crates/edit/src/frame_size.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/edit/src/lib.rs` | Keep upstream transition-clamp/fade fixes and preserve exact independent imported source tails through speed changes. |
| `crates/edit/src/tests.rs` | Retain both upstream caption-boundary regressions and fork source-tail regression; constructors carry all upstream fields plus explicit identity None/source-offset zero. |
| `crates/edit/src/through.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/edit/src/transcript/tests.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/edit/src/transitions.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/engine/Cargo.toml` | Keep upstream dependencies and fork sha2; no external dependency is forked. |
| `crates/engine/src/autosave.rs` | Keep upstream document-relative path resolution/media snapshots and worker queue; preserve essential immutable history and lease epochs in every autosave/recovery/current-project write. Propagate serialization errors before replacement. |
| `crates/engine/src/commands.rs` | Keep upstream masks, document epochs, origin-aware history, effect-time math and multi-key commands; preserve leases/history/scoped bridge, Cubic/tangent edits and Poema human-curve provenance. Save/open combines both models. |
| `crates/engine/src/lib.rs` | Keep upstream project-instance identity and command-origin history tuples; retain lease checks, essential sequence history, monitor restore and exactly one outer journal event per edit/Undo. |
| `crates/engine/src/project_tools.rs` | Keep upstream bounded reads and relative-path/template handling; preserve immutable history and fallible essential-state saves. History subset export explicitly refuses until its own proof. |
| `crates/format/src/lib.rs` | Use unchanged craft-fcproj-format schema/migrations. Move Poema state/history to a versioned required extension; provide explicit legacy fork16–22 reader. Retain all upstream and fork format tests with current-layout expectations. |
| `crates/interchange/src/common.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/project/src/essential.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/project/src/lib.rs` | Keep upstream model reorganization; move fork clip identity/source-tail and programme extent methods into upstream track/sequence modules, retaining neutral defaults and new upstream custom-label fields. |
| `crates/render/src/audio.rs` | Keep upstream Window API, bounded nested mixing and transition gains; retain sample-resolved Poema Volume curves, clip fades and mono-source conversion law. |
| `crates/render/src/mixer_tests.rs` | Retain both upstream latency/graph safety regressions and fork imported-source-tail silence regression. |
| `crates/ui-egui/README.md` | Retain upstream UI documentation and Poema programme/content navigation distinction. |
| `crates/ui-egui/src/i18n/es.tsv` | Retain all upstream translations and fork Cubic/additive-lane/fade translations; no contributor names or generated credit statistics changed. |
| `crates/ui-egui/src/i18n/ja.tsv` | Retain all upstream translations and fork Cubic/additive-lane/fade translations; no contributor names or generated credit statistics changed. |
| `crates/ui-egui/src/i18n/zh-cn.tsv` | Retain all upstream translations and fork Cubic/additive-lane/fade translations; no contributor names or generated credit statistics changed. |
| `crates/ui-egui/src/panels/effect_controls.rs` | Keep upstream checked multi-selection menu; retain scalar-only Cubic entry and existing automation identity. |
| `crates/ui-egui/src/panels/timeline.rs` | Keep upstream split drawing/navigation modules and zoom animation; retain content-duration navigation for items outside the Poema programme. |
| `crates/ui-egui/src/panels/timeline_hit.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/ui-egui/src/panels/timeline_volume.rs` | Retain upstream constructor/custom-label fields, and explicit identity: None plus zero independent source offset for ordinary native clips. |
| `crates/ui-egui/tests/it/mixer_ui.rs` | Retain both upstream Mix-fader gesture tests and fork additive-lane pen/Undo test. |
| `docs/agents.md` | Retain upstream agent guidance and fork ownership/restart/four-door journal/curve/history protocol descriptions. |
| `docs/architecture.md` | Keep upstream architecture changes and fork provenance/extent/history notes and dated records. |

Additional adaptations outside conflicting hunks preserve Poema fields in new upstream constructors, preserve human curve provenance in upstream multi-key tools, and prevent silent loss at unrepresented shared-interchange/history-subset boundaries. See `docs/poema-file-extension.md`.

The shared format dependency is unchanged at upstream’s `33fb95c7189686cab2fc0a6dbc1882ce7237e2c2` pin. Other craft-libs dependencies retain upstream’s `a4db799563c9ccd7217e1731ec34c58f6ba57248` pin. This upstream split pin is inherited, not introduced by a feature change. No changes are sent to storytold repositories.

Strict Clippy adaptations preserve behavior: simplify two upstream boolean expressions (`ui-egui/dock.rs`, `app/window.rs`), replace the old bridge `map(...).flatten()` with `and_then`, remove a unit-valued send binding, and extract the existing Cubic graph-handle drawing/gesture block into its own helper so the combined graph remains within the complexity limit. No lint is suppressed.

Full-suite repairs retain the upstream Save-error path contract through ownership preflight errors and install upstream’s headless UI runtime in the existing Poema content harness. Existing UI assertions are unchanged. The initial full Cargo result, and independent upstream reproductions of any other failures, are reported separately.

The scrollbar uses content duration, as the fork did before the merge; programme duration still controls programme boundaries. This restores the retained long-tail navigation behavior in upstream’s split timeline renderer.
