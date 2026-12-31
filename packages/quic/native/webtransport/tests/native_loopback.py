"""Normally trusted native QUIC/TLS client versus the Carrot provider example.
Separate processes; rejects an unknown CA, wrong origin, wrong path/ticket.
The same temporary CA is reused by the real Chromium test."""
import argparse
from pathlib import Path
import subprocess
import tempfile
import time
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
            finally:
                stop.touch()
                try: code=process.wait(10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise AssertionError("secure provider shutdown exceeded ten seconds")
                assert code == 0, log.read_text(errors="replace")

if __name__=="__main__":
    main()
