# Offline raster MBTiles experiment (#1921)

This example reads explicit local SQLite archives; it does not fetch tiles, open a service account,
or interpret a tile's attribution as HTML. Input archives should be locally trusted. The sample
supports standard PNG and JPEG metadata, not vector tiles, and expects a coordinate index in real
archives. Public coordinates use XYZ while the archive stores TMS rows.

The reader distinguishes missing rows, duplicate coordinates, wrong raster signatures, and
compressed tiles larger than 2 MiB. Database errors are kept separate. An image consumer must
still decode the bytes with bounded dimensions and must preserve the archive's attribution.
Run `carrot test` from this directory (requires the system SQLite development linker library)
to check the synthetic fixture.

## Pan and zoom

From the example directory, generate the synthetic archive and open it:

```sh
python3 make_fixture.py /tmp/radish-map.mbtiles
carrot run -- /tmp/radish-map.mbtiles
```

The six buttons navigate one tile at a time (zoom chooses the northwest child, then
the compass buttons pan). The map shows the XYZ address above the raster and
retains source attribution below it. The optional second argument renders a
deterministic software capture after zooming in and panning southeast:

```sh
carrot run -- /tmp/radish-map.mbtiles /tmp/radish-map.png
```

The sample deliberately keeps just one decoded image, at most 1,024 × 1,024
and four MiB, and uses no network, vector styles, online basemap or persistent
tile cache. The test data is synthetic, not a geographical source.

![Headless Radish capture at XYZ 1/1/1 on the synthetic SQLite archive](https://raw.githubusercontent.com/RicardoMilos7/carrot/813c5bed34f7d8696f8850588175f5534f73d4c8/packages/radish/examples/offline-map/preview.png)
