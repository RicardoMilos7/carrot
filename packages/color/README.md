# color

Binary64 sRGB, linear-light RGB, HSL, HSV, CIE XYZ, CIE Lab and OKLab with
straight alpha. XYZ and Lab consistently use the D65 sRGB reference white;
this Lab is not CSS `lab()` (D50). Matrix and transfer conversions do not
clip colors until conversion to 8-bit RGBA. HSL/HSV and palette helpers are
intended for normalized in-gamut sRGB. Hue is in degrees.

`parse_css` supports named sRGB colors, transparent, 3/4/6/8-digit hex,
literal RGB/HSL in comma or space notation, and modern HWB, Lab/LCH,
OKLab/OKLCH, and `color()` with sRGB, linear sRGB, XYZ D65/D50, Display P3,
or linear Display P3. CSS Lab and XYZ D50 input are Bradford-adapted before
converting to sRGB. Out-of-gamut results from modern spaces keep their
extended sRGB coordinates; `to_rgba8()` clips by channel rather than
running a browser's perceptual gamut mapper. Variables, relative colors,
missing components, and dynamic mix expressions are out of scope.

`contrast` reports the WCAG relative-luminance ratio only for opaque colors;
for normalized sRGB layers, use `Srgb.over` to composite in linear light.
`contrast_on(foreground, background, canvas)` compares painted regions over
an opaque canvas. Both helpers reject non-normalized channels. Use the actual
rendered opaque colors with `contrast` when your renderer uses another
compositing space.
`mix` interpolates RGB in linear light and alpha independently. Lighten,
darken and evenly spaced hue palettes use HSL, not a perceptual gamut mapper.

Verification: `carrot test packages/color` covers the [CSS Color 4](https://www.w3.org/TR/css-color-4/) sRGB transfer and reference matrix
controls, Lab/OKLab and hue-space round trips, CSS parsing and the [WCAG
contrast formula](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html).
