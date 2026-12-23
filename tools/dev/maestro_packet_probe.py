#!/usr/bin/env python3
"""Compare short calls and bounded channel packets on Maestro 0.2.4."""

import argparse
import ctypes
from pathlib import Path
from statistics import median
import time


class MidiHeader(ctypes.Structure):
    _fields_ = [
        ("data", ctypes.c_void_p),
        ("length", ctypes.c_uint32),
        ("recorded", ctypes.c_uint32),
        ("user", ctypes.c_size_t),
        ("flags", ctypes.c_uint32),
        ("next", ctypes.c_void_p),
        ("reserved", ctypes.c_size_t),
        ("offset", ctypes.c_uint32),
        ("reserved_more", ctypes.c_size_t * 8),
    ]


def packet(words: list[int]) -> bytes:
    payload = bytearray([0xB0])
    for word in words:
        payload.extend(((word >> 8) & 127, word >> 16))
    return bytes(payload)


def run(dll_path: Path) -> None:
    driver = ctypes.WinDLL(str(dll_path.resolve(strict=True)))
    driver.Maestro_KDMAPI_Version.restype = ctypes.c_uint32
    if driver.Maestro_KDMAPI_Version() != 0x0204:
        raise RuntimeError("This probe requires Maestro 0.2.4.")
    driver.SendDirectData.argtypes = [ctypes.c_uint32]
    driver.SendDirectData.restype = None
    driver.ResetKDMAPIStream.restype = None
    prepare = driver.PrepareLongData
    send = driver.SendDirectLongData
    unprepare = driver.UnprepareLongData
    for function in (prepare, send, unprepare):
        function.argtypes = [ctypes.POINTER(MidiHeader), ctypes.c_uint32]
        function.restype = ctypes.c_uint32
    header_size = ctypes.sizeof(MidiHeader)
    # Cycle one controller through its full range. No voices are started.
    words = [0xB0 | (1 << 8) | ((i % 128) << 16) for i in range(4096)]
    # Keep headers and payloads live until the stream has been terminated.
    owned = []
    if not driver.InitializeKDMAPIStream():
        raise RuntimeError("Maestro did not initialize the test stream.")
    try:
        for width in (1, 8, 32, 128, 256):
            headers = []
            for first in (range(0, len(words), width) if width > 1 else ()):
                data = packet(words[first:first + width])
                buffer = ctypes.create_string_buffer(data)
                header = MidiHeader(ctypes.addressof(buffer), len(data), len(data))
                headers.append(header)
                owned.append((header, buffer))
            durations = []
            for _ in range(3):
                start = time.perf_counter_ns()
                if width == 1:
                    for word in words:
                        driver.SendDirectData(word)
                else:
                    for header in headers:
                        header.flags = 0
                        pointer = ctypes.byref(header)
                        if prepare(pointer, header_size):
                            raise RuntimeError("Maestro rejected packet preparation.")
                        result = send(pointer, header_size)
                        done = header.flags & 1
                        released = unprepare(pointer, header_size)
                        if result or not done or released:
                            raise RuntimeError(f"send={result}, done={done}, unprepare={released}")
                durations.append((time.perf_counter_ns() - start) / 1e6)
                time.sleep(0.05)
            print(
                f"messages_per_call={width} messages={len(words)} "
                f"packet_bytes={headers[0].length if headers else 0} "
                f"median_ms={median(durations):.3f} runs_ms={durations}"
            )
    finally:
        driver.ResetKDMAPIStream()
        driver.TerminateKDMAPIStream()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("dll", type=Path, help="Path to Maestro's OmniMIDI.dll")
    run(parser.parse_args().dll)
