"""Normally trusted native QUIC/TLS client versus the Carrot provider example.
Separate processes; rejects an unknown CA, wrong origin, wrong path/ticket.
The same temporary CA is reused by the real Chromium test."""
import argparse
import os
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import sys
import tempfile
import time

# Direct execution must not dirty this official package's checksum.
sys.dont_write_bytecode = True
from browser_loopback import trust_fixture


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--provider", required=True, type=Path)
    p.add_argument("--server", required=True, type=Path)
    p.add_argument("--client", required=True, type=Path)
    a = p.parse_args()
    provider, server, client = [str(x.resolve()) for x in (a.provider,a.server,a.client)]
    with tempfile.TemporaryDirectory(prefix="carrot-wt-native-") as tmp:
        root=Path(tmp)
        # Native test trusts CA through rustls RootCertStore; NSS is used only
        # by the browser fixture and never affects this native verification.
        trust_fixture(root, browser_trust=False)
        ready, stop, log = root/"port", root/"stop", root/"log"
        origin="https://localhost:8443"
        with log.open("wb") as output:
            process=subprocess.Popen([server,provider,str(root/"server.pem"),str(root/"server.key"),origin,str(ready),str(stop)],
                                      stdout=output, stderr=subprocess.STDOUT)
            try:
                for _ in range(500):
                    if ready.exists() or process.poll() is not None: break
                    time.sleep(.02)
                assert ready.exists(), log.read_text(errors="replace")
                url=f"https://127.0.0.1:{int(ready.read_text())}"
                ca=str(root/"ca.pem")
                checks=[
                    ("untrusted",url+"/game?ticket=carrot-test",origin,"reject"),
                    (ca,url+"/bad?ticket=carrot-test",origin,"reject"),
                    (ca,url+"/game?ticket=carrot-test","https://localhost:8444","reject"),
                    (ca,url+"/game?ticket=bad",origin,"reject"),
                    (ca,url+"/game?ticket=carrot-test",origin,"accept"),
                ]
                for args in checks:
                    subprocess.run([client,*args],check=True,timeout=20)
                # The example sets eight simultaneous sessions. Hold exactly
                # eight real authenticated QUIC connections, then require a
                # ninth attempt to be refused. No thread per admitted peer.
                def threads():
                    status = Path(f"/proc/{process.pid}/status")
                    if not status.exists():
                        return None
                    return int(next(line.split()[1] for line in status.read_text().splitlines() if line.startswith("Threads:")))
                # Rejected/half-negotiated handshakes deliberately occupy a
                # permit until their bounded eight-second cleanup completes.
                # Start the saturation check after that independent phase.
                time.sleep(8.5)
                idle = threads()
                holders = []
                pool = ThreadPoolExecutor(max_workers=8)
                try:
                    for _ in range(8):
                        holders.append(subprocess.Popen([client,ca,url+"/game?ticket=carrot-test",origin,"hold"],stdout=subprocess.PIPE,text=True))
                    futures = [pool.submit(h.stdout.readline) for h in holders]
                    for future in futures:
                        assert "holding admitted session" in future.result(timeout=12)
                    loaded = threads()
                    if idle is not None and loaded is not None:
                        assert loaded <= idle+2, (idle,loaded)
                    subprocess.run([client,ca,url+"/game?ticket=carrot-test",origin,"reject"],check=True,timeout=10)
                    print(f"eight authenticated connections held, ninth refused; threads idle={idle}, loaded={loaded}",flush=True)
                finally:
                    # Stop every holder before joining blocked stdout readers.
                    # A timed-out admission otherwise waits in the executor's
                    # context manager before it ever reaches process cleanup.
                    for h in holders:
                        if h.poll() is None: h.terminate()
                    for h in holders:
                        try: h.wait(timeout=10)
                        except subprocess.TimeoutExpired:
                            h.kill()
                            h.wait()
                    pool.shutdown(wait=True, cancel_futures=True)
                    for h in holders:
                        if h.stdout is not None: h.stdout.close()
            finally:
                stop.touch()
                try: code=process.wait(10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise AssertionError("secure provider shutdown exceeded ten seconds")
                assert code == 0, log.read_text(errors="replace")

        ready.unlink()
        stop.unlink()
        with log.open("wb") as output:
            process = subprocess.Popen(
                [server, provider, str(root/"server.pem"), str(root/"server.key"), origin, str(ready), str(stop)],
                stdout=output, stderr=subprocess.STDOUT, env=dict(os.environ, CARROT_TEST_FLEET="1"))
            try:
                for _ in range(500):
                    if (ready.exists() and ready.stat().st_size) or process.poll() is not None:
                        break
                    time.sleep(.02)
                assert ready.exists(), log.read_text(errors="replace")
                url = f"https://127.0.0.1:{int(ready.read_text())}/game?ticket=carrot-test"
                with subprocess.Popen([client, ca, url, origin, "fleet"]) as probe:
                    deadline = time.monotonic() + 50
                    try:
                        import psutil
                        peer = psutil.Process(process.pid)
                    except ImportError:
                        peer = None
                    rss = threads = 0
                    while probe.poll() is None and time.monotonic() < deadline:
                        if peer and process.poll() is None:
                            rss = max(rss, peer.memory_info().rss)
                            threads = max(threads, peer.num_threads())
                        time.sleep(.025)
                    if probe.poll() is None:
                        probe.kill()
                    assert probe.wait() == 0, log.read_text(errors="replace")
                    if peer:
                        print(f"fleet server peak sampled RSS={rss} bytes threads={threads} cpu={peer.cpu_times()}")
                    else:
                        print("fleet resource sampling unavailable (install psutil)")
            finally:
                stop.touch()
                try:
                    code = process.wait(10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise
                assert code == 0, log.read_text(errors="replace")

if __name__=="__main__":
    main()
