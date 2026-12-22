## 2026-12-22 · Strong blurs are computed on a reduced copy

A Gaussian computed tap by tap costs about twelve visits per pixel for every pixel of its strength
(two passes of six). At strength 64 that is 770 visits a pixel: a 3-megapixel photo went over the
operation's work limit, so the strongest blurs were refused on ordinary photos, in explicit runs
too.

- **Up to strength 4 nothing changes.** The exact Gaussian is cheap there (at most 25 taps a pass)
  and its results stay byte for byte what they were.
- **Above it the image is reduced by half the strength, blurred there and enlarged.** Averaging
  down and enlarging are B-splines and the small Gaussian between them is chosen so that the three
  spreads add up to the one asked for. The result is within two levels of the true
  Gaussian, the tolerance the GPU is already held to, and every strength now fits a 16.7-megapixel image. A
  stronger blur is a cheaper one.
- **This is a new version of the reference** ([`image-actions.md`](../image-actions.md), version
  2), not a faster route some machines take: the CPU and GPU compute the same steps, and the
  setting alone picks them. A result already recorded is kept until its card runs again; it may
  then differ by a few levels: at most five, beside a hard edge between black and white, where the
  tap-by-tap Gaussian stopped at three sigmas and was the one further off.
- **Bokeh, motion, radial and bilateral blurs are unchanged.** Their sample counts are settings.

The alternatives: a stack of box blurs is cheap but visibly square at small counts and needs
running sums that don't fit the GPU's stages; a mip chain is only right at powers of two and shows
its grid as the strength changes. The two B-splines spread light the same wherever a pixel falls in
its block, so neither a grid nor a jump shows while the slider moves.
