"""Build the optional local Iki bridge from a verified subset of the upstream tree."""
import concurrent.futures
import hashlib
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
OUT = HERE.parents[1] / "out" / "iki"
REV = "6f620623076b0cd351f7f1e128f42ab1fbcd23e2"
DIGEST = "779d9d808ea0ff8b32021fc737a4461315f9f7638b2b37257823d220231dac07"
MODULES = {
    "editor/src/auto-rig": """arms bakes body chain checks context custom-parts drivers extra-animations
        eye-sets face-mesh fields forearm-bent forearm-pose generate grid hair-side-room hair head index
        layout legs mouth-shape mouth nod-layer patches profile projection rig-plan roles solve torso types""",
    "editor/src": "alpha-bbox animations layer-measure",
    "format/src": "animations index parameters part physics types validate-animations validate-primitives validate",
    "engine/src": "affine deform land math parameter-store warp warp-grid",
}


def download(name):
    url = f"https://raw.githubusercontent.com/zeikar/iki/{REV}/{name}"
    return subprocess.check_output(["curl", "-qfsS", "--max-time", "60", "--retry", "2", url])


def build(directory):
    names = sorted(f"packages/{root}/{m}.ts" for root, modules in MODULES.items() for m in modules.split())
    digest = hashlib.sha256()
    with concurrent.futures.ThreadPoolExecutor(6) as pool:
        for name, data in zip(names, pool.map(download, names)):
            digest.update(name.encode() + b"\0" + data + b"\0")
            path = directory / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    if digest.hexdigest() != DIGEST:
        raise SystemExit("Unexpected Iki sources")
    shutil.copy(HERE / "rig.mjs", directory)
    (directory / "tsconfig.json").write_text(
        '{"compilerOptions":{"paths":{"@ikijs/format":["./packages/format/src/index.ts"]}}}')
    subprocess.run(["bun", "build", "--no-install", "--target=node", "rig.mjs", "--outfile=iki.mjs"],
                   cwd=directory, check=True)
    shutil.copy(HERE / "LICENSE", OUT)
    (directory / "iki.mjs").replace(OUT / "iki.mjs")
    # A failed rebuild must not pair the new bridge with an obsolete detector.
    (OUT / "landmarks").unlink(missing_ok=True)
    if sys.platform == "darwin" and shutil.which("swiftc"):
        if subprocess.run(["swiftc", HERE / "landmarks.swift", "-o", directory / "landmarks"]).returncode == 0:
            (directory / "landmarks").replace(OUT / "landmarks")
            return
    print("PNG folder and PSD rigging ready. Vision helper not built (requires macOS and Swift).", file=sys.stderr)


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUT) as temp:
        build(Path(temp))
    print(f'export SOUL2D_IKI_DIR="{OUT}"')
