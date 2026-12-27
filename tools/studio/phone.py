"""Forward one iFacialMocap sender to a local Studio receiver. No camera frames."""
import argparse
import ipaddress
import json
import math
import socket

# https://www.ifacialmocap.com/for-developer/ (UDP sendDataVersion=v2).
START = b"iFacialMocap_sahuasouryya9218sauhuiayeta91555dy3719|sendDataVersion=v2"


def parse(packet):
    values = {}
    blend = {}
    for part in packet.decode().split("|"):
        if part.startswith(("=head#", "head#")):
            angles = part.split("#")[1].split(",")
            if len(angles) < 3:
                raise ValueError("Missing head angle")
            for name, angle in zip(("pitch", "yaw", "roll"), angles):
                values[name] = float(angle)/30
            values["pitch"] *= -1  # +X nods down.
        elif "&" in part:
            name, amount = part.split("&", 1)
            blend[name] = float(amount)/100
    if not values or not all(math.isfinite(v) for v in [*values.values(), *blend.values()]):
        raise ValueError("Invalid tracker data")
    for suffix in ("L", "R"):
        values["eye"+suffix] = 1-blend.get("eyeBlink_"+suffix, 0)
        values["brow"+suffix] = blend.get("browOuterUp_"+suffix, 0)-blend.get("browDown_"+suffix, 0)
    values["mouth"] = blend.get("jawOpen", 0)
    values["smile"] = sum(blend.get("mouthSmile_"+s, 0)-blend.get("mouthFrown_"+s, 0) for s in ("L", "R"))/2
    values["gazeX"] = blend.get("eyeLookOut_L", 0)-blend.get("eyeLookIn_L", 0)
    values["gazeY"] = blend.get("eyeLookUp_L", 0)-blend.get("eyeLookDown_L", 0)
    # signals.py limits the values. The desk needs the full head angle to subtract the neutral pose.
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phone", type=ipaddress.IPv4Address)
    parser.add_argument("--osc-port", type=int, required=True)
    parser.add_argument("--actor", type=int, choices=(0, 1), default=0)
    args = parser.parse_args()
    if not any(args.phone in ipaddress.IPv4Network(block) for block in
               ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.0/8")):
        parser.error("Use the tracker IPv4 address on your private network")
    peer = str(args.phone)
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as outgoing, socket.socket(
            socket.AF_INET, socket.SOCK_DGRAM) as incoming:
        outgoing.connect((peer, 49983))
        incoming.bind((outgoing.getsockname()[0], 49983))
        outgoing.send(START)
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as local:
            while True:
                packet, remote = incoming.recvfrom(8193)
                if len(packet) <= 8192 and remote[0] == peer:
                    try:
                        values = parse(packet)
                    except ValueError:
                        continue
                    local.sendto(json.dumps(dict(actor=args.actor, values=values)).encode(),
                                 ("127.0.0.1", args.osc_port))


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
