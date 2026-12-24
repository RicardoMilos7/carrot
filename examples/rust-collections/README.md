# Rust collections from Carrot

A direct crates.io example, with no handwritten Rust facade. This calls the
published smallvec 1.15.1, slab 0.4.12 and either 1.18.0 libraries through generated typed
Carrot bindings. The example uses explicit, finite Rust instantiations with
an ordinary array argument, resolves a trait's associated element type in the
array implementation, and retains the Rust collection's actual semantics.

- The small vector starts with eight inline elements. Pushing a ninth spills
  into Rust's heap. The borrowed output slice becomes a separate Carrot List,
  which is deliberately independent of later Rust-side mutations.
- The slab allocates keys, returns Option values through ordinary method syntax,
  releases a vacant slot, and reuses its key.
- A concrete generic Either exposes distinct payload constructors and consuming
  accessors. Both scalar and owned String payloads cross as ordinary Carrot
  types; testing each wrong variant returns None without leaking the owner.

Run from this directory:

```sh
carrot fetch --locked
carrot run --locked --offline
carrot run --release --locked --offline
```

The example lock contains the tested Linux host group; initialize an additional
native host group by running `carrot fetch` before using locked/offline mode.
On Linux these commands print exactly:

```text
smallvec: PASS
slab: PASS
either: PASS
```

To add the same packages to a fresh Carrot 2027 project, pin Rust 1.100.0 in
the manifest and run:

```sh
carrot add smallvec --foreign crates --version '=1.15.1' --foreign-option 'instantiate=["type ByteVec = SmallVec::<[u8; 8]> { new, push, pop, len, capacity, spilled, reserve, truncate, clear, remove, from_slice, as_slice }"]'
carrot add slab --foreign crates --version '=0.4.12' --foreign-option 'instantiate=["type Slots = Slab::<i32> { new, insert, remove, contains, get, len, clear, capacity }"]'
carrot add either --foreign crates --version '=1.18.0' --foreign-option 'instantiate=["type Packet = Either::<u8, String> { is_left, is_right, left, right }"]'
```

A successful add prepares generated types, methods and source maps immediately.
The Rust compiler validates the concrete implementation, including its type
bounds. A missing or ambiguous associated type is not guessed.
