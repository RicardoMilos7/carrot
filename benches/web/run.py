"""Measures the web frameworks in this folder against each other. See README.md.

    python run.py                       every framework, three rounds, writes results.json
    python run.py -o out.json --seconds 2 --rounds 1 turnip axum
"""

import argparse, http.client, json, os, platform, shutil, socket, subprocess, sys, time
from datetime import date
from pathlib import Path

import psutil

HERE = Path(__file__).resolve().parent
EXE = ".exe" if os.name == "nt" else ""
VENV = HERE / "fastapi/.venv" / ("Scripts" if os.name == "nt" else "bin")
PORT = 18900
ORDER = json.dumps({
    "email": "ana@example.com",
    "note": "Leave it at the door",
    "items": [{"sku": f"SKU-{n}", "quantity": n, "price_cents": 1999} for n in range(1, 6)],
})
BAD = [ORDER.replace("ana@example.com", "nobody"), ORDER.replace('"quantity": 3', '"quantity": 300'), ORDER.replace("SKU-2", "")]
ROUTES = {
    "plaintext": ("GET", "/api/plaintext", None),
    "json": ("GET", "/api/json", None),
    "order": ("POST", "/api/users/42/orders", ORDER),
}
LARAVEL = {"APP_ENV": "production", "APP_DEBUG": "false", "APP_KEY": "base64:" + "A" * 43 + "=", "SERVER_PORT": str(PORT),
           "APP_URL": f"http://127.0.0.1:{PORT}"}

# id: (name, language, command, extra environment)
APPS = {
    "turnip": ("Turnip", "Carrot", [f"turnip/turnip{EXE}"], {}),
    "turnip-default": ("Turnip, default middleware", "Carrot", [f"turnip/turnip{EXE}"], {"TURNIP_APP": "new"}),
    "actix": ("Actix Web", "Rust", [f"actix/target/release/bench-actix{EXE}"], {}),
    "axum": ("Axum", "Rust", [f"axum/target/release/bench-axum{EXE}"], {}),
    "laravel-rust": ("Laravel for Rust", "Rust", [f"laravel-rust/target/release/bench-laravel-rust{EXE}"], LARAVEL),
    "fiber": ("Fiber", "Go", [f"fiber/fiber{EXE}"], {}),
    "gin": ("Gin", "Go", [f"gin/gin{EXE}"], {}),
    "laravel-go": ("Laravel for Go", "Go", [f"laravel-go/laravel-go{EXE}"], LARAVEL),
    "aspnet": ("ASP.NET Core", "C#", [f"aspnet/bin/out/aspnet{EXE}"], {}),
    "spring": ("Spring Boot", "Java", ["java", "-jar", "spring/build/libs/bench-spring.jar"], {}),
    "elysia": ("Elysia", "TypeScript, Bun", ["bun", "elysia/server.ts"], {"NODE_ENV": "production"}),
    "fastify": ("Fastify", "JavaScript, Node", ["node", "fastify/server.mjs"], {"NODE_ENV": "production"}),
    "express": ("Express", "JavaScript, Node", ["node", "express/server.mjs"], {"NODE_ENV": "production"}),
    "fastapi": ("FastAPI", "Python", [str(VENV / f"uvicorn{EXE}"), "app:app", "--app-dir", "fastapi", "--host", "127.0.0.1",
                "--port", str(PORT), "--no-access-log", "--log-level", "warning", "--workers", "{workers}"], {}),
}


def request(method, path, body=None):
    conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=5)
    conn.request(method, path, body, {"Content-Type": "application/json", "Accept": "application/json"} if body else {})
    answer = conn.getresponse()
    return answer.status, answer.getheader("Content-Type") or "", answer.read()


def check(name):
    """Every framework must do the same work: the same answers, and a refusal of each bad order."""
    status, kind, body = request(*ROUTES["plaintext"])
    assert (status, body) == (200, b"Hello, World!") and "text/plain" in kind, (name, status, kind, body)
    status, kind, body = request(*ROUTES["json"])
    assert status == 200 and json.loads(body) == {"message": "Hello, World!"} and "json" in kind, (name, status, kind, body)
    status, kind, body = request(*ROUTES["order"])
    assert status == 200 and json.loads(body) == {"user_id": 42, "lines": 5, "total_cents": 1999 * 15}, (name, status, body)
    for bad in BAD:
        assert bad != ORDER
        status, _, body = request("POST", ROUTES["order"][1], bad)
        assert 400 <= status < 500, (name, "took a bad order", status, body)


def tree(proc):
    try:
        return [proc, *proc.children(recursive=True)]
    except psutil.Error:
        return []


def total(procs, read):
    out = 0
    for p in procs:
        try:
            out += read(p)
        except psutil.Error:
            pass
    return out


def memory(proc):
    return total(tree(proc), lambda p: p.memory_full_info().uss) / 2**20


def cpu(proc):
    return total(tree(proc), lambda p: sum(p.cpu_times()[:2]))


def start(key, server_cpus):
    _, _, command, extra = APPS[key]
    command = [part.format(workers=len(server_cpus)) for part in command]
    program = HERE / command[0]
    command[0] = str(program) if program.exists() else shutil.which(command[0])
    env = {**os.environ, "PORT": str(PORT), "TURNIP_SERVER__PORT": str(PORT), "WORKERS": str(len(server_cpus)), **extra}
    # A child starts with its parent's processors, so the server never runs on the load generator's.
    psutil.Process().cpu_affinity(server_cpus)
    began = time.perf_counter()
    proc = psutil.Popen(command, cwd=HERE, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    while True:
        try:
            # A short limit: Windows retries a refused connection for half a second, which would be counted.
            socket.create_connection(("127.0.0.1", PORT), timeout=0.02).close()
            if request(*ROUTES["plaintext"])[0] == 200:
                break
        except OSError:
            pass
        if proc.poll() is not None or time.perf_counter() - began > 60:
            stop(proc)
            sys.exit(f"{key} did not start")
        time.sleep(0.002)
    return proc, (time.perf_counter() - began) * 1000


def stop(proc):
    procs = tree(proc)
    for p in procs:
        try:
            p.kill()
        except psutil.Error:
            pass
    psutil.wait_procs(procs, timeout=10)


def load(oha, cpus, route, seconds, connections):
    method, path, body = ROUTES[route]
    command = [oha, "-z", f"{seconds}s", "-c", str(connections), "-m", method, "--no-tui", "--output-format", "json"]
    if body:
        command += ["-T", "application/json", "-H", "Accept: application/json", "-d", body]
    psutil.Process().cpu_affinity(cpus)
    out = subprocess.run([*command, f"http://127.0.0.1:{PORT}{path}"], capture_output=True, text=True, check=True).stdout
    return json.loads(out)


def measure(key, args, server_cpus, load_cpus):
    proc, started = start(key, server_cpus)
    try:
        check(key)
        time.sleep(0.5)
        row = {"startup_ms": started, "memory_idle_mb": memory(proc)}
        # All routes first: a just-in-time compiler is still working seconds after the first request.
        for route in ROUTES:
            load(args.oha, load_cpus, route, args.warmup, args.connections)
        for route in ROUTES:
            load(args.oha, load_cpus, route, 1, args.connections)
            before, clock = cpu(proc), time.perf_counter()
            result = load(args.oha, load_cpus, route, args.seconds, args.connections)
            used = (cpu(proc) - before) / (time.perf_counter() - clock)
            codes = result["statusCodeDistribution"]
            assert set(codes) == {"200"}, (key, route, codes)
            row[route] = {
                "rps": codes["200"] / result["summary"]["total"],
                "p50_ms": result["latencyPercentiles"]["p50"] * 1000,
                "p99_ms": result["latencyPercentiles"]["p99"] * 1000,
                "cpus_used": used,
            }
        row["memory_load_mb"] = memory(proc)
        return row
    finally:
        stop(proc)


def quiet():
    """Waits, at most two minutes, until the rest of the machine is quiet."""
    for _ in range(20):
        if psutil.cpu_percent(1.5) < 12:
            return
    print("the machine is busy; the results are less reliable", file=sys.stderr)


def best(rows):
    """The best round of each route, and the lowest memory and start. Other programs only ever slow a round down."""
    out = {route: max((r[route] for r in rows), key=lambda x: x["rps"]) for route in ROUTES}
    out.update({k: min(r[k] for r in rows) for k in rows[0] if k not in ROUTES})
    out["rounds"] = {route: [round(r[route]["rps"]) for r in rows] for route in ROUTES}
    return json.loads(json.dumps(out), parse_float=lambda x: round(float(x), 3))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("apps", nargs="*", help=f"any of: {' '.join(APPS)}")
    parser.add_argument("-o", "--output", default=str(HERE / "results.json"))
    parser.add_argument("--oha", default=shutil.which("oha"), help="the load generator (cargo install oha)")
    parser.add_argument("--seconds", type=float, default=5)
    parser.add_argument("--warmup", type=float, default=3)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--connections", type=int, default=64)
    parser.add_argument("--server-cpus", type=int, default=6, help="logical processors of the server; the rest make the load")
    args = parser.parse_args()
    if not args.oha:
        sys.exit("oha was not found: cargo install oha, or --oha <path>")
    keys = args.apps or list(APPS)
    every = list(range(psutil.cpu_count()))
    server_cpus, load_cpus = every[: args.server_cpus], every[args.server_cpus :]
    rows = {key: [] for key in keys}
    for turn in range(args.rounds):
        # Each round starts elsewhere in the list, so a warming machine does not favour one framework.
        shift = turn * len(keys) // args.rounds
        for key in keys[shift:] + keys[:shift]:
            quiet()
            row = measure(key, args, server_cpus, load_cpus)
            rows[key].append(row)
            print(turn + 1, key.ljust(15), *(f"{r} {row[r]['rps']:>9,.0f}/s p99 {row[r]['p99_ms']:.2f} cpu {row[r]['cpus_used']:.1f}" for r in ROUTES),
                  f"mem {row['memory_load_mb']:.0f} MB start {row['startup_ms']:.0f} ms", flush=True)
    frameworks = []
    for key in keys:
        name, language, _, _ = APPS[key]
        frameworks.append({"id": key, "name": name, "language": language, **best(rows[key])})
    report = {
        "date": date.today().isoformat(),
        "system": f"{platform.system()} {platform.release()}",
        "server_cpus": len(server_cpus),
        "load_cpus": len(load_cpus),
        "connections": args.connections,
        "seconds": args.seconds,
        "rounds": args.rounds,
        "frameworks": frameworks,
    }
    Path(args.output).write_text(json.dumps(report, indent=1) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
