"""Explicit, hash-pinned installation of optional local camera files."""
import argparse
import hashlib
import io
from pathlib import Path
import tarfile
import urllib.request

TASKS = {
    "face_landmarker": "64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff",
    "hand_landmarker": "fbc2a30080c3c557093b5ddfc334698132eb341044ccee322ccf8bcf3607cde1",
    "pose_landmarker_lite": "59929e1d1ee95287735ddd833b19cf4ac46d29bc7afddbbf6753c459690d574a",
}
VERSION = "0.10.21"
BUNDLE = "343736570f433c0100ffc360dbe70f09cc502a5fc573f5cd95954692edc9cfde"


def get(url, checksum):
    with urllib.request.urlopen(url, timeout=60) as response:
        data = response.read(32 << 20)
    if hashlib.sha256(data).hexdigest() != checksum:
        raise ValueError(f"Unexpected SHA-256 for {url}")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    root = parser.parse_args().directory
    npm = "https://registry.npmjs.org/@mediapipe/tasks-vision/-/"
    bundle = get(npm + f"tasks-vision-{VERSION}.tgz", BUNDLE)
    files = {}
    with tarfile.open(fileobj=io.BytesIO(bundle), mode="r:gz") as archive:
        names = ["vision_bundle.mjs"]
        for kind in ["vision_wasm_internal", "vision_wasm_nosimd_internal"]:
            names.extend([f"wasm/{kind}.js", f"wasm/{kind}.wasm"])
        for name in names:
            files[name] = archive.extractfile("package/" + name).read()
    for task, checksum in TASKS.items():
        group = task.removesuffix("_lite")
        url = f"https://storage.googleapis.com/mediapipe-models/{group}/{task}/float16/1/{task}.task"
        files[task + ".task"] = get(url, checksum)
    for name, data in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if path.exists():
            if path.read_bytes() != data:
                raise FileExistsError(f"Choose a fresh directory instead of replacing {path}")
        else:
            with path.open("xb") as output:
                output.write(data)
    print(f"Verified {len(files)} tracking files in {root}")


if __name__ == "__main__":
    main()
