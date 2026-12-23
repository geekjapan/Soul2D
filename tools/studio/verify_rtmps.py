"""Verify the RTMPS publisher and both compressed tracks using a temporary local TLS peer."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import secrets
import select
import socket
import ssl
import subprocess
import tempfile
import time

HOST = "127.0.0.1"


def certificate(directory, name, subject):
    # Keep the trust root, server key and leaf private to this test.
    root = directory/(name+"-root.pem")
    ca_key = directory/(name+"-root.key")
    key = directory/(name+".key")
    request = directory/(name+".csr")
    cert = directory/(name+".crt")
    extensions = directory/(name+".ext")

    def openssl(*args):
        subprocess.run(["openssl", *args], check=True, timeout=15, capture_output=True)

    options = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes"]
    openssl("req", "-new", "-x509", *options, "-days", "1", "-subj", "/CN=Test root "+name,
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            "-out", root, "-keyout", ca_key)
    openssl("req", "-new", *options, "-subj", "/CN=studio.invalid", "-out", request, "-keyout", key)
    extensions.write_text(f"subjectAltName={subject}\nbasicConstraints=critical,CA:FALSE\n"
                          "keyUsage=critical,digitalSignature\nextendedKeyUsage=serverAuth\n", encoding="ascii")
    openssl("x509", "-req", "-in", request, "-CA", root, "-CAkey", ca_key, "-CAcreateserial", "-days", "1",
            "-sha256", "-extfile", extensions, "-out", cert)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_2
    context.load_cert_chain(cert, key)
    return context, root


def hashes(video):
    raw = subprocess.check_output(["ffmpeg", "-nostdin", "-v", "error", "-i", video, "-map", "0:v",
                                   "-map", "0:a", "-c", "copy", "-f", "streamhash", "-"], timeout=20)
    assert len(raw.splitlines()) == 2
    return raw


def receive(peer, dest):
    with socket.socket() as probe:
        probe.bind((HOST, 0))
        port = probe.getsockname()[1]
    args = ["ffmpeg", "-nostdin", "-v", "error", "-listen", "1", "-timeout", "20", "-analyzeduration", "500000",
            "-i", f"rtmp://{HOST}:{port}/live", "-map", "0:v", "-map", "0:a", "-c", "copy", dest]
    with subprocess.Popen(args, stderr=subprocess.DEVNULL) as receiver:
        try:
            for _ in range(200):
                try:
                    upstream = socket.create_connection((HOST, port), timeout=8)
                    break
                except ConnectionRefusedError:
                    time.sleep(.025)
            else:
                raise RuntimeError("Local RTMP receiver unavailable")
            with upstream:
                inputs = [peer, upstream]
                while True:
                    ready = [peer] if peer.pending() else select.select(inputs, [], [], 8)[0]
                    if not ready:
                        raise TimeoutError("Local RTMPS transfer stalled")
                    stream = ready[0]
                    block = stream.recv(65536)
                    if not block:
                        if stream is peer:
                            # With ragged EOF suppression disabled, this requires a TLS close notification.
                            # Likewise, let FFmpeg finish acknowledging the final data on the local leg.
                            upstream.shutdown(socket.SHUT_WR)
                            while upstream.recv(65536):
                                pass
                            break
                        inputs.remove(upstream)
                    else:
                        (upstream if stream is peer else peer).sendall(block)
            assert receiver.wait(timeout=10) == 0
        finally:
            if receiver.poll() is None:
                receiver.kill()


def publish(core, context, root, source, destination=None):
    key = secrets.token_hex(24)
    env = dict(os.environ, SSL_CERT_FILE=str(root))
    env.pop("SSL_CERT_DIR", None)
    with socket.socket() as listener, ThreadPoolExecutor(max_workers=1) as pool:
        listener.bind((HOST, 0))
        listener.listen(1)
        listener.settimeout(10)
        address = f"rtmps://{HOST}:{listener.getsockname()[1]}/live"
        header = json.dumps(dict(server=address, key=key, height=1080)).encode() + b"\n"
        # A single burst forces acknowledgements to overlap the last media packets.
        result = pool.submit(subprocess.run, [core, "--studio-publish"], input=header+source,
                             env=env, capture_output=True, timeout=35)
        with listener.accept()[0] as client:
            client.settimeout(10)
            try:
                peer = context.wrap_socket(client, server_side=True, suppress_ragged_eofs=False)
            except (ssl.SSLError, ConnectionResetError):
                if destination is not None:
                    raise
            else:
                with peer:
                    assert destination is not None, "Unexpected TLS peer acceptance"
                    receive(peer, destination)
        child = result.result()
    assert key.encode() not in child.stdout + child.stderr
    if destination is None:
        assert child.returncode == 3 and not child.stdout, "Expected certificate failure before publishing"
    else:
        assert child.returncode == 0, child.returncode
        counts = list(map(int, child.stdout.splitlines()))
        assert counts[-1] == len(source) and all(a < b for a, b in zip([0]+counts, counts))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True, help="Directory containing the built core")
    args = parser.parse_args()
    core = args.bin.resolve()/("soul2d-core.exe" if os.name == "nt" else "soul2d-core")
    assert core.is_file()
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        valid, ca = certificate(directory, "valid", "IP:"+HOST)
        wrong, other_ca = certificate(directory, "wrong", "DNS:studio.invalid")
        publish(core, valid, other_ca, b"")
        publish(core, wrong, other_ca, b"")
        original, received = directory/"original.flv", directory/"received.flv"
        subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=30",
                        "-f", "lavfi", "-i", "sine=frequency=400:sample_rate=48000", "-t", "4",
                        "-c:v", "libx264", "-preset", "ultrafast", "-threads", "2", "-b:v", "16000k",
                        "-g", "30", "-c:a", "aac", "-flvflags", "no_duration_filesize", original],
                       check=True, timeout=45)
        publish(core, valid, ca, original.read_bytes(), received)
        assert hashes(original) == hashes(received)
    print("PASS RTMPS trust, server identity, private key pipe, TLS close and both stream hashes")


if __name__ == "__main__":
    main()
