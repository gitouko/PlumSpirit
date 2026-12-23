#!/usr/bin/env python3
"""Write the synthetic dense MIDI used for the native Windows render smoke."""

import argparse
from pathlib import Path
import struct


PPQN = 960
TICKS_PER_SECOND = 8352
MICROS_PER_QUARTER = 114943


def vlq(value: int) -> bytes:
    groups = [value & 127]
    while value >= 128:
        value >>= 7
        groups.append((value & 127) | 128)
    return bytes(reversed(groups))


def write_fixture(output: Path, notes: int, gate: int) -> None:
    # Two copies allow a whole 128-key cycle to begin at any pitch.
    cycles = {
        status: b"".join(bytes((0, status, key, 64)) for key in range(128)) * 2
        for status in (0x80, 0x90)
    }

    def boundary(tick: int) -> int:
        tick = min(TICKS_PER_SECOND, max(0, tick))
        return (tick * notes + TICKS_PER_SECOND - 1) // TICKS_PER_SECOND

    with output.open("xb") as stream:
        stream.write(b"MThd" + struct.pack(">IHHH", 6, 0, 1, PPQN))
        stream.write(b"MTrk" + bytes(4))
        track_start = stream.tell()
        stream.write(b"\x00\xff\x51\x03" + MICROS_PER_QUARTER.to_bytes(3, "big"))
        last = 0
        for tick in range(TICKS_PER_SECOND + gate):
            for status, at in ((0x80, tick - gate), (0x90, tick)):
                first, end = boundary(at), boundary(at + 1)
                if first == end:
                    continue
                begin = (first % 128) * 4
                cycles_count, extra = divmod(end - first, 128)
                cycle = cycles[status]
                events = cycle[begin:begin + 512] * cycles_count + cycle[begin:begin + extra * 4]
                stream.write(vlq(tick - last) + events[1:])
                last = tick
        stream.write(b"\x00\xff\x2f\x00")
        length = stream.tell() - track_start
        stream.seek(track_start - 4)
        stream.write(struct.pack(">I", length))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--notes", type=int, default=43_000_000)
    parser.add_argument("--gate", type=int, default=86)
    args = parser.parse_args()
    if not (1 <= args.notes <= 56_500_000 and 1 <= args.gate <= TICKS_PER_SECOND):
        parser.error("Use 1 to 56,500,000 notes and a gate of 1 to 8,352 ticks.")
    write_fixture(args.output, args.notes, args.gate)


if __name__ == "__main__":
    main()
