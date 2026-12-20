"""Create fresh synthetic, public-domain raster tiles without downloading data."""
import sqlite3
import struct
import sys
import zlib
from pathlib import Path


def png(x, y):
    side = 96

    def chunk(tag, data):
        return (
            struct.pack(">I", len(data)) + tag + data
            + struct.pack(">I", zlib.crc32(tag + data))
        )

    pixels = bytearray()
    for row in range(side):
        pixels.append(0)
        for col in range(side):
            water = (col + x * 25 + (row - y * 40) ** 2 // 90) % 97 < 28
            road = (row + 2 * col + x * 7) % 43 < 2
            color = (78, 159, 180) if water else (136, 176, 120)
            if road and not water:
                color = (250, 231, 173)
            if x == 1 and y == 1 and (row - 51) ** 2 + (col - 50) ** 2 < 40:
                color = (209, 50, 81)
            pixels.extend(color)
    header = struct.pack(">IIBBBBB", side, side, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b"")
    )


def main(path):
    with path.open("xb"):
        pass
    with sqlite3.connect(path) as db:
        db.executescript(
            """
            CREATE TABLE metadata(name TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE tiles(zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER,
              tile_data BLOB NOT NULL, PRIMARY KEY (zoom_level, tile_column, tile_row));
            INSERT INTO metadata VALUES ('format','png'),
              ('attribution','Synthetic tiles · public domain'), ('name','Radish synthetic map');
            """
        )
        for z in range(2):
            for x in range(1 << z):
                for y in range(1 << z):
                    db.execute(
                        "INSERT INTO tiles VALUES (?, ?, ?, ?)",
                        (z, x, (1 << z) - 1 - y, png(x, y)),
                    )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: python3 make_fixture.py OUTPUT.mbtiles")
    main(Path(sys.argv[1]))
