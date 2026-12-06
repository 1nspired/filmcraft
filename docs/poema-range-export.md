# Poema range export clock

The normal movie writer keeps its upstream 1000-unit clock. Only an explicit
`poemaExactPresentation: true` H264 request on a sequence bearing
`poema.editorial.v1` uses a checked least common multiple of the encoder's
video timescale and the output audio sample rate. Its movie edit list can
then express every frame and sample without millisecond truncation. An
unrepresentable clock returns an error rather than choosing a rounded clock.

This is export metadata. It adds no project field, extension version, renderer
mode, schema migration or dependency change. The upstream format and ordinary
export defaults stay unchanged. The real H264/AAC mux regression uses our own
generated red/tone fixture and checks actual edit durations at 24, 23.976 and
59.94, alongside ordinary files retaining the upstream clock.

For exactly one frame, the Poema chapter publisher asks for FilmCraft's existing
intra-only H264 setting. A configured B-frame delay on that one-frame stream
otherwise creates an edit list that trims its only picture to zero duration.
No source or sequence clock is moved, and the ordinary encoder is unchanged.

For these explicitly requested deliveries, the muxer caps AAC packet presentation durations at
the actual PCM sample range plus the encoder's existing priming. The last
coded block can contain padding; that padding does not extend the movie. The
PCM, encoder, compressed block contents and first-sample origin stay unchanged.
Ordinary exports and existing Poema preview requests retain their upstream
clocks and packet durations. The option defaults OFF, is omitted from ordinary
serialized settings, and refuses other formats or an unmanaged sequence before
creating output. A real one-frame
range at each rate proves the audio edit, media and container duration against
independently computed absolute sample edges, alongside the ordinary path.
