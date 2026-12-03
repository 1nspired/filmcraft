# FilmCraft engine

Session::execute is the shared UI/control/MCP command door. Project edits use the native clone/check and snapshot history; preview stages remain private until a guarded commit. Native geometry uses integer Tick values.

`agent.renderSequence` reads an explicit existing current sequence under the
foreground project's read ticket. Its isolated Session shares the captured
immutable Project and selects only its own render scope; it does not switch the
real editor, publish a cut, rotate its pending ticket or add Undo/journal state.
Waited export requires a new canonical output path and refuses nested retargets.
`agent.renderCurrent` keeps its original active-only request contract. The named
reader supports explicit Poema preview rendering without using a legacy file or
checking out an archived cut. File formats, managed-file leases and project
schema/extension versions are unchanged.

For a sequence explicitly using ProgramExtentPolicy::Poema, direct timeline.trim protects actually changed identity-bearing targets as human inside its existing checked sequence clone. Agent staging is explicitly distinguished by BridgeState.staging and never gains an automatic human pin. The annotation changes no source intervals, carriers or unrelated fields. Ordinary native sequences, identity-free/no-op targets and locked partners retain their prior behavior. A ripple moves following items without claiming they were explicitly human-trimmed. Undo/Redo restores protection with the original edit.

The bounded native tests use independent complete Project expectations, actual command journal and owned/human history, linked/locked targets, harness program duration, unchanged defaults, no-op/invalid input, agent preview/concurrent read and real-human invalidation. The paired host proof compares complete independent Poema human/agent references, Resolve snapshots and actual frame/PCM output at24/rational rates. Exact source revision and final suite results belong in the linked PRs after acceptance runs.

This covers timeline.trim only. Other direct native human tools and long out-of-program tail navigation require their separate integration proofs. No new command, widget, schema, asset or codec.

`poema.setTrackCurve` writes/clears bounded additive stereo-track gain/pan keys, checked provenance and Poema field/recipe intent in one native clone/check/Undo. Explicit imported provenance survives; generic human keyframe edits refresh the basis and author in the same transaction. Staged raw edits cannot silently reuse a stale basis. The existing timeline Pen/drag/delete tools edit the new lanes when present; ordinary menus are unchanged. Native Clear Track Keyframes bakes a held additive value into the knob, refusing gain beyond the fader's range; Poema curve clear removes the offset while keeping the knob.

Poema project lifecycle also has bounded in-memory primitives: `poema.createSequence`
creates the explicit Poema empty format (picture/audio/empty captions, native audio
laws and program extent) or copies a current native sequence item. It preserves
foreground/editor state unless activation is requested. `poema.setSequenceMetadata`
accepts an explicit target without changing the editor; omission retains its old
active-scope behavior. `poema.setSequenceRecord` stores bounded editorial catalog
properties and optionally a native item name, with identities checked against the
native aliases. Name/version/geometry cannot be stored as numeric shadows; held
versions refuse pending their separate persistent representation.

`poema.deleteSequence` refuses the last/protected/nested sequence and requires an
explicit valid fallback for an active deletion. All project changes use the native
clone/check and project-snapshot Undo. Undo does not restore arbitrary editor view
state; it keeps valid native selections/tabs with `fix_state`, as before. Agent
project transactions can compose these primitives into one checked preview/commit;
scoped previews still reject any project/catalog change outside their sequence.
Unmanaged commands/defaults and all asset/license notices are unchanged. Native
engine regressions cover these primitives, hostile arguments/allocator overflow,
source/carrier/metadata preservation, foreground, journal and Undo/Redo. Host public
lifecycle parity and exact binary qualification are reported in the paired PR;
the primitive alone does not enable assembly, held drafts or historical restores.

Sequence display names remain native `ProjectItem.name`. A distinct saved legacy document title, when declared by the editorial field set, lives in the checked native sequence record (`document_title`). Both are presentation data, not geometry; cloning and renaming preserve the legacy distinction. The record command requires title presence to match the declared fields and bounds its length.

Native proposal history (schema22) is essential project-envelope state, separate from snapshot Project Undo and disposable UI tabs. Checked scoped previews may be held without publishing their cut. `agent.approveHeld` and `agent.discardHeld` change the live native graph/pending pointer through one guarded Project undo; immutable version snapshots and reserved ids survive Undo, discard, Save Copy, reopen, autosave and crash recovery. `poema.versionInfo` reads the monotonic allocator without rotating another reader's ticket. Imported historical ids are reserved from the frozen source inventory before managed publication; untransferred historical graphs explicitly refuse.

`agent.versionDocument` and synchronous `agent.renderVersion` operate on a separate native reader, never switch the active editor, and never issue a live write ticket. Approval refuses when its target/media/render-settings/allocator signature changed, including intervening allocation of native ids. The history has at most 64 namespaces and 256 total snapshots, validated native geometry and a 4 MiB essential file bound; preflight refuses before publishing an unsavable version. The existing lossless read plane remains bounded at 2 MiB and control/checkpoint envelopes at 4 MiB. No history-bearing save path may silently drop this archive. Ordinary native edits still retain their existing editorial-version labeling; the guarded Poema publication allocates the next id. Compound assembly/finisher callers and historical legacy-graph transfer remain separately gated.

Proposal use establishes immutable native versions for its namespace; new cuts in a proposal-bearing project join that archive. Before proposal use, ordinary native edits retain their existing logical version/Undo behavior. Imported historical floors still reserve legacy ids. The archive is not a silent global rollout of B12 historical checkout; untransferred graphs continue to refuse.

`poema.retimePicture` consumes an explicit source interval, positive sequence frame count and integer milli-speed (100..4000). The ordinary native clone/check/Undo path validates forward unlinked unlocked video, frame/grid/overflow bounds, exact rational speed/span agreement and available media. It changes only the named clip’s source geometry, speed and duration; linked sound/ripple/protection policy is not invented by this command. Guarded batches admit it in memory, preserving atomic refusal and concurrent read tickets. The paired host picture-retime/fit-to-fill proof and exact pinned renderer gates are required before enabling those callers. Existing native Speed/Duration menus, codecs, default behavior and license notices stay intact.


`poema.trimComponents` is the bounded explicit linked-trim transaction. Source
requests are canonical integer ticks; Native computes selected/coupled windows,
spine ripple/gaps and recorded placement/sync intent on a private clone. It
preserves source intervals when linked selection is off, carries following
hosts from canonical intent, removes uncovered partners and validates the whole
sequence/link state before one project edit/Undo. Ordinary `timeline.trim`
behavior is unchanged. The Node adapter and independent actual Legacy plus
frame/PCM acceptance are in a separate paired host worktree; this new command
alone does not enable a caller. Implicit audio materialization, rich automation,
source windows and unproved profiles remain refused. Original @1nspired tests
use generated bars/tone and independent source/record intervals, journal/history
and hostile parameter invariants. Final suite counts/pin belong in the paired
PRs after qualification, not in this development note.

Poema standard-composer history restores can start an `agent.previewVersionDraft`
with the original ticket, exact sequence and immutable version. No client graph,
file writes, live cut, history or Undo change during that read. It shares the
bounded draft pool and original project/editor/history lease. Ordinary private
command stages retain its provenance; final publication requires a new agent
version stamp and editor-grounded restore reason. Held targets, changed sources,
unarchived live cuts and differing unproved sequence annotations refuse. This
adds no Windows file-lease support and changes no direct history/UI semantics.

`poema.publishChapterMarkers` stages the complete result of Poema's existing
chapter policy as ordinary native point markers and the existing evidence table.
Surviving editorial ids keep their native marker ids. Replacement, upsert and
verification share this command; empty results can clear the table. Foreign or
stale evidence, duplicate/unsorted identities, unsupported field presence and
over-budget input refuse inside clone-and-check. The paired host must prove the
unchanged cue/senior policy, private draft lifecycle and final publication before
enabling any caller. No client media, new format or lease behavior is added.
