#!/usr/bin/env python3
"""Choose a release version that is higher than every earlier release.

Reads the repository's existing tag names, one per line, on standard input and
prints the version to build, without the leading "v".

  release-version.py test               next test build: the highest earlier build
                                        with PATCH one higher (1.1.1, 1.1.2, ...)
  release-version.py release VERSION    VERSION (MAJOR.MINOR.PATCH), only if it
                                        is higher than every earlier release
  release-version.py latest test|release
                                        the tag of the highest earlier build or
                                        release, or nothing if there is none

Test builds count up by themselves. A release version is always chosen by a
person and is refused unless it is new and higher.

The first test builds were numbered v1.00 and v1.01. Version tools read 1.01 as
1.1, so such a tag counts as MAJOR.MINOR.0 and the build after v1.01 is 1.1.1.
"""
import re
import sys

TEST = re.compile(r"v([0-9]+)\.(?:([0-9]+)\.([0-9]+)|([0-9]{2,}))")
RELEASE = re.compile(r"v([0-9]+)\.([0-9]+)\.([0-9]+)")


def number(match):
    """(major, minor, patch); an old two-part test tag has patch 0."""
    parts = [int(part) for part in match.groups() if part is not None]
    return tuple(parts + [0] * (3 - len(parts)))


def numbers(tags, pattern):
    return [number(match) for match in (pattern.fullmatch(tag.strip()) for tag in tags) if match]


def next_test(tags):
    earlier = numbers(tags, TEST)
    if not earlier:
        return "1.0.0"
    major, minor, patch = max(earlier)
    return f"{major}.{minor}.{patch + 1}"


def check_release(tags, requested):
    match = re.fullmatch(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", requested)
    if not match:
        raise SystemExit(f"A release version is MAJOR.MINOR.PATCH, for example 1.0.0, not {requested!r}.")
    wanted = tuple(int(part) for part in match.groups())
    if f"v{requested}" in (tag.strip() for tag in tags):
        raise SystemExit(f"v{requested} already exists.")
    earlier = numbers(tags, RELEASE)
    if earlier and wanted <= max(earlier):
        latest = ".".join(str(part) for part in max(earlier))
        raise SystemExit(f"{requested} is not higher than the last release, {latest}.")
    return requested


def latest(tags, pattern):
    best = None
    for tag in tags:
        match = pattern.fullmatch(tag.strip())
        if match and (best is None or number(match) > best[0]):
            best = (number(match), tag.strip())
    return best[1] if best else ""


def main(arguments, tags):
    if len(arguments) == 2 and arguments[0] == "latest" and arguments[1] in ("test", "release"):
        return latest(tags, TEST if arguments[1] == "test" else RELEASE)
    if arguments == ["test"]:
        return next_test(tags)
    if len(arguments) == 2 and arguments[0] == "release":
        return check_release(tags, arguments[1])
    raise SystemExit(__doc__)


if __name__ == "__main__":
    result = main(sys.argv[1:], sys.stdin.read().split())
    if result:
        print(result)
