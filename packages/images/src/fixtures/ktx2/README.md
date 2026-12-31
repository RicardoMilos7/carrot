These are original procedural pixel fixtures, dedicated to the public domain
under [CC0 1.0](https://creativecommons.org/publicdomain/zero/1.0/). They don't
contain upstream sample art or programs.

Run `python3 generate.py /path/to/ktx` with Khronos KTX-Software 4.4.2 to recreate
them. The file names distinguish raw Vulkan RGBA/BGRA (including flipped
orientation and swizzle), lossless Zlib/Zstandard, and Basis ETC1S color /
UASTC data. For an independent entry point to the same reference codec,
`ktx transcode --target rgba8` produced the expected base-to-smallest mip
bytes stored in the matching `.rgba` files.
