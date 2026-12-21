# color

Binary64 sRGB, linear-light RGB, HSL, HSV, CIE XYZ, CIE Lab and OKLab with
straight alpha. XYZ and Lab consistently use the D65 sRGB reference white;
this Lab is not CSS `lab()` (D50). Matrix and transfer conversions do not
clip colors until conversion to 8-bit RGBA. HSL/HSV and palette helpers are
intended for normalized in-gamut sRGB. Hue is in degrees.

`parse_css` supports all CSS named sRGB colors, transparent, 3/4/6/8-digit
hex, and literal `rgb`/`rgba` and `hsl`/`hsla` in legacy comma or modern
space-separated notation. It is not a CSS stylesheet evaluator: variables,
relative colors, wide-gamut syntaxes and dynamic mix expressions are out
of scope. Numeric CSS channel values are clamped to their display ranges.

`contrast` reports the WCAG relative-luminance ratio only for opaque colors;
composite against a known background before comparing translucent colors.
`mix` interpolates RGB in linear light and alpha independently. Lighten,
darken and evenly spaced hue palettes use HSL, not a perceptual gamut mapper.

Verification: `carrot test packages/color` covers the [CSS Color 4](https://www.w3.org/TR/css-color-4/) sRGB transfer and reference matrix
controls, Lab/OKLab and hue-space round trips, CSS parsing and the [WCAG
contrast formula](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html).
