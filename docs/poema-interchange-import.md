# Parsed interchange publication

Original implementation and synthetic fixtures: @1nspired.

Poema's existing FCPXML and ATEM parsers retain their policy. Their admitted
documents are materialized with ordinary engine commands on the private
`agent.previewProject` creation, never by replacing a native sequence with JSON.
One `agent.commitPreview` publishes the complete source catalog, sequence,
aliases, provenance and immutable first version; its normal native Undo removes
the creation and its journal pushes the publication once.

`importSeeds: [sequence]` is distinct from `archiveScopes`. The latter retains
an observed before/after edit. A parsed import's unobserved empty constructor is
not its version zero: the populated graph is its first immutable cut. Seeds are
bounded to one newly created, edited, unreserved version-zero namespace with
checked import provenance. Existing/current/foreign/reused namespaces refuse
before publication. A later Undo retains the immutable imported version and
reserves its identity. Existing follow/archive behavior is unchanged.

`poema.recordInterchangeImport` records a bounded receipt at native sequence
metadata key `poema.interchangeImport.v1`. It contains the project/sequence
identity, the unchanged parser statistics and paths/timestamp, and the complete
record-edge conformance audit. This is provenance, not an alternative clip or
timeline representation. It cannot be replaced after publication. A current-cut
copy retains its numeric graph but drops this receipt: making a copy is not a
second import. Deletion/Undo restore native provenance with the sequence.

This key uses the existing mandatory Poema metadata extension. Upstream schema
numbers, craft-libs, the extension version, earlier fixtures and license notices
are unchanged. Upstream-only readers continue refusing the mandatory Poema
format instead of silently dropping state. Poema-managed files remain Unix-only;
unproved platforms refuse managed file leases before writes.

Qualification is in progress on `codex/fc2-timeline-import`, based on native #61
and host #866. Three new engine cases pass after correcting a fixture's item-id
assumption to read the actual creation preview. The first red run is retained.
Host public-caller parity, native renders, both full suites and CI are still
required. No real films, live servers or default switch are part of this work.
