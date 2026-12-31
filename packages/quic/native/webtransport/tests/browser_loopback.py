"""Opt-in real Chromium WebTransport integration. Uses an ephemeral local CA
in a disposable NSS database; never disables certificate verification and
never modifies the developer's usual browser profile or system trust store.
On Linux the HTTPS page uses the local CA. Other hosts supply just the
blank page from a Playwright route, without adding trust roots. Chromium QUIC does not add local root trust,
so the WebTransport fixture pins the exact short-lived leaf using the standard
serverCertificateHashes option and verifies a different pin fails.
Requires openssl, certutil, Python playwright and a system Chromium.
"""
import argparse
import http.server
import hashlib
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import time



class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        data = b"<!doctype html><meta charset=utf-8><title>WebTransport test</title>"
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *_):
        pass


def run(*args, cwd=None):
    subprocess.run(args, cwd=cwd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def trust_fixture(root: Path, browser_trust=True):
    run("openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-days", "2", "-subj", "/CN=Disposable Carrot WebTransport CA",
        "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign",
        "-keyout", "ca.key", "-out", "ca.pem", cwd=root)
    run("openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
        "-nodes", "-subj", "/CN=localhost", "-keyout", "server.key", "-out", "server.csr", cwd=root)
    (root / "leaf.ext").write_text(
        "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
        "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n",
        encoding="ascii",
    )
    run("openssl", "x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key",
        "-CAcreateserial", "-days", "1", "-extfile", "leaf.ext", "-out", "server.pem", cwd=root)
    if browser_trust:
        db = root / ".pki" / "nssdb"
        db.mkdir(parents=True)
        run("certutil", "-N", "--empty-password", "-d", f"sql:{db}")
        run("certutil", "-A", "-d", f"sql:{db}", "-n", "Disposable Carrot WebTransport CA",
            "-t", "C,,", "-i", str(root / "ca.pem"))


def origin_server(root):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(root / "server.pem", root / "server.key")
    server.socket = ctx.wrap_socket(server.socket, server_side=True)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, f"https://localhost:{server.server_port}"


JS = """async ({url, ticket, hash}) => {
  const wait = (task, what) => Promise.race([task, new Promise((_, no) => setTimeout(() => no(Error('timeout '+what)), 10000))]);
  const enc = new TextEncoder(), dec = new TextDecoder();
  const wt = new WebTransport(url + '?ticket=' + ticket, {serverCertificateHashes:[{algorithm:'sha-256',value:new Uint8Array(hash)}]});
  await wait(wt.ready, 'ready');
  async function gather(stream) {
    const reader = stream.getReader(); let chunks = [];
    for (;;) {
      const {value, done} = await reader.read();
      if (done) break;
      chunks.push(value);
    }
    const size = chunks.reduce((n,x)=>n+x.length,0), bytes = new Uint8Array(size);
    let at = 0;
    for (const chunk of chunks) { bytes.set(chunk,at); at += chunk.length; }
    return bytes;
  }
  const bidi = await wait(wt.createBidirectionalStream(), 'bidi open');
  const reply = gather(bidi.readable);
  const writer = bidi.writable.getWriter();
  const source = new Uint8Array(100000);
  for (let i=0;i<source.length;i++) source[i]=(i*29+17)%251;
  for (let i=0;i<source.length;i+=10000) await wait(writer.write(source.slice(i,i+10000)), 'ordered write');
  await wait(writer.close(), 'bidi FIN');
  const echoed = await wait(reply, 'bidi echo');
  if (echoed.length!==source.length || !source.every((v,i)=>echoed[i]===v)) throw Error('ordered echo differs');

  const incoming = wt.incomingUnidirectionalStreams.getReader();
  const uni = await wait(wt.createUnidirectionalStream(), 'uni open');
  const uw=uni.getWriter();
  await wait(uw.write(enc.encode('one-way from browser')), 'uni write');
  await wait(uw.close(), 'uni FIN');
  const incomingStream = (await wait(incoming.read(), 'server uni')).value;
  const uniReply=dec.decode(await wait(gather(incomingStream), 'server uni read'));
  if (uniReply!=='one-way from browser') throw Error('server uni differs');
  incoming.releaseLock();

  const dreader=wt.datagrams.readable.getReader(), dwriter=wt.datagrams.writable.getWriter();
  await wait(dwriter.write(enc.encode('latest state')), 'datagram write');
  const packet = dec.decode((await wait(dreader.read(), 'datagram read')).value);
  if (packet!=='latest state') throw Error('datagram differs');
  const inboundBi = wt.incomingBidirectionalStreams.getReader();
  await wait(dwriter.write(enc.encode('open-bidi')), 'server-initiated bidi request');
  const serverBi = (await wait(inboundBi.read(), 'server bidi')).value;
  const serverBiReply = gather(serverBi.readable);
  const serverBiWriter = serverBi.writable.getWriter();
  await wait(serverBiWriter.write(enc.encode('browser reply')), 'server bidi reply');
  await wait(serverBiWriter.close(), 'server bidi FIN');
  const serverBidi = dec.decode(await wait(serverBiReply, 'server bidi echo'));
  if (serverBidi !== 'server ready:browser reply') throw Error('server-initiated bidi differs');
  inboundBi.releaseLock();
  dwriter.releaseLock(); dreader.releaseLock();
  wt.close({closeCode:0,reason:'fixture done'});
  await wait(wt.closed, 'close');
  return {orderedBytes:echoed.length, uniReply, serverBidi, datagram:packet, secureContext:isSecureContext};
}"""
FLEET = """async ({url, hash}) => {
  const wait = (task, what) => Promise.race([task, new Promise((_, no) => setTimeout(() => no(Error('timeout '+what)), 10000))]);
  const sockets = [];
  const connect = () => {
    const wt = new WebTransport(url + '?ticket=carrot-test', {serverCertificateHashes:[
      {algorithm:'sha-256', value:new Uint8Array(hash)}]});
    wt.closed.catch(()=>{});
    return wt;
  };
  const enc = new TextEncoder(), dec = new TextDecoder();
  const exchange = async (wt, i) => {
    const started = performance.now();
    const text = 'seat-' + i;
    const stream = await wt.createBidirectionalStream();
    const reader = stream.readable.getReader(), writer = stream.writable.getWriter();
    await writer.write(enc.encode(text));
    await writer.close();
    let received = '';
    for (;;) {
      const {done, value} = await reader.read();
      if (done) break;
      received += dec.decode(value);
    }
    if (received !== text) throw Error('stream mismatch ' + i);
    const input = wt.datagrams.readable.getReader(), output = wt.datagrams.writable.getWriter();
    const result = input.read();
    for (let attempt = 0; attempt < 10; ++attempt) {
      await output.write(enc.encode(text));
      const d = await Promise.race([result, new Promise(r=>setTimeout(r, 150))]);
      if (d) {
        if (d.done || dec.decode(d.value) !== text) throw Error('datagram mismatch ' + i);
        return performance.now() - started;
      }
    }
    throw Error('datagram lost ' + i);
  };
  try {
    for (let i=0; i<200; i+=10) {
      const batch = Array.from({length:10}, connect);
      sockets.push(...batch);
      await wait(Promise.all(batch.map(w=>w.ready)), 'admission ' + i);
    }
    const extra = connect();
    sockets.push(extra);
    const refused = await wait(extra.ready.then(()=>false,()=>true), 'seat 201');
    if (!refused) throw Error('seat 201 admitted');
    sockets.pop();
    const times = await wait(Promise.all(sockets.map(exchange)), 'mixed echoes');
    times.sort((a,b)=>a-b);
    const retired = sockets.pop();
    retired.close();
    await wait(retired.closed, 'release');
    const next = connect();
    sockets.push(next);
    await wait(next.ready, 'readmission');
    await wait(exchange(next, 201), 'replacement echo');
    return {seats:times.length, refused, reclaimed:true, p99ms:times[197], maxms:times[199]};
  } finally {
    for (const wt of sockets) wt.close();
  }
}"""
REJECT = """async ({url,ticket,hash}) => {
  const wt=new WebTransport(url+'?ticket='+ticket,{serverCertificateHashes:[{algorithm:'sha-256',value:new Uint8Array(hash)}]});
  wt.closed.catch(()=>{});
  return await Promise.race([wt.ready.then(()=>{wt.close();return false},()=>true),
     new Promise((_,reject)=>setTimeout(()=>reject(Error('admission timeout')),10000))])
}"""


def main():
    from playwright.sync_api import sync_playwright

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--provider", required=True, type=Path)
    parser.add_argument("--server", required=True, type=Path)
    parser.add_argument("--chromium", default=shutil.which("chromium"))
    options = parser.parse_args()
    provider = options.provider.resolve()
    program = options.server.resolve()
    assert provider.exists() and program.exists() and options.chromium
    with tempfile.TemporaryDirectory(prefix="carrot-wt-") as home:
        root = Path(home)
        use_nss = sys.platform == "linux"
        trust_fixture(root, browser_trust=use_nss)
        site, origin = origin_server(root)
        wrong_site, wrong_origin = origin_server(root)
        ready = root / "port"
        stop = root / "stop"
        log = root / "server.log"
        with log.open("wb") as output:
            process = subprocess.Popen([str(program), str(provider), str(root/"server.pem"), str(root/"server.key"),
                                         origin, str(ready), str(stop)], stdout=output, stderr=subprocess.STDOUT,
                                       env=dict(os.environ, CARROT_TEST_FLEET="1"))
            try:
                for _ in range(500):
                    if ready.exists() or process.poll() is not None:
                        break
                    time.sleep(.02)
                assert ready.exists(), log.read_text(errors="replace")
                url = f"https://127.0.0.1:{int(ready.read_text())}/game"
                # Chromium requires publicly-rooted CA trust for QUIC. Local
                # test certificates use the standard WebTransport hash option,
                # not an ignore-certificate-errors browser flag. This proves
                # that only the exact short-lived fixture leaf is accepted.
                der = subprocess.check_output(["openssl","x509","-in",str(root/"server.pem"),"-outform","DER"])
                cert_hash = list(hashlib.sha256(der).digest())
                bad_hash = cert_hash.copy()
                bad_hash[0] ^= 0x80
                with sync_playwright() as pw:
                    browser = pw.chromium.launch(executable_path=options.chromium, headless=True,
                        args=["--disable-dev-shm-usage", "--no-proxy-server"],
                        env={**os.environ, "HOME": home, "XDG_CONFIG_HOME": str(root/".config"),
                             "XDG_CACHE_HOME": str(root/".cache")})
                    def origin_page(url):
                        page = browser.new_page(ignore_https_errors=False)
                        if not use_nss:
                            # Only the blank document is synthetic. The QUIC endpoint
                            # uses a separate host and port and always verifies its pin.
                            page.context.grant_permissions(["local-network-access"], origin=url)
                            page.route(url + "/", lambda route: route.fulfill(
                                content_type="text/html", body="<!doctype html><title>WebTransport test</title>"))
                        return page

                    page = origin_page(origin)
                    page.goto(origin, wait_until="load")
                    assert page.evaluate("isSecureContext")
                    print("secure page origin:", page.url, flush=True)
                    assert page.evaluate(REJECT, {"url": url, "ticket": "carrot-test", "hash": bad_hash}), "incorrect certificate hash accepted"
                    print("incorrect leaf certificate hash rejected", flush=True)
                    assert page.evaluate(REJECT, {"url": url, "ticket": "incorrect", "hash": cert_hash}), "bad admission ticket accepted"
                    print("wrong ticket rejected", flush=True)
                    rejected = origin_page(wrong_origin)
                    rejected.goto(wrong_origin)
                    assert rejected.evaluate(REJECT, {"url":url,"ticket":"carrot-test","hash":cert_hash}), "wrong origin accepted"
                    print("wrong origin rejected", flush=True)
                    result = page.evaluate(JS, {"url":url,"ticket":"carrot-test","hash":cert_hash})
                    print("actual browser WebTransport:", result, flush=True)
                    assert result["orderedBytes"] == 100000 and result["secureContext"]
                    fleet = page.evaluate(FLEET, {"url": url, "hash": cert_hash})
                    print("browser fleet:", fleet, flush=True)
                    assert fleet["seats"] == 200 and fleet["refused"] and fleet["reclaimed"]
                    browser.close()
            finally:
                stop.touch()
                try:
                    code = process.wait(10)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    raise AssertionError("provider failed bounded lifecycle shutdown")
                finally:
                    site.shutdown()
                    wrong_site.shutdown()
                assert code == 0, log.read_text(errors="replace")


if __name__ == "__main__":
    main()
