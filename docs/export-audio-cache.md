# Export-owned audio processing state

An export's measuring passes, stored-mix fallback and delivery are one logical
consumer. Their stateful clip effects and mixer inserts must not take a chain
from another export or playback stream just because the project-local clip ids
or mixer signatures match.

`AudioOut` owns an `AudioRenderCache`. Its forwarding source provider delegates
media lookup unchanged and supplies the cache through the optional
`SourceProvider::audio_cache` method. That provider already follows nested
sequences and Rayon track inputs, so no thread-local assumption or process-wide
cache clearing is needed. Cache lifetime follows the export, including rewind
and delivery. Existing capacity/continuation/preroll rules are unchanged.

Providers without a cache retain the prior global clip/mixer cache. The ordinary
live renderer default, interpolation, source clocks, gain laws, DSP algorithms,
parameters, block grid and limits do not change. This piece does not claim to
solve every live consumer's cache-sharing issue or change project serialization,
Poema extension versions, leases, editor commands, UI or dependencies.

The new original synthetic fixtures (by @1nspired) give two native projects the
same ids and metadata but different actual source audio. Interleaved exports
must match an independently isolated instance bit-for-bit; silent input cannot
acquire the other source's reverb. Both clip FX and parallel mixer inserts are
tested. Mono/stereo measuring, rewind, prime-sized pulls, cached delivery,
cannot-create and truncated-store fallback preserve bit identity. Every earlier
loudness-store assertion is retained unchanged.

Qualification records, the same new tests on unchanged main and actual native
control proofs are reported in the paired PRs and Poema's Step 2 log. No old
failure is waived solely because a related main test or a new unit test failed.
