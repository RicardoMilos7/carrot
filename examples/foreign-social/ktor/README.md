# Ktor CIO + Carrot feed

This uses Ktor CIO **3.3.3** on loopback. Ktor owns the HTTP loop, routing,
and bounded in-memory feed. The verified Maven dependencies come from
`carrot fetch`. Each create operation calls the same typed annotated Carrot
domain function as the other hosts, using a generated Kotlin client.
JNI is not involved, and Ktor's suspend routing DSL is not
called through the generated Maven subset.

Use an installed JDK **21**, Kotlin compiler **2.2.21**, a compiler built from
this branch, and Python 3.11+ for the smoke runner. The runner reports Maven
preparation, Carrot export generation/build, and Kotlin host build independently.

```sh
python3 examples/foreign-social/ktor/check.py --carrot /absolute/path/to/carrot \
  --java-home /absolute/path/to/jdk-21 \
  --kotlin-home /absolute/path/to/kotlin-2.2.21 --work-dir /tmp/carrot-ktor
```

Repeat with `--offline` to exercise the exact prior lock and local JAR cache.
The first run uses public Maven downloads; no Gradle project, compiler plugin
from a dependency, install script, or billing is needed. The compiler plugin
used to compile this application is the serializer bundled in the explicitly
installed Kotlin toolchain. Some Central uploads lack SHA-256 sidecars.
The example uses reviewed digests from
[Flathub's Cryptomator dependency manifest](https://github.com/flathub/org.cryptomator.Cryptomator/blob/master/maven-dependencies.yaml)
(SLF4J), [Tor Browser's build lock](https://archives.seul.org/tor/cvs/Mar-2026/msg00124.html)
(Kotlin standard library, serialization, and annotations), and the checksum of
the annotations 13.0 JAR distributed with Kotlin. The Typesafe Config JAR
uses the [IntelliJ Bazel dependency pin](https://android.googlesource.com/platform/tools/idea/%2B/7af791590659831aec3ced10c6a7369317f391dd/lib/MODULE.bazel#7734);
its POM, Kotlin reflection's POM, and Jansi and its parent POM were checked
against identical bytes on Maven Central and Google Mirror. Kotlin reflection's
JAR also matches the Kotlin compiler distribution's bundled JAR. Carrot
checks these before use rather than weakening verification.

The smoke verifies `GET /health`, empty/feed list, with valid Unicode
`POST /posts` returning 201, rejection of an empty author and overlong UTF-8
body, and preservation of the accepted post.

## Verification and timings

On Linux x86-64 with JDK 21.0.13.1 and Kotlin 2.2.21, the example passed
against a local mirror of the published Maven artifacts. For a vetted local
mirror, add `--repository /path/to/maven-mirror` on both runs. The timings
exclude downloading and verifying the mirror's initial contents.

| Stage | Fresh work directory | Locked offline replay |
| --- | ---: | ---: |
| Maven resolution and static bindings | 1.932 s | 0.823 s |
| Carrot export generation | 0.032 s | 0.016 s |
| Carrot export runner build | 12.782 s | 0.032 s |
| Kotlin/Ktor host build | 5.449 s | 5.514 s |

Both runs passed the HTTP checks. The offline replay left the foreign lock
byte-identical; it contained 60 pinned CIO artifacts and 12 serialization
artifacts, including metadata. The Kotlin host was rebuilt both times.
