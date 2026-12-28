#!/usr/bin/env bash
# Exports INP files and loads them with nijilive, a reader that shares no code with Soul2D.
#
#   git clone https://github.com/nijigenerate/nijilive /path/to/nijilive
#   ./tools/build-rust-core.sh --locked
#   ./tools/verify-inp-nijilive.sh /path/to/nijilive [model.inx ...]
#
# Without a model it uses one made from res/logo_256.png. Needs dub and ldc2; dub fetches nijilive's own dependencies.
# It checks that the file loads with every Part, not that nijilive draws it the same way.
set -euo pipefail

[ $# -ge 1 ] || { sed -n '2,9s/^# \{0,1\}//p' "$0" >&2; exit 2; }
root="$(cd "$(dirname "$0")/.." && pwd)"
core="${SOUL2D_CORE:-$root/out/rust/debug/soul2d-core}"
nijilive="$(cd "$1" && pwd)"
shift
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/reader/source" "$work/images"
cat > "$work/reader/dub.sdl" <<EOF
name "readmodel"
targetType "executable"
dependency "nijilive" path="$nijilive"
subConfiguration "nijilive" "queue-backend"
versions "InDoesRender" "UseQueueBackend"
EOF
cat > "$work/reader/source/app.d" <<'EOF'
import std.algorithm : count;
import std.stdio;
import nijilive;
import nijilive.core.nodes.composite.projectable : Projectable;

void main(string[] args) {
    inInit(() => 0.0);
    auto puppet = inLoadPuppet(args[1]);
    // Composites and masks are Parts to nijilive, and nodes of their own to Soul2D.
    writeln(puppet.getAllParts().count!(p => cast(Projectable) p is null && cast(Mask) p is null));
}
EOF
(cd "$work/reader" && dub build --quiet --compiler=ldc2 >&2)

if [ $# -eq 0 ]; then
    cp "$root/res/logo_256.png" "$work/images/logo.png"
    "$core" convert "$work/images/" "$work/logo.inx" >/dev/null
    set -- "$work/logo.inx"
fi
for model in "$@"; do
    inp="$work/export.inp"
    rm -f "$inp"
    "$core" convert "$model" "$inp" >/dev/null
    want="$("$core" validate "$inp" --report |
        python3 -I -c 'import json,sys; t=json.load(sys.stdin)["counts"]["types"]; print(t.get("Part", 0) + t.get("AnimatedPart", 0))')"
    got="$("$work/reader/readmodel" "$inp" | tail -n 1)" || { echo "FAIL $model: nijilive does not load the INP" >&2; exit 1; }
    [ "$got" = "$want" ] || { echo "FAIL $model: nijilive has $got Parts, Soul2D $want" >&2; exit 1; }
    echo "PASS $model: $got Parts"
done
