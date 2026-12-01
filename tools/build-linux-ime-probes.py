"""Compile the Linux display probes against the editor's locked dependency graph."""

import json
import subprocess
import sys
from collections import defaultdict
from pathlib import Path


def build_probes(messages, destination):
    root = Path(__file__).resolve().parent
    libraries = defaultdict(set)
    search_dirs = set()
    native_search = set()
    for line in messages:
        if not line.startswith("{"):
            continue
        artifact = json.loads(line)
        if artifact["reason"] == "build-script-executed":
            native_search.update(artifact["linked_paths"])
        if artifact["reason"] != "compiler-artifact":
            continue
        for filename in artifact["filenames"]:
            path = Path(filename)
            if path.suffix in {".rlib", ".rmeta", ".so", ".dylib"}:
                search_dirs.add(path.parent)
            if path.suffix == ".rlib":
                libraries[artifact["target"]["name"]].add(path)

    search = [f"-Ldependency={path}" for path in sorted(search_dirs)] + [f"-L{path}" for path in sorted(native_search)]
    for crate in ("egui_winit", "eframe", "wayland_client", "wayland_protocols", "wayland_protocols_misc", "winit"):
        for path in sorted(libraries[crate]):
            print(f"rlib.{crate}.file={path.name}", flush=True)
        print(f"rlib.{crate}.count={len(libraries[crate])}", flush=True)

    for probe, crates in [
        ("ime-adapter-probe", ["egui_winit"]),
        ("wayland-ime-capabilities", ["wayland_client"]),
        ("native-ime-probe", ["eframe", "wayland_client", "wayland_protocols_misc"]),
    ]:
        externs = []
        for crate in crates:
            if len(libraries[crate]) != 1:
                raise SystemExit(f"Expected one {crate} rlib in the editor build, found {len(libraries[crate])}")
            path, = libraries[crate]
            if probe == "native-ime-probe":
                print(f"native-rlib.{crate}.file={path.name}", flush=True)
            externs.extend(["--extern", f"{crate}={path}"])
        subprocess.run(["rustc", "--edition=2021", "--crate-name", "soul2d_" + probe.replace("-", "_"),
                        root / f"{probe}.rs", *externs, *search, "-o", destination / probe], check=True)


if __name__ == "__main__":
    build_probes(sys.stdin, Path(sys.argv[1]))
