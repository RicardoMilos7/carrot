# FastAPI social feed with Carrot

The example uses a locked Python environment produced by Carrot, not pip or a
system site-packages directory. It exercises both directions:

1. A Carrot app imports the PyPI binding for `fastapi.encoders` and calls the real
   `jsonable_encoder` on a Unicode string.
2. An isolated FastAPI/Uvicorn process calls the shared `#[python]` Carrot
   `make_post` function through a generated, typed client. FastAPI owns the
   stateful ASGI objects; the process bridge passes values, not Python objects.

On Linux x86-64 glibc with installed CPython 3.12.16 and the new Carrot compiler:

```sh
python3 examples/foreign-social/check_fastapi.py \
    --carrot /absolute/path/to/carrot \
    --python /absolute/path/to/python3.12 \
    --work-dir /path/to/empty/work-directory
```

Append `--offline` to replay the same pins from the same directory without
fetching. The smoke check sends requests only to an ephemeral loopback port and
checks the empty feed, Unicode post creation, UTF-8 byte limit errors, and
preserved feed contents after rejected writes. It is an in-memory localhost
example, not a deployment recipe.

Observed in one Linux x86-64 run of the resolver, code generator, Carrot
compiler, and server: Python export generation **0.064 s**, Carrot export
runner build **7.732 s**, Carrot probe build from existing verified wheels
**7.709 s**, and Carrot → FastAPI probe **0.590 s**. Fetching/isolating FastAPI's
nine-wheel graph took **138.501 s** with one verified wheel already warm; a
separate cold Uvicorn graph took **39.201 s**. Network wait was included in
these fetch timings, not in compiler timings. The script prints separate
figures for each phase when you rerun it.
