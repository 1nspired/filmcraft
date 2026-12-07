# Imported historical version selection

`agent.previewImportedVersion` accepts an existing scoped native preview, never
a replacement timeline or project. Poema reconstructs a retained legacy cut by
issuing audited engine commands into `agent.previewSequence`; its complete
editorial identity/version must match the requested historical target.

The request contains `token`, `preview`, `sequence`, `version`, and `action`
(`checkout` or `restore`), with the existing bounded `stamp` for restore and
optional catalog initialization. The target must be absent from the immutable
native archive and at or below the import-time version floor. A native standing
archive must already exist and match the current cut. Dirty/uninitialized
standing history, foreign scope or context, existing versions, replacement JSON,
expired previews and changed editor/read/history state refuse atomically.

The engine creates another private Session, retains the command-built native
snapshot, and runs the existing checkout/restore validation there. Its reply is
a new sealed preview. Only normal `agent.commitPreview` publishes it, with one
owned Undo and command-journal event. The append-only archive and reserved
version floor survive cut Undo; restore allocates the existing native next
version. Current sources, other sequences, catalog and pending-pointer rules
retain their existing checks. Reads and abandoned previews do not publish.

Existing native-era history commands and ordinary projects are unchanged. The
feature uses the existing essential native history representation; it adds no
project schema or upstream format version. The app must independently verify
retained legacy bytes, conform record edges under the approved export rule and
compare the entire native result before approving this preview. Unsupported
source, metadata, select-follow or history profiles remain planned. Default OFF;
only synthetic fixtures are used for development. Credit @1nspired.
