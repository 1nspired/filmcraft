# Ticketed named-sequence rendering

`agent.renderSequence` accepts `{token, sequence, export}`. The token is the
ordinary foreground project read ticket; the target must already be a sequence
in that captured project. The export requires `wait:true`, a new absolute output
file in a canonical existing directory, and no nested `export.sequence` target.
All ordinary FilmCraft export settings remain the existing engine interface.

The engine makes a separate reader Session with the captured immutable Project,
media and preferences. Only that reader selects the requested sequence. The live
foreground, tabs, Project, revision, history and command journal do not change.
Reads do not invalidate another pending agent plan. Unknown/stale/foreign scope
and replacement/asynchronous/relative/retarget requests refuse before output.
`agent.renderCurrent` retains its active-only envelope and refusal contract.

This supplies the scoped primitive for Poema's explicit preview request. It
does not enable background rendering, a film backend, or a second writer. The
host must validate its owner/media/work volume and keep preview caches bound to
the captured native graph and Session. A cached legacy preview is never proof
of the current native cut. App-side completion and frontend/audio consumers
need their own complete actual-native fixture proof before being advertised.

No project field, extension/schema version, craft-libs dependency, file lease or
platform policy changes. Existing MIT/Apache notices and attribution remain.
New engine tests use the existing original generated demo and their own text
files. They prove isolated named scope, guarded invalid outputs and retention of
actual editor changes; positive encoded output is proved against original
synthetic frame/audio sources by the paired host integration. Suite results
belong in the PR after qualification; no result is claimed by this document.
