# Media in private Poema project previews

A project preview with streamed catalog imports owns a separate media-cache and
stored-path-policy map. Its existing decoded sources are shared by reference;
newly opened imports are retained only by that prepared preview. This prevents
a discarded preview or a suffix error from retaining new decoders in the live
session or allowing a stored path before publication. Ordinary import behavior
and previews without catalog imports are unchanged.

On successful guarded commit, the accepted project and its private media pool
become current together. The pool retains the normal shared offline/monitor
status used by existing decoder callbacks. No new pool is adopted on stale
basis, a rejected suffix, an unchanged preview, expiry or explicit discard.
Pending previews still have the existing bounded lifetime and eight-slot limit;
a stale preview can retain its private decoder until discarded or expired.
Explicitly sequence-scoped held drafts do not admit catalog imports.

The existing UI detects a changed media-pool identity and rebuilds its frame
server. Existing decoder references remain usable by in-flight background jobs.
Undo has the ordinary native catalog-import behavior; it restores project state
without inventing a separate decoder-cache history.

Original synthetic regression fixtures by @1nspired use two frames of IEEE-float
stereo WAV and tracked in-memory byte readers. They prove reader release after
discard and late failure, preservation of live stored-path policy, adoption of
the already opened source on acceptance, exact decoded channels and native Undo.
No client files or real media are used.
