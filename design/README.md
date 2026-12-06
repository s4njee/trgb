# trgb design tokens

`tokens.json` is the Blackbird design token file copied unchanged. The available
local file contains the dark design and console palette, not a second light
design. `light.tokens.json` adapts the light palette Blackbird uses in its GPUI
app (mkit's `LIGHT`) to these semantic roles and keeps trgb's amber accent.
The darker amber ink remains readable on light backgrounds.

`scripts/gen_tokens.py` maps the roles used by the app to Rust constants. It
derives the heat-alarm tint from the error colour and aliases the chart grid
to the subtle border token.
