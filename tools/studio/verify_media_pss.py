"""Sample only Chromium descendants of one Linux verify_media invocation."""
import argparse
from contextlib import ExitStack
import json
from pathlib import Path
from statistics import linear_regression, median
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from verify_media_process import interruptions, owned_process


MINUTES = 60
WARMUP = 5
WINDOW = 5
GROWTH_MIB = 128
SLOPE_MIB_PER_MIN = 1
METRICS = ("Pss", "Pss_Anon")
CHROMIUM = {"chrome", "chromium", "chromium-browse", "chrome-headless", "headless_shell"}


class EvidenceError(ValueError):
    pass


def process(pid):
    name, fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)
    fields = fields.split()
    return name.split("(", 1)[1], fields[0], int(fields[1]), int(fields[19])


def chromium_tree(root):
    owned = {}
    visited = {root}
    pending = [root]
    while pending:
        parent = pending.pop()
        for task in Path(f"/proc/{parent}/task").iterdir():
            try:
                children = (task / "children").read_text().split()
            except FileNotFoundError:  # A thread can exit while listing its siblings.
                continue
            for child in map(int, children):
                if child in visited:
                    continue
                visited.add(child)
                try:
                    name, state, actual_parent, started = process(child)
                except FileNotFoundError:
                    continue
                if actual_parent != parent or state in ("Z", "X"):
                    continue
                if name in CHROMIUM:
                    owned[child] = started
                pending.append(child)
    return owned


def sample(root, cohort):
    owned = chromium_tree(root)
    if not owned:
        raise EvidenceError("no_chromium")
    if cohort is not None and owned != cohort:
        raise EvidenceError("chromium_cohort_changed")
    totals = dict.fromkeys(METRICS, 0)
    for pid, started in owned.items():
        values = {}
        for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
            key, _, fields = line.partition(":")
            if key in totals:
                number, unit = fields.split()
                if unit != "kB" or int(number) < 0:
                    raise EvidenceError("invalid_smaps")
                values[key] = int(number)
        if values.keys() != totals.keys():
            raise EvidenceError("missing_smaps")
        if process(pid)[3] != started:
            raise EvidenceError("chromium_identity_changed")
        for key in totals:
            totals[key] += values[key]
    if chromium_tree(root) != owned:
        raise EvidenceError("chromium_cohort_changed")
    return owned, {key: value / 1024 for key, value in totals.items()}


def verdict(rows, returncode, problems):
    if returncode != 0:
        return {"status": "fail", "reason": "verify_media_exit"}
    if problems or len(rows) != MINUTES:
        return {"status": "inconclusive", "reason": "incomplete_or_discontinuous_observation"}
    measures = {}
    for key in METRICS:
        values = [row[key] for row in rows[WARMUP:]]
        medians = [median(values[i:i + WINDOW]) for i in range(len(values) - WINDOW + 1)]
        low = medians[0]
        rise = 0
        for value in medians:
            low = min(low, value)
            rise = max(rise, value - low)
        slope = linear_regression([row["elapsed_s"] / 60 for row in rows[30:]], values[30 - WARMUP:]).slope
        measures[key] = {"maximum_rise_mib": rise, "late_slope_mib_per_min": slope}
    passed = all(metric["maximum_rise_mib"] <= GROWTH_MIB and metric["late_slope_mib_per_min"] <= SLOPE_MIB_PER_MIN
                 for metric in measures.values())
    return {"status": "pass" if passed else "fail", "metrics": measures}


def collect(child, publish):
    start = time.monotonic()
    rows, problems = [], {}
    cohort = None
    for minute in range(1, MINUTES + 1):
        due = start + minute * 60
        while (remaining := due - time.monotonic()) > 0 and child.poll() is None:
            time.sleep(min(remaining, 1))
        if child.poll() is not None:
            problems[minute] = "verify_media_ended_early"
            break
        try:
            elapsed = time.monotonic() - start
            if elapsed - minute * 60 > 5:
                raise EvidenceError("late_sample")
            cohort, point = sample(child.pid, cohort)
            if child.poll() is not None:
                raise EvidenceError("verify_media_ended_during_sample")
            rows.append(dict(minute=minute, elapsed_s=elapsed, processes=len(cohort), **point))
        except EvidenceError as error:
            problems[minute] = str(error)
        except (OSError, ValueError, IndexError):
            problems[minute] = "unreadable_process_evidence"
        publish({"status": "running", "samples": rows, "problems": problems})
    returncode = child.wait()
    final = dict(verdict(rows, returncode, problems), samples=rows, problems=problems, verify_media_exit=returncode)
    publish(final)
    return {"pass": 0, "fail": 1, "inconclusive": 2}[final["status"]]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="New numeric JSON checkpoint file")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if sys.platform != "linux" or len(args.command) < 2 or args.command[0] != "--":
        parser.error("Linux required. Supply -- followed by the verify_media command.")
    with args.output.open("x") as output:
        json.dump({"status": "starting"}, output)

    def publish(payload):
        with tempfile.NamedTemporaryFile("w", dir=args.output.parent, delete=False) as checkpoint:
            path = Path(checkpoint.name)
            try:
                json.dump(payload, checkpoint, indent=2)
                checkpoint.close()
                path.replace(args.output)
            finally:
                path.unlink(missing_ok=True)

    with interruptions(include_sigint=True) as protect, ExitStack() as stack:
        try:
            child = stack.enter_context(protect(owned_process(args.command[1:], stdout=subprocess.DEVNULL,
                                                              stderr=subprocess.DEVNULL, wait_for_group=True)))
        except OSError:
            publish({"status": "fail", "reason": "verify_media_start"})
            return 1
        return collect(child, publish)


if __name__ == "__main__":
    raise SystemExit(main())
