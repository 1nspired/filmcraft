# Poema essential state in fcproj files

Camera-program work in development uses extension **v14** for the native
`poema.cameraProgram.v1` component bindings, virtual/stored presentation,
independent link/sync intent, import-conform residuals and offset receipts.
The audible source/record clocks stay in ordinary native audio clips. Current
or archived camera-program state requires v14; a mislabeled older extension
refuses. Files without this feature retain their prior writer version. The
v7 floor, reserved v11, v12 audio auditions, v13 trips, Unix lease restriction
and upstream schema/craft-libs numbers remain unchanged. This family is not
qualified until its import, Undo, persistence and render proofs pass.
The existing audio-audition hostile future-version input advances v14 to v15;
every refusal assertion stays unchanged. A separate codec test preserves
current and archived-only camera bindings and rejects a v13 downgrade.

Unresolved linked timing uses extension **v15** only when current or archived
state contains `poema.linkTimingAmbiguous.v1`. That bounded sequence metadata
retains unresolved group ids through movement and zero clamps; baseline and sync
are not reconstructed. Only explicit re-link/sync registration removes a live
mark. Ordinary files retain their prior format/version. Older readers refuse
v15; upstream schema numbers and craft-libs are unchanged.

The FilmCraft fork uses craft-fcproj-format unchanged at upstream's pinned revision and keeps its SCHEMA_VERSION and migrations. Fork-specific state never consumes upstream schema numbers.

A plain project has the ordinary filmcraft.project format tag. A project carrying Poema state has the mandatory tag `filmcraft.project+poema (requires Poema extension support)` and a `poema_extension` section. Its schema_version still names the upstream schema. An unchanged upstream decoder rejects the format tag before reading Project; its error names the required Poema support. It cannot open and silently omit sound, carriers, leases or history.

## Current writer floor and the reserved v11

On this normal branch, a project with Poema state or essential history is
written with extension **at least v7**, even if its individual fields originated
in v1–v6. Older supported extension files still load with their existing
meanings. Ordinary projects without Poema state/history keep the upstream tag
and schema and receive no extension.

| State present in the live project or essential history | Current writer version |
|---|---:|
| Any Poema extension state/history, without a later condition below | 7 |
| Nonempty assembly audit index | 8 |
| Source-anchored scratch windows/isolation in current or archived graphs | 9 |
| Nonempty fitted-window choice ledger | 10 |
| Recorder audio-sync auditions in current or archived graphs | 12 |

The writer checks these conditions in descending precedence: audio auditions,
fitted-window choices, scratch state, assembly audits, then the v7 floor. A
historical audition therefore still requires v12 after the current cut changes.
**v11 stays reserved for the unreleased draft**. This normal
branch does not write v11 and explicitly refuses to read an extension labeled
v11. Film defaults use v16. The numbering gap
is deliberate, not an accidental migration or permission to reinterpret v11.
Upstream SCHEMA_VERSION and craft-fcproj-format stay unchanged.

Historical extension version 6 retains versions 1–5’s fields and stores exact typed-project paths and values for native clip identity and source tails, programme extent, explicit mono/stereo laws, additive lanes and provenance, scalar Cubic/tangent data, optional clip audio fades and Poema metadata. Native immutable sequence history is essential extension state, outside optional view data. Geometry remains the native Project in memory; the extension is persistence, never a second timeline writer. Core enum/effect placeholders cannot be opened without the required discriminator. Entry paths, duplicates, counts, depth and file size are bounded; unknown extension versions and any state lost during typed decoding refuse the file. Future migrations must advance only the extension's own version.

The one-time legacy reader accepts the fork's v16–v22 meaning, applies the last common upstream schema migrations, and retains the complete original typed state and history. Distinctive Poema fields/metadata or history identify old managed files automatically. Empty historical files whose numbers could also name a future upstream file need explicit `decode_legacy_poema`; the ordinary reader continues to refuse unknown future schemas. Never apply Poema meanings to upstream's v16–v19 numbers.

Save, checkpoint, autosave and recovery use fallible serialization and propagate errors before replacing a valid file. Upstream document-relative media paths are used for the live project. History snapshots retain their existing immutable source references. Whole-project managed history round trips remain required. History-aware project subsetting/media collection and native shared interchange that cannot preserve Poema state explicitly refuse; they are not advertised as completed capabilities. Existing Poema Resolve/Premiere/FCP/Avid export adapters are unchanged.

Synthetic original fixtures in crates/format/src/poema_extension_tests.rs independently build historical envelopes, retain every value on migration, reopen current files exactly, exercise corrupt extensions and show the unchanged shared upstream decoder's refusal. No client film or media is read.

## Durable fitted-window choices (v10)

A bounded `SequenceHistory.fit_pick_records` ledger retains Poema schema-2
candidate-pick rows outside cut Undo, like the existing ruling audit. A guarded
`agent.previewProject` request can append one `fitPickAppends` row atomically with
an actual edited scope. Rows name that scope's project/sequence and staged
editorial version. Duplicate ids, foreign identities, receipt-only requests and
capacity overflow refuse before publication. The ledger is recovery authority
for the append-only Poema finish-record mirror; it does not rank candidates or
supply current clip geometry.

Files containing these rows require Poema extension **10**, while files without
them retain their previous minimum extension version. Versions 1–9 and the
one-time v16–v22 reader retain their existing meanings. Relabelling this new
state as an older extension or legacy schema refuses. The shared upstream
SCHEMA_VERSION, migrations and craft-libs revision remain unchanged. Old Poema
readers refuse the new state rather than dropping it. Managed-file leases
remain Unix-only; this feature adds no Windows lease support.

Original @1nspired synthetic engine/format proofs cover atomic cut+receipt,
foreign/duplicate/receipt-only refusal, cut Undo/Redo, file round-trip and the
independent upstream schema/version discriminator.

## Source-anchored scratch windows (v9)

The optional native `clip_audio_window` intrinsic stores fade durations, source
anchors and curve laws. Physical source cuts retain those anchors, so a fade
does not restart at a component boundary. `poema.scratchIsolation.v1` on native
clip identity retains classifier event/kept intent. The native project remains
the only geometry, mute and audible-envelope writer.

Either state in the current project or immutable archived versions requires
Poema extension v9. A lower mislabeled version refuses, as do invalid/ambiguous
windows. Older builds refuse v9 instead of silently ignoring the new audible
state. Existing ordinary fades are unchanged. Projects without the new state
continue to emit v7/v8 according to their existing essential state; upstream
schema19, craft-libs and legacy v16–v22 meanings remain unchanged.

## Platforms and managed file leases

Single-song assembly receipts use extension v8 only when their native essential
audit index is nonempty. The index names a retained immutable sequence version
and its canonical `assembly_<alias>_v<version>.json` report; it never supplies a
cut. It survives cut Undo like the existing project-level ruling audit, and
does not alter a held proposal's signature. Readers without v8 support refuse
clearly; upstream schema numbers and craft-libs stay unchanged. Projects without
this state retain the existing v7 envelope and v1–7 compatibility.

Poema-managed files are Unix-only (macOS, Linux and FreeBSD) until Windows managed leases receive their own proof. On non-Unix platforms, including Windows, save, save-copy, managed autosave and recovery refuse with `managed file leases are not proved on this platform` before writing, replacing a file or installing recovered state. Saved and unsaved recovery candidates, including their essential history and pending approval pointer, remain intact. Ordinary FilmCraft projects do not acquire this Poema restriction.

The save/open and autosave/crash-recovery tests run on every platform: Unix retains the complete archive and pending-pointer round-trip assertions; non-Unix verifies the intended refusal, unchanged in-memory state and unchanged directory entries, bytes and metadata. Synthetic recovery journals are original @1nspired fixtures; no client data is used.

## Source-clock mapping (extension v2)

A native clip can keep its original timed select/bite evidence while replacing its media source. ClipIdentity.handoffOffset is the current source clock minus the original evidence clock, as exact signed decimal ticks. Replacement changes this mapping; trimming and splitting keep it, and native Undo restores it. The original handoff spans and tokens never change.

Version 1 migrates to an explicit zero mapping without changing any other live or archived value. Version 1 cannot claim source-clock mappings: mislabeled live or history state refuses. Version 2 persists mapping in both current clips and essential history; upstream SCHEMA_VERSION and craft-fcproj-format remain unchanged. Older builds refuse the required extension rather than losing carrier meaning. Original synthetic tests are by @1nspired.

## Follow audit (extension v3)

Version 3 adds bounded per-sequence `follow_records` to essential SequenceHistory. They retain Poema’s ruling words, identities, timestamps and editorial version exactly. The engine appends new records (at most 300 per namespace), seeds imported history from the original native sequence record once, and rejects duplicate rulings. This audit deliberately survives cut Undo: restoring a removed clip must not cause the same ruling to remove it again. It is independent of the immutable version archive and never stores replacement timeline geometry.

`agent.previewProject` privately stages unique existing sequence scopes using the same audited commands, clone-and-check, outside-scope checks and editor-state restoration as `agent.previewSequence`. Its optional follow appends share one guarded publication with the cut. A cut change creates one native Undo entry; an audit-only update creates none and retains ownership of an unchanged previous cut edit. Failed, stale, oversized and replayed proposals publish nothing. Project previews cannot become held single-sequence proposals.

Versions 1 and 2 load without inventing a follow audit. A section labeled 1 or 2 that contains the new field refuses; version 3 is required, in current and archived essential state. The upstream schema remains 19 and craft-libs is unchanged. Older extension readers refuse version 3 rather than dropping its audit. Tests use original synthetic fixtures by @1nspired.

Follow append scopes retain their existing project/sequence editorial identity even when no version changes. Cross-namespace audit proposals refuse before publishing any project or history state.

## Canonical component links (extension v4)

Version 4 adds typed `poema.componentLinks.v1` sequence metadata. TrackItem.link
remains physical membership. The checked section retains editorial group
identity, member order, saved-precision baseline and sync offsets (exact signed
tick strings), and provenance. Its members and offset keys must agree exactly
with the physical group; groups, members, aliases, depth and bytes are bounded.
The native link/unlink commands update both in one clone-and-check transaction,
so native Undo and essential archived graphs retain the intent without Node
companion state. Invalid/mislabeled sections refuse at read/write and edit time.

Versions 1–3 without this section load unchanged; a new section mislabeled as an
older version refuses in both current and archived graphs. The mandatory Poema
discriminator makes older upstream readers refuse rather than drop intent.
Upstream SCHEMA_VERSION stays 19; no craft-libs fork is involved.

Raw native membership changes (including split/copy or the generic toggle) that
would lose the checked intent refuse before project installation. Those tools
need their own preservation proof before they can edit a canonical group.
Explicit component link/unlink commands are available to human and agent
command clients. Nonempty legacy link import is still separately refused.


## Picture framing (extension v5)

Version5 stores bounded native `poema.frameLayout.v1` sequence intent and
`poema.reframe.v1` clip-identity annotations. Sequence dimensions and ordinary
Motion intrinsics supply the rendered canvas, crop, pan and scale. The native
framing commands change these together through Session clone/check/Undo;
metadata retains inactive-axis intent for a later format change. Poema checks
physical Motion against that intent before projecting its narrower framing
vocabulary. A custom human Motion remains native state and is not silently
replaced with stored intent; an unrepresentable Poema read/edit refuses.

Visible pan/zoom uses continuous native geometry. Legacy FFmpeg crop dimensions
round to even pixels; its exports remain unchanged. New framing is proved
against the intended source window and reports legacy differences separately.
The format dependency enables serde_json float_roundtrip so computed Motion
coordinates survive a file exactly, without quantizing the native transform.
No new dependency, upstream schema change or craft-libs fork is introduced.

Older extension versions without this feature still load. New framing state
mislabeled as v1–v4 refuses in current or immutable archived graphs. Detection
uses only typed metadata/identity addresses, never opaque ruling words. The
mandatory discriminator and v5 requirement prevent older readers losing intent.
Legacy reframe imports and unproved mixed geometry/format workflows stay gated
until their own complete proofs. Files, raw Motion and history remain native;
there is no Node pose cache or fallback writer.

## Programme-wide picture and mix envelopes (extension v6)

Version6 persists optional native Sequence.program_transitions by exact typed
project address. An ordinary metadata key with the same spelling remains in
the ordinary core and cannot acquire the Poema discriminator.
A dip references its neighboring spine clips; a terminal fade
references its ending picture. Native geometry supplies their current endpoints,
and the next spine clip (or programme end) supplies terminal restore. Neither
Poema annotations nor saved host timestamps supply rendered geometry. Native
Session commands own replacement/removal, clone-and-check, journal and Undo.
Invalid identities, missing/nonneighboring pictures, incompatible spans and
unknown fields refuse; live and archived graphs labeled older than6 refuse.
Versions1–5 without the new state still load; upstream schema19 and craft-libs
remain unchanged. The mandatory discriminator protects against silent loss.

Picture envelopes follow FilmCraft's existing dip-to-black linear-light law,
after the entire overlay/caption composite. Active frames use the exact CPU
composite in GPU plans, including nests. Terminal fades attenuate every output
sample after the complete master mix/DSP and hold silence/black until the next
program block. Preview hashes include the native picture endpoints that move
the envelopes; direct-source playback cannot bypass them. Legacy encoded-pixel
fade and block-held audio differences are diagnostics, not an emulation mode.

Tests construct original colour-matte/analytic sound and command/format fixtures
in code, credited @1nspired. Existing platform lease refusals remain unchanged.

## Audio crossfade provenance (Poema extension v7)

`Sequence.audio_crossfades` binds typed original fade-side values and editorial property presence to ordinary native `TransitionId`s. The registered `poema.audioCrossfade` command owns add, replacement and removal; the normal native transition renderer plays source handles around a clean join. There is no overlapping second clip graph. Poema's read-only view derives the equivalent explicit handle spans from the native transition. Original source/carrier windows stay native and exact.

The shared clone-and-check path rejects a raw edit that would stale this ownership until structural cleanup has its own proof. Unproved overlapping transition windows, linked/implicit components and rich import remain refused. The extension covers both live graphs and archived versions. Readers v1–6 cannot silently discard it; upstream schema19 and craft-libs are unchanged. Empty default state preserves ordinary FilmCraft behavior. Existing v1–6 files without new state still load. Managed-file lease policy remains Unix-only.


## Chapter identity and cue evidence (existing metadata envelope)

Ordinary native Marker fields own exact ticks, name, comment and color. The
`poema.chapterMarkers.v1` sequence-item metadata table retains existing Poema
ids, field presence, color spelling and bounded editorial evidence. Its basis
is an engine-produced refusal receipt: it never supplies projected timing.
Unproved native marker changes that move outside the evidence command cannot
silently present stale cue verification to Poema. The native marker edit/delete
commands update the table in their same checked Undo step; ordinary projects
and source markers with no table keep their existing behavior.

This uses existing generic essential metadata, including archived graphs, with
no new project field, upstream schema, craft-libs fork or global extension bump.
It introduces no audible state. The existing mandatory Poema discriminator is
unchanged. Managed-file leases remain Unix-only. Native import preserves exact
saved marker time rather than applying the clip record-edge conform rule.
Public move intent follows ECMAScript toFixed(3), evaluated natively from the
exact binary64 rational; the raw request determines the existing half-millisecond
evidence-invalidation threshold before that rounding. Endpoint rounding may
place a marker slightly beyond the program, as the unchanged Poema route does.

The bounded profile refuses range/kind/URL/author changes to managed chapter markers,
unknown identities, oversized evidence and unsupported field shapes. Complete
public-host, readBack and synthetic render qualification is a separate gate;
these primitives do not enable a real film or general compound marker edits.


## Guarded current export

`agent.renderCurrent` checks the current sequence read ticket before resolving a
new canonical output path. It requires `wait:true`, refuses sequence overrides
and existing output files, and renders an immutable Arc snapshot in an isolated
reader Session. It returns the exact native revision, sequence and ticket with
the ordinary export result. The live graph, Undo, pending proposals and command
journal remain unchanged. Stale reads are refused before output is created;
clients never retry automatically. Poema's Export caller publishes its report
and timeline from that same captured document, retaining failed work under a
unique incomplete directory. Transcript captions, master processing and delivery
size overrides remain planned until represented and proved natively. This adds
no file-format fields, extension version or upstream schema migration. Existing
Unix-only managed-file lease policy remains unchanged.


## Exact caption items

`poema.importCaptions` imports positive exact tick intervals into empty default
native Subtitle tracks without frame snapping or extending the cue. A caption
shorter than one video frame stays exact and may have no active rendered frame.
Source text is literal: ampersands/angle brackets are entity-escaped for native
display; Unicode and line breaks retain their original text on readback. SSA
override syntax is refused pending its own semantics, never silently stripped.

`poema.captionItems.v1` in ordinary sequence metadata keeps field presence and
source/confidence evidence, keyed by native track/caption ids. Start/end/text
receipts only refuse stale evidence; readers derive geometry/text from Caption.
Changed text/time, unmapped ids, styles/flags/naming and unsupported cue fields
refuse until their editing/mapping proofs exist. Mutations and sequence copies
retain their strict caption refusal; the new projection is an explicit read-only
opt-in. Existing format/Undo/history mechanisms retain the metadata, without a
global extension-version or upstream-schema change. Managed leases stay Unix-only.

Normal Poema Export keeps its SRT sidecar and no-burn picture behavior. Native
explicit caption burn is separate; frame activation is tested against independent
exact cue intervals. No perception, caption producer or legacy export is changed.

## Private source catalog and overlay lane staging

A bounded `agent.previewProject` may include up to 24 unique absolute
`mediaImports` paths. These use the ordinary engine's streamed catalog importer
on the private clone, through the session's host read services. They do not run
`file.import`'s automatic transcription, ingest, copying or proxy hooks. Import
results precede scoped command results. Missing, unsupported or inaccessible
media, a bad suffix, a stale ticket, or discarded preview publishes no catalog
prefix. A checked commit includes new media and sequence edits in the same native
Undo entry; Undo removes the new catalog entries with the edit.

The guarded command surface also admits one exact appended video lane:
`sequence.addTracks` with `video:1`, `audio:0`, `submix:0`, `videoAfter:"last"`.
Existing guarded audio-track admission remains unchanged. Other track-creation
profiles still refuse. Both additions use upstream project representations; no
new schema number, extension state, dependency, runtime grant, or migration is
introduced. Synthetic private/commit/Undo, stale, and bad-suffix proofs accompany
these paths. Platform managed-file lease restrictions above still apply.

## Atomic linked range cuts

`poema.exciseRange` performs a bounded whole-frame lift or ripple through the
native edit algebra inside one clone-and-check edit. It reconstructs canonical
picture/sound relationships from surviving pre-cut overlaps, retaining group
aliases, sync offsets, provenance and exact saved-precision baselines. A second
surviving picture fragment receives the next unused group suffix. Ambiguous
multiple membership refuses before publication rather than silently relinking.
Timed carriers remain native clip fields through both halves and Undo.

Ordinary clip fades shorten at the cut boundary; source-window continuations
retain the existing saved phase law. The values stay in native envelope effects,
never in editorial annotations. The command uses existing extension fields and
does not advance upstream or Poema file-format versions. Captions, transitions,
retiming, source tails, mapping and clip automation require their combined proof.
Original synthetic fixtures are by @1nspired; no client film is used.

### Speech-derived source precision

`poema.exciseRange` keeps its zero-source-tail requirement by default. Its
explicit `sourcePrecision` intent admits only normal-speed source-tail residuals
within two microseconds, for the saved nine-decimal camera/six-decimal recorder
clock of Story Draft. Camera records remain exact sequence frames. Independent audio records use
the existing saved-six `settleRecord` clock (retaining nearby sequence edges),
with the source interval independently preserved. The native edit
algebra cuts geometry; the registered `poema.setImportedSourceRange` command
settles requested source edges without replacing a timeline. The source-range command retains its frame-conformed default; its explicit
`sourcePrecision` audio intent admits only saved-six source points, frame/saved-six
record clocks, normal speed and at most two microseconds of residual. Native
geometry remains canonical; audio presentation settles the derived end to the
existing saved-six view. Both commands use clone/check, journal and Undo. Larger residuals still refuse before publication.

The optional schema-1 clip annotation `source_precision: true` is presentation
only: it formats actual native ticks at camera saved precision. It contains no
source boundary or alternate geometry. The original source/carrier fields,
canonical links and all upstream schema numbers are unchanged.

Speech-precision ranges reuse the typed AudioWindow intrinsic for continuous
ordinary fades without adding editorial continuation fields. Unity-speed sound
retains fractional native source phase through linear PCM interpolation, with
per-sample mapping across block partitions; negative source tails include every
sample point strictly before source-out while respecting the record window.
These correct audible timing, add no file fields, and do not change integer-phase
playback or the default range profile. Existing exact-tail tests remain intact.

The unity-speed direct-read path also verifies that the first source point was
not clamped. Fractional interpolation uses integer tick quotient/remainder, so
a clamped first point and later aligned points produce exactly the same samples
for whole, one-sample and irregular-block requests, without floating cancellation.

### Atomic activation of a newly prepared cut

`agent.previewProject.creations[].activate` defaults to false. An explicit true
creates and activates the new sequence only inside the private native clone.
Its scoped commands, empty/populated version archives and foreground state
publish together in one guarded commit and one Undo. Failure or an intervening
editor action publishes neither an empty cut nor an activation prefix. This is
an in-memory command option, not a new file field or extension version.

### Saved-audio insertion clock

`poema.insertComponents` accepts optional `recordEnd` only for explicit
normal-speed audio-only placement. Source edges stay exact at saved-six
precision. Record start and end independently use exact sequence frames or
saved-six ticks; native duration is their difference, never rounded again.
Source-span/record-duration discrepancy is bounded to two microseconds under
the existing source-tail law. Mixed frame/saved-six edges can have a duration
on neither grid; preserving both edges prevents new microsecond overlaps.
The omitted option is unchanged. This is a command intent using existing
native source offsets, not a new file field or schema/extension version.

### Immutable historical selection

`agent.checkoutVersion` and `agent.restoreVersion` select an existing graph from
the native essential version archive. Callers send a native sequence/version
address and read ticket; restore adds a bounded human audit stamp, never a
replacement timeline. Checkout keeps the archive and selects its exact cut.
Restore allocates a fresh native version even after Undo and preserves all
previous snapshots. Both are checked on a clone and enter native Undo once.
A no-op checkout does not create history. Current catalog name/bin/style and
pending-proposal pointer stay live; an optional document title is historical.
Selecting the held proposal is refused, as are an unarchived current cut or a
changed media/settings context. No current source is replaced to fit history.

This uses the existing graph archive, version allocator and metadata. It adds no
file-format field or schema/extension version. The existing Unix-only managed
file rule is unchanged; this does not implement Windows leases.

For an imported cut whose catalog record is not initialized, the historical
selection may include a bounded catalog seed. The existing native record
command validates that seed on a private clone inside the same publication.
It never replaces an existing record or accepts geometry; a no-op checkout
still changes nothing. Document titles stay historical while display names,
bins and style keep their current meaning.

Agent historical restore can carry the existing editorial root restored_from and a bounded, nonempty restore_reason in its agent-authored diff. Core still takes geometry from its immutable archive, clones and checks before publication, allocates above reserved history and owns Undo. No new persisted field or format version is introduced. Poema must run its unchanged transcript/caption/provisional policy before this command; the initial admitted host profile refuses if those policies would alter the archived cut. This is tool-context support, not a claim that the standard AgentRun lifecycle has been ported.

Historical checkout/restore retains the archived native identity allocator (also beyond the live graph maximum). A read-only identity check and the publication command both refuse identities introduced by the archived sequence when they collide with live ids outside that sequence. Existing ids are preserved; unrelated state is never overwritten and no unproved remapping is attempted. This also applies after ordinary or owned Undo. The same history graphs survive fresh-file decode without an allocator repair.

## Private standard-agent drafts

`agent.previewDraft` extends an engine-owned sequence preview by opaque
`basePreview` id and audited commands. The original live read ticket and exact
sequence are required. A client cannot supply a replacement project. Each stage
runs the existing scoped clone-and-check path, preserves the live editor and
other sequences, and retains the original project/revision/editor guard. A human
edit or view-state change refuses extension/publication instead of rebasing or
replaying a possibly sent commit.

Draft stages share the existing eight-preview bound and expire after one hour;
ordinary previews retain their 60-second expiry. This accommodates a slow model
turn without a polling heartbeat. `agent.discardPreview` cancels a private stage;
`agent.commitPreview` publishes the checked final graph as one edit, owned Undo
and journal event. Older retained stages allow an editor amendment to select its
native parent. None of these private stages is serialized or crash-recovered:
only an explicit successful commit enters project state/history. The project
format and Poema extension versions are unchanged. In-memory drafts do not waive
the Unix-only managed-file lease rule above.

The standard Node harness uses these native previews for its bounded draft
lifecycle and the existing annotation/caption/veto/version policy at final
publication. Unproved editing profiles retain native reads. Source archives and
legacy timeline/version pointers remain frozen. A missing drive blocks work;
cleanup of known private preview ids waits for verified owner/drive checks; a
blocked runtime first requires explicit reconciliation. No edit is replayed and
the drive guard is never bypassed.

## Editor audio-sync auditions (extension v12)

The editor's propose/next/nudge actions audition recorder sound in the current
cut and mute camera scratch, labelled proposed. They are distinct from held
agent proposals and finishes: there is no acceptance action. The current
`Project.poema_audio_sync` map is normal undoable native state, keyed by host
film id, with bounded validated JSON values preserving the existing caller's
rankings, rejected candidates and cumulative nudge. It is not an essential audit
outside Undo and never supplies physical clip geometry.

A project preview may update it only alongside an explicit nonempty edit scope
owned by that film. A sequence-scoped batch still refuses project-state edits.
Physical sound, scratch muting, and the global audition state publish together;
one Undo restores their preceding state.

Only files containing this state in the current project or retained archive
require v12. The live map is extracted into the mandatory Poema extension, never
upstream's core schema. Older readers refuse rather than dropping the audition.
Malformed or mislabeled current/archive state refuses. Existing files retain
their prior extension version; upstream numbering and craft-libs are unchanged.
Version 11 is reserved for the separate, held film-format work and is explicitly
unsupported on this branch; supporting it requires composing and qualifying that
implementation, not accepting its number alone. Original fixtures: @1nspired.

The same v12 feature retains an optional native editorial `track_order` for
cross-kind presentation (for example, a Sync audio lane appended after the empty
caption lane). It must name every physical lane exactly once and cannot reorder
lanes within any kind. Actual native audio/video lane order still determines
mixing and compositing. Old readers refuse this presentation state even if an
audition map is absent; the order participates in normal native Undo.

Retained current audition state marks a project as managed even when no item
retains editorial metadata. Save/open/copy keep the existing Unix file lease;
non-Unix save/copy/autosave refuse before any write. Ordinary empty-map projects
retain their existing ownership behavior. The synthetic ownership test runs on
every platform, asserting the intended lease or refusal without a cfg skip.

## Superseding a pending music-video finish

`poema.clearHeld` clears the live pending-finish pointer inside a checked native
batch, without deleting its immutable candidate archive. A direct replacement
finish includes it in the same preview and commit as the new cut/version, so
one Undo restores both the standing cut and its prior pending pointer. Invalid
aliases, a missing candidate archive and a rejected later operation retain the
original state. An ordinary sequence without Poema editorial identity refuses
the command.

This adds no persisted field or extension migration. The existing writer floor,
reserved v11, upstream schema and craft-libs revision stay unchanged. The
existing Unix-only managed-file lease policy also stays unchanged.


## Operational walked-trip state (v13)

`poema.walk.v1` on a managed sequence stores its bounded current department,
ordered stop receipts, staging, retry count, paced wait and cumulative tally.
It is command-owned Project state and participates in normal native Undo,
save/copy/reopen and autosave. It is separate from the immutable picture/sound
cut and catalog record: opening a department never rewrites an archived cut.
Its signature exclusion is identical in scope to the operational held pointer;
picture, sound, sources, carriers, other annotations and catalog remain signed.
Archived snapshots retain their original trip data; future cut publication
cannot mutate them. Historical cut selection retains the live trip state.
Current or archive-only trip data requires extension v13; v11 stays reserved.
No upstream schema/dependency/UI/renderer change. Managed files remain Unix-only.

## Sequence filing and immutable cuts

`poema.fileSequence` changes only the current sequence record's `bin` and,
when filing into an event, removes `superseded`. The complete action is one
native edit and Undo. Existing archive snapshots and their full-item signature
algorithm remain unchanged. Later publication permits only those two catalog
fields to differ from an independently verified archive; every other field,
media interpretation, setting and allocator value remains covered by the
original signature. Historical cut selection retains current catalog filing.

For a pending finish, filing first verifies its exact live base and then updates
that base in the same native edit. Approval adopts the immutable candidate cut
while retaining current filing; rejection retains the standing cut and filing.
An already-diverged base refuses. An archived or held import without a native
sequence record still needs its bootstrap proof. This adds no persisted field,
extension migration, renderer, dependency, UI or upstream schema change. The
v13 floor, reserved v11 and Unix-only managed-file lease policy remain intact.

### Saved camera receipt history

The existing required version14 camera-program binding also retains saved
scratch-offset receipts when their field presence, schema, counts and existing
256-record/128KiB bounds are proved. No upstream schema or extension version is
added. A receipt is historical evidence: its range, rate, target and census may
describe an earlier cut. Importing one never executes its target or changes
current synchronization, source clocks, clip identities or audibility.

Opaque receipt ids and ordered repeated ids are preserved, as existing native
offset commands allow. Absent versus empty history stays distinct. Invalid or
unproved history refuses before publication. Current source/record conformance,
rich-profile and residual-edit fences remain in force. This is separate from
full historical-version import and does not qualify the UI202-held work.

### Command-built retained historical agent drafts

`agent.previewImportedVersionDraft` accepts only an original ticket, a scoped command-created preview, and the exact sequence/version address. It uses the same legacy-floor, immutable standing-checkpoint, namespace and outside-sequence guards as human historical import. The imported target and all amended graphs remain private. Cancellation/discard does not add an archive entry. Final publication requires the existing editor-grounded agent restore stamp; the immutable target and new agent head enter history together with one owned edit. Undo restores the previous current cut while retaining the append-only history. Stale editor/project/history basis, replacement JSON and replay refuse. This uses existing history encoding; no extension or upstream schema version changes.

## Bound camera-program editing and receipt retention

Every native clone-and-check edit validates camera bindings, including ordinary
FilmCraft trims. An edit that strands virtual sound refuses before project,
Undo or journal publication. Edit bound picture and sound together, or use the
existing camera-audio materialization command before independent edits. Ordinary
unbound sequences retain FilmCraft behavior.

The current camera program keeps a recent receipt suffix within both 256 entries
and 128 KiB of total serialized camera metadata. A new offset rotates the oldest
receipts instead of permanently disabling later offsets or materialization.
Undo and immutable essential-history snapshots retain their own prior receipt
values; the current suffix is not a complete historical ledger. Fresh import
still enforces its existing receipt bounds. No extension version changes.

## Caption replacement ownership

`poema.replaceCaptions` replaces the complete track set named by
`poema.captionItems.v1`, which must still exist in the sequence. Other caption
tracks are outside that command's ownership: their cues, style, language,
settings and position in the track list remain unchanged. Naming an extra
track, omitting an evidenced track, or targeting a missing track refuses the
whole edit.

Replacement preserves the existing style of each owned track and changes only
its cues and editorial evidence. Fresh `poema.importCaptions` still requires
empty default-style tracks for its own targets. Cue replacement remains one
Undo step; a no-op does not add one. This changes neither the project format
nor the extension version, and does not authorize Poema to export or regenerate
a person's extra caption track.

Optional cue evidence `fixes` is an ordered list of transcript-fix ids, bounded
to 2,048 unique, nonempty ids of at most 160 bytes each and covered by the
existing 256 KiB evidence limit. Attaching that evidence to an otherwise
unchanged cue preserves its physical caption id. It grants no authority to
withdraw a transcript correction; the host's person-action policy owns that.

Sync-locked extra caption tracks follow the native caption insert/extract clock
law through Poema picture ripples. Picture reorders carry cues contained in
the moved shots while retaining their text, duration and ids. A cue crossing a
moved cut needs to be split first; a locked caption track cannot be moved by
that edit. Ordinary FilmCraft ripple trims and picture moves use the same
caption clock law. Disabled sync lock retains the editor's independent clock.
These commands do not make extra tracks part of Poema's caption evidence.

`poema.moveProgramme` uses the ordinary checked move while deferring only the
evidenced cue tracks during a private Poema geometry prefix. The host rebuilds
those cues after the whole prefix, in the same guarded batch and Undo. Extra
tracks continue to follow every move through the ordinary caption clock law.
This avoids moving a generated sentence across a temporary cut before its
replacement is planned. Ordinary FilmCraft moves retain full caption carriage.

## Film-wide defaults and empty clocks (Poema extension v16)

The optional project `poema_film_format` holds the owning Poema project id and
bounded, exact JSON for fps, width, height and optional aspect. It is essential
snapshot/Undo data, never an upstream project preference or a host-side second
writer. Only files containing it in live or archived state require extension
v16; older/plain files retain their previous encoding. The field is removed
from the upstream core section. Missing, foreign, downgraded or untagged state
refuses rather than silently dropping it. Upstream schema numbers and craft-libs
are unchanged; upstream FilmCraft refuses the mandatory Poema extension tag.

`poema.setFilmFormat` changes defaults and all differing empty-sequence clocks
through the ordinary clone/check, history, journal and Undo path as one edit.
Occupied cuts keep their exact clock, picture, sound, carriers and metadata.
A caption-bearing cut is occupied. Native rational clocks follow the existing
Poema timebase; source times are never conformed by a format request. Historical
sequence readers take the current film defaults without changing their archived
sequence clock or graph. No new file lease behavior is introduced: managed
files remain Unix-only until Windows leases have their own proof.

Changing the canvas of an occupied film remains explicitly refused before any
write. Its shared playback/export/historical-render default needs a separate
whole rendering proof; changing an empty film's canvas is supported. An
uncommitted standard-agent cut must be completed or discarded before a film
format transaction. This command does not activate a film or change the default
backend. Fixtures are original synthetic data by @1nspired.

Project-wide `agent.preview` may explicitly request bounded, unique
`archiveScopes` (at most 64 native sequence addresses). Every requested scope
must keep its native editorial identity and advance to the exact next version.
The existing archive capture retains both original and new immutable graphs,
without a fake follow entry. The prepared history shares the original
history-basis fence, publishes atomically with the project, and survives cut Undo
according to the existing high-water law. Default/sequence-scoped previews keep
their existing behavior and outside-sequence fence. Film format uses this path
for every reclocked empty sequence; repeated clocks can therefore be read after
later changes and fresh file opens. This is an API ownership correction, with
no additional file-format version, dependency or upstream schema change.
