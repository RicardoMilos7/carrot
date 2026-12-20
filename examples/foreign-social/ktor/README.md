# Ktor CIO + Carrot feed

This uses Ktor CIO **3.3.3** on loopback. Ktor owns the HTTP loop, routing,
and bounded in-memory feed. The verified Maven dependencies come from
`carrot fetch`. Each create operation calls the same typed annotated Carrot
domain function as the other hosts, using a generated Kotlin client.
The Cocoa/JNI bridge is not involved, and Ktor's suspend routing DSL is not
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
installed Kotlin toolchain. Some official SLF4J 2.0.17 uploads do not expose
Maven SHA-256 sidecars. The example pins hashes independently recorded in
[Flathub's Cryptomator dependency manifest](https://github.com/flathub/org.cryptomator.Cryptomator/blob/master/maven-dependencies.yaml);
Carrot checks these before use rather than weakening verification.

The smoke verifies `GET /health`, empty/feed list, with valid Unicode
`POST /posts` returning 201, rejection of an empty author and overlong UTF-8
body, and preservation of the accepted post.
