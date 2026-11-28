#!/usr/bin/env python3
"""Reject binaries that silently opt into the old macOS UI compatibility mode."""
import re
import subprocess
import sys


def version(value):
    return tuple((list(map(int, value.split("."))) + [0, 0])[:3])


def build_versions(binary):
    output = subprocess.check_output(["otool", "-l", str(binary)], text=True)
    match = re.search(r"cmd LC_BUILD_VERSION\s+cmdsize \d+\s+platform \d+\s+minos ([\d.]+)\s+sdk ([\d.]+)", output)
    if not match:
        raise SystemExit("GUI binary has no macOS build-version command.")
    return {"minimum_macos": match[1], "linked_sdk": match[2]}


if __name__ == "__main__":
    actual = build_versions(sys.argv[1])
    expected_sdk, expected_minimum = sys.argv[2:4]
    if version(expected_sdk) < (26, 0, 0):
        raise SystemExit("Package Northstar with the macOS 26 SDK or newer.")
    if version(actual["linked_sdk"]) != version(expected_sdk) or version(actual["minimum_macos"]) != version(expected_minimum):
        raise SystemExit(f"Incorrect GUI build versions: {actual}")
    print(f"GUI: SDK {actual['linked_sdk']}, minimum macOS {actual['minimum_macos']}")
