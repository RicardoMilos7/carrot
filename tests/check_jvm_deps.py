#!/usr/bin/env python3
"""Offline Java 21/Kotlin 2.2 Maven registry and generated bridge smoke."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
from zipfile import ZipFile

from foreign.lsp_probe import verify_callable

ROOT = Path(__file__).resolve().parents[1]
JAVA = """
package sample;
import java.nio.file.Files;
import java.nio.file.Path;
public final class Api {
  static {
    String marker = System.getenv("FIXTURE_INITIALIZED");
    if (marker != null) {
      try { Files.writeString(Path.of(marker), "runtime only"); }
      catch (java.io.IOException error) { throw new ExceptionInInitializerError(error); }
    }
  }

  public static byte[] echoBytes(byte[] value) { return value; }
  public static final long VERSION = 42;
  public static Long optional(Long value) { return value; }
  public static void noResult() {}
  public static String greet(String text) { return "hello " + text; }
  public static int failing() { throw new IllegalStateException("fixture"); }
  public static int overload(int a) { return a; }
  public static long overload(long a) { return a; }
  public static java.util.Map<String,java.util.List<Long>> map(java.util.Map<String,java.util.List<Long>> x) {
    return x;
  }
  public static java.util.Map<Integer,String> nonStringKeys() { return java.util.Map.of(); }
  public static Bean echoBean(Bean bean) { return bean; }
}
"""
BEAN = """
package sample;
public final class Bean {
  static {
    String marker = System.getenv("FIXTURE_INITIALIZED");
    if (marker != null) {
      try { java.nio.file.Files.writeString(java.nio.file.Path.of(marker), "runtime only"); }
      catch (java.io.IOException error) { throw new ExceptionInInitializerError(error); }
    }
  }

  private String name;
  private long count;
  private boolean enabled;
  public Bean() {}
  public String getName() { return name; }
  public void setName(String name) { this.name = name; }
  public long getCount() { return count; }
  public void setCount(long count) { this.count = count; }
  public boolean isEnabled() { return enabled; }
  public void setEnabled(boolean enabled) { this.enabled = enabled; }
}
"""
KOTLIN = """
package sample
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlin.coroutines.suspendCoroutine
object Tools {
    fun reverse(value: String): String = value.reversed()
}
enum class Color { RED, GREEN }
@JvmRecord
data class Entry(val author: String, val id: Long)
fun bump(input: Entry): Entry = input.copy(id = input.id + 1)
fun nextColor(input: Color): Color = if (input == Color.RED) Color.GREEN else Color.RED
fun doubleExact(n: Long): Long = n * 2
fun reverseNumbers(items: List<Long?>): List<Long?> = items.reversed()
fun echoUnicode(items: List<String>): List<String> = items
fun optionalText(value: String?): String? = value?.uppercase()
fun exactList(numbers: List<Long>): List<Long> = numbers
@JvmRecord
data class NullableEntry(val title: String?)
fun echoNullableEntry(entry: NullableEntry): NullableEntry = entry
data class Profile(val caption: String?, val details: Bean, val tags: List<String>)
fun changeProfile(profile: Profile): Profile {
    profile.details.count += 1
    return profile.copy(caption = profile.caption?.uppercase())
}
class Counter(var value: Long) : AutoCloseable {
    fun add(delta: Long): Long {
        require(delta >= 0)
        value = Math.addExact(value, delta)
        return value
    }
    fun sleepThenRead(milliseconds: Long): Long {
        Thread.sleep(milliseconds)
        return value
    }
    override fun close() {
        val marker = System.getenv("FIXTURE_COUNTER_CLOSED") ?: return
        java.nio.file.Files.writeString(java.nio.file.Path.of(marker), "$value\\n",
            java.nio.file.StandardOpenOption.CREATE, java.nio.file.StandardOpenOption.APPEND)
    }
}
suspend fun asyncExact(value: Long): Long = suspendCoroutine { continuation ->
    Thread { Thread.sleep(20); continuation.resume(value + 1) }.start()
}
suspend fun asyncNullable(present: Boolean): String? = if (present) "🥕" else null
suspend fun asyncUnit() {}
suspend fun asyncFailure(): Long = suspendCoroutine { continuation ->
    Thread { continuation.resumeWithException(IllegalStateException("async fixture")) }.start()
}
"""
MAIN = """
use sample
use std.time.Duration

priv fn require(condition: bool) {
    if !condition { panic("Maven binding fixture assertion failed") }
}

fn smoke(): Result<()> {
    require(sample.api_version()? == 42)
    require(sample.api_greet("Ari 🥕\\0")? == "hello Ari 🥕\\0")
    let missing: Option<i64> = Option.None
    let exact: Option<i64> = Option.Some(9007199254740993)
    require(sample.api_optional(missing)? == missing)
    require(sample.api_optional(exact)? == exact)
    require(sample.double_exact(4503599627370497)? == 9007199254740994)
    let values = sample.reverse_numbers(List<Option<i64>>.from([exact, missing]))?
    require(values.len() == 2 && values[0] == missing && values[1] == exact)
    let unicode = sample.echo_unicode(List<String>.from([String.from("🥕\\0"), String.from("café")]))?
    require(unicode.len() == 2 && unicode[0] == "🥕\\0" && unicode[1] == "café")
    let blank: Option<String> = Option.None
    require(sample.optional_text(blank)?.is_none())
    require(sample.optional_text(Option.Some(String.from("café")))?.unwrap() == "CAFÉ")
    let numbers = sample.exact_list(List<i64>.from([9007199254740993, 5]))?
    require(numbers[0] == 9007199254740993)
    let absent = sample.echo_nullable_entry(sample.JvmNullableEntry { title: Option.None })?
    require(absent.title.is_none())
    let bean = sample.api_echo_bean(sample.JvmBean { count: 9007199254740993, enabled: true, name: String.from("café 🥕") })?
    require(bean.count == 9007199254740993 && bean.enabled && bean.name == "café 🥕")
    let profile = sample.change_profile(sample.JvmProfile {
        caption: Option.Some(String.from("café")),
        details: bean,
        tags: List<String>.from([String.from("🥕")]),
    })?
    require(profile.caption.unwrap() == "CAFÉ" && profile.details.count == 9007199254740994)
    require(profile.tags[0] == "🥕")
    let key = String.from("🌱")
    let mut groups = Map<String, List<Option<i64>>>.new()
    groups.insert(key.clone(), values)
    let bridged = sample.api_map(groups)?
    let result = bridged.get(&key).unwrap()
    require(result.len() == 2 && result[0] == missing && result[1] == exact)
    require(sample.tools_reverse("carrot")? == "torrac")
    require(sample.next_color(sample.JvmColor.RED)? == sample.JvmColor.GREEN)
    let entry = sample.bump(sample.JvmEntry { author: String.from("Ari 🥕"), id: 9007199254740993 })?
    require(entry.author == "Ari 🥕" && entry.id == 9007199254740994)
    let bytes = sample.api_echo_bytes(List<u8>.from([0, 128, 255]))?
    require(bytes.len() == 3 && bytes[0] == 0 && bytes[1] == 128 && bytes[2] == 255)
    sample.api_no_result()?
    let failure = sample.api_failing().unwrap_err()
    require(failure.is<sample.JvmCallError>())
    require(sample.async_exact(9007199254740993)? == 9007199254740994)
    require(sample.async_nullable(false)?.is_none())
    require(sample.async_nullable(true)?.unwrap() == "🥕")
    sample.async_unit()?
    require(sample.async_failure().unwrap_err().is<sample.JvmCallError>())
    let mut scoped = sample.open_session(Duration.from_secs(10))?
    let mut other = sample.open_session(Duration.from_secs(10))?
    let mut counter = sample.JvmCounter.open(&mut scoped, 40)?
    require(counter.add(&mut scoped, 2)? == 42)
    require(counter.add(&mut scoped, -1).is_err())
    require(counter.get_value(&mut scoped)? == 42)
    require(counter.get_value(&mut other).is_err())
    counter.close(&mut scoped)?
    counter.close(&mut scoped)?
    require(counter.get_value(&mut scoped).is_err())
    let remaining = sample.JvmCounter.open(&mut scoped, 100)?
    remaining.set_value(&mut scoped, 41)?
    scoped.close()?
    scoped.close()?
    require(remaining.get_value(&mut scoped).is_err())
    other.close()?
    let mut timed = sample.open_session(Duration.from_secs(2))?
    let timed_value = sample.JvmCounter.open(&mut timed, 5)?
    require(timed_value.sleep_then_read(&mut timed, 5000).is_err())
    require(timed_value.get_value(&mut timed).is_err())
    print("Maven bridge OK\\n")
    Result.Ok(())
}

fn main(): Result<()> { smoke() }

test "generated Maven JVM binding" {
    smoke()?
}
"""


def write_pin(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    path.with_suffix(path.suffix + ".sha256").write_text(hashlib.sha256(data).hexdigest())


def check(options, directory):
    base = Path(directory)
    source = base / "src"
    source.mkdir()
    compiled = base / "classes"
    compiled.mkdir()
    env = os.environ | {
        "CARROT_HOME": str(base / "carrot-home"),
        "CARROT_JAVA_HOME": str(options.jdk),
        "CARROT_KOTLIN_HOME": str(options.kotlinc.parent.parent),
        "JAVA_HOME": str(options.jdk),
        "CARROT_PACKAGES": str(ROOT / "packages"),
        "FIXTURE_INITIALIZED": str(base / "initialized"),
        "FIXTURE_COUNTER_CLOSED": str(base / "closed-counters"),
    }

    def run(*cmd, expect=None, overrides=None, timeout=600):
        p = subprocess.run(cmd, check=False, cwd=base, env=env | (overrides or {}), text=True, capture_output=True,
                           timeout=timeout)
        log = p.stdout + p.stderr
        if expect is None:
            assert p.returncode == 0, (cmd, log)
        else:
            assert p.returncode != 0 and expect in log, (cmd, expect, log)
        return log

    def carrot(*cmd, **kwargs):
        return run(options.carrot, *cmd, **kwargs)

    exe = ".exe" if os.name == "nt" else ""
    javac = options.jdk / "bin" / f"javac{exe}"
    jar_tool = options.jdk / "bin" / f"jar{exe}"
    java_file = base / "Api.java"
    bean_file = base / "Bean.java"
    kotlin_file = base / "Fixture.kt"
    java_file.write_text(JAVA, encoding="utf-8")
    bean_file.write_text(BEAN, encoding="utf-8")
    kotlin_file.write_text(KOTLIN, encoding="utf-8")
    run(javac, "--release", "21", "-d", compiled, java_file, bean_file)
    # Include Kotlin's own stdlib in the fixture JAR. The build downloads no compiler or artifacts.
    kotlin_jar = base / "kotlin-fixture.jar"
    kotlin_cmd = [options.kotlinc]
    if options.kotlinc.suffix.lower() in {".bat", ".cmd"}:
        # Windows script launch implicitly uses cmd.exe, which would interpret metacharacters
        # in a project path. Invoke the installed compiler's JVM entry point directly instead.
        kotlin_home = options.kotlinc.parent.parent
        kotlin_cmd = [options.jdk / "bin/java.exe", f"-Dkotlin.home={kotlin_home}", "-cp",
                      str(kotlin_home / "lib/*"), "org.jetbrains.kotlin.cli.jvm.K2JVMCompiler"]
    run(*kotlin_cmd, "-jvm-target", "21", "-classpath", compiled, "-include-runtime", "-d", kotlin_jar, kotlin_file)
    run(jar_tool, "--update", "--file", kotlin_jar, "-C", compiled, "sample/Api.class",
        "-C", compiled, "sample/Bean.class")
    # jar --list emits all entry names, not just class names. Keep a known Unicode entry
    # so a redirected Windows JDK using the native output code page fails this fetch.
    with ZipFile(kotlin_jar, "a") as fixture:
        fixture.writestr("META-INF/carrot-café-雪.txt", b"UTF-8 listing fixture\n")

    repository = base / "mirror space #1% café"
    mirror = repository / "sample/example/1.0"
    jar = mirror / "example-1.0.jar"
    write_pin(jar, kotlin_jar.read_bytes())
    write_pin(mirror / "example-1.0.pom", b"<project><version>1.0</version></project>")
    manifest = base / "carrot.toml"
    initial = '''
[package]
name = "maven_fixture"
version = "0.1.0"
edition = "2027"

[foreign.maven]
sample = { package = "sample:example", version = "1.0", repository = "FIXTURE_MIRROR_URL", classes = ["sample.Api", "sample.Bean", "sample.Color", "sample.Counter", "sample.Entry", "sample.FixtureKt", "sample.NullableEntry", "sample.Profile", "sample.Tools"], beans = ["sample.Bean"], objects = ["sample.Counter"], jdk = "21" }
'''
    initial = initial.replace("FIXTURE_MIRROR_URL", repository.as_uri())
    manifest.write_text(initial)
    (source / "main.ct").write_text(MAIN, encoding="utf-8")

    carrot("fetch", "--offline")
    lock_path = base / "carrot.foreign.lock"
    lock_bytes = lock_path.read_bytes()
    [(group_alias, rows)] = [(g["alias"], g["artifacts"]) for g in json.loads(lock_bytes)["groups"]]
    assert group_alias == "sample" and len(rows) == 2
    assert {row["package"].split("@")[-1] for row in rows} == {"jar", "pom"}
    # The ordinary Carrot lock is independent of the foreign registry lock.
    # Let the first source check create the ordinary lock for implicit runtime packages.
    carrot("check", ".", "--offline")
    assert lock_path.read_bytes() == lock_bytes
    carrot("check", ".", "--offline", "--locked")
    unavailable = repository.rename(base / "registry-unavailable-to-editor")
    try:
        verify_callable(options.carrot, base, env, alias="sample", call="sample.api_greet(", name="api_greet",
                        types=(": str", "Result<String>"), docs="JVM API:")
    finally:
        unavailable.rename(repository)
    assert not (base / "initialized").exists()
    outputs = list((base / "target").rglob("maven-api.txt"))
    assert outputs and "asyncExact" in outputs[0].read_text()
    carrot("build", ".", "--offline", "--locked")
    assert not (base / "initialized").exists()
    adapter = next((base / "target").rglob("maven-adapter.jar"))
    adapter_bytes = adapter.read_bytes()

    # A same-size object must not sneak an unknown key in place of a nullable field.
    [index_path] = list((base / "target/carrot/foreign/v1").glob("*/index.json"))
    [entry] = [row for row in json.loads(index_path.read_bytes())["modules"] if row["alias"] == "sample"]
    binding = (index_path.parent / entry["file"]).read_text(encoding="utf-8")
    profile = binding.split("fn change_profile(", 1)[1].split("\n}", 1)[0]
    operation = re.search(r'"(op_[0-9]+)"', profile).group(1)
    malformed = base / "malformed-value.json"
    reply = base / "malformed-reply.json"
    malformed.write_text(json.dumps({"arg0": {"other": None, "tags": [],
                                             "details": {"count": 5, "enabled": True, "name": "test"}}}))
    run(options.jdk / "bin" / f"java{exe}", "-jar", adapter, operation, malformed, reply)
    outcome = json.loads(reply.read_bytes())
    assert outcome["success"] is None
    assert outcome["failure"]["type_name"] == "java.lang.IllegalArgumentException"
    assert "missing record field: caption" in outcome["failure"]["description"]
    assert not (base / "initialized").exists()

    assert "Maven bridge OK" in carrot("run", ".", "--offline", "--locked")
    assert (base / "initialized").read_text() == "runtime only"
    assert (base / "closed-counters").read_text().splitlines() == ["42", "41"]
    assert "1 passed" in carrot("test", ".", "--offline", "--locked")
    adapter.unlink()
    carrot("build", ".", "--offline", "--locked")
    assert adapter_bytes == adapter.read_bytes()
    assert lock_bytes == lock_path.read_bytes()

    carrot("fetch", "--offline", "--locked", overrides={"CARROT_JAVA_HOME": str(base / "absent")}, expect="JDK")
    manifest.write_text(initial.replace('beans = ["sample.Bean"]', 'beans = ["sample.Counter"]'))
    carrot("fetch", "--offline", expect="requires a public zero-argument constructor")
    manifest.write_text(initial.replace('version = "1.0"', 'version = "2.0-SNAPSHOT"'))
    carrot("fetch", "--offline", expect="exact release")
    manifest.write_text(initial)

    cached_jar = next((base / "target/carrot/foreign/v1/artifacts/maven").glob("*.jar"))
    cached_jar.write_bytes(b"corrupted")
    carrot("fetch", "--offline", "--locked", expect="SHA-256 mismatch")
    assert lock_path.read_bytes() == lock_bytes
    print("PASS offline Maven, deterministic bindings, JVM transport, and fail-closed lock integrity")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--carrot", required=True, type=lambda s: Path(s).resolve())
    parser.add_argument("--jdk", required=True, type=lambda s: Path(s).resolve())
    parser.add_argument("--kotlinc", required=True, type=lambda s: Path(s).resolve())
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="carrot-maven-") as directory:
        check(options, directory)


if __name__ == "__main__":
    main()
