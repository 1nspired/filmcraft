# Initializing an imported picture layout

`poema.initializePictureLayout` establishes the existing `poema.frameLayout.v1`
representation and every picture's neutral contain fit in one Session edit.
Parameters are `baseWidth` and `baseHeight`. The active sequence must carry
verified Poema editorial settings, match that base canvas, and have no prior
layout or frame override. Every picture must be identified, unlocked and unposed,
with the complete fresh centred 100% Motion intrinsic, available square-pixel
uninterpreted media and the existing bounded dimensions. All clips are checked
before any fit is installed. Foreign Motion and repeated initialization refuse.

The command is registered for the same guarded agent batches as frame/pose
commands. It preserves clip identities, source/record clocks, carriers, audio,
editorial field presence and opaque metadata. One Undo restores the entire fresh
project; redo, the command journal and the existing file/history path retain it.
An ordinary project without Poema editorial metadata is refused.

This explicit initialization leaves existing `poema.setPictureFrame` and
`poema.reframePicture` no-op semantics unchanged. A caller can initialize a fresh
base, then set a saved override and apply poses in the same guarded batch. It
must not synthesize temporary poses or canvas changes to establish layout state.
There is no new persisted representation or schema version, no renderer change,
and no change to ordinary projects. A reader predating this command understands
the stored layout and Motion already; the host proof opens the generated file
with the previously qualified native pin.

Fixtures are original synthetic sources by @1nspired, with no client media.
