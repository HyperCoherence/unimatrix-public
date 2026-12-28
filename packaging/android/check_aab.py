#!/usr/bin/env python3
"""Checks that an Android App Bundle of the App is one Google Play can take and a phone can start.

    python packaging/android/check_aab.py <aab> --version <version> --firebase <google-services.json>

It prints one line per fact and ends with 1 when any of them is wrong. build-aab.sh runs it on every bundle it
makes. Standard library only.
"""
import argparse
import json
import re
import struct
import sys
import zipfile

LIBRARY = "libunimatrix_app_lib.so"
ABIS = {"arm64-v8a", "armeabi-v7a", "x86_64"}
# The ones Play wants laid out for phones with 16 KB memory pages. A 32-bit library is right at 4096.
ABIS_64 = {"arm64-v8a", "x86_64"}
PAGE = 16384
PT_LOAD = 1


def version_code(version):
    """The code Tauri gives a version: 7106 for 0.7.106."""
    major, minor, patch = (int(part) for part in version.split("."))
    return major * 1_000_000 + minor * 1_000 + patch


def attribute(manifest, name):
    """An attribute's value in the bundle's manifest, a protobuf: after its name come 0x1a, its length and its text."""
    mark = name.encode() + b"\x1a"
    at = manifest.find(mark)
    if at < 0 or at + len(mark) >= len(manifest):
        return None
    start = at + len(mark) + 1
    return manifest[start:start + manifest[start - 1]].decode("utf-8", "replace")


def load_alignments(library):
    """The alignment of each part of a 64-bit ELF file that is loaded into memory."""
    if len(library) < 64 or library[:4] != b"\x7fELF" or library[4] != 2 or library[5] != 1:
        raise ValueError("not a 64-bit ELF file")
    table, = struct.unpack_from("<Q", library, 0x20)
    size, count = struct.unpack_from("<HH", library, 0x36)
    headers = [table + index * size for index in range(count)]
    if any(at + 56 > len(library) for at in headers):
        raise ValueError("a 64-bit ELF file cut short")
    return [struct.unpack_from("<Q", library, at + 0x30)[0] for at in headers if struct.unpack_from("<I", library, at)[0] == PT_LOAD]


def library_facts(bundle, names):
    """The App's library for exactly the phones it is built for, and 16 KB in every 64-bit library of the bundle."""
    libraries = [match for match in (re.fullmatch(r"base/lib/([^/]+)/([^/]+\.so)", name) for name in names) if match]
    folders = {match[1] for match in libraries}
    with_app = {match[1] for match in libraries if match[2] == LIBRARY}
    missing, extra = sorted(ABIS - with_app), sorted(folders - ABIS)
    wrong = [f"missing for {', '.join(missing)}"] if missing else []
    wrong += [f"the bundle also has {', '.join(extra)}"] if extra else []
    yield not wrong, f"{LIBRARY}: {'; '.join(wrong) or ', '.join(sorted(ABIS))}"

    checked, bad = 0, []
    for match in libraries:
        if match[1] not in ABIS_64:
            continue
        checked += 1
        try:
            alignments = load_alignments(bundle.read(match[0]))
        except (ValueError, struct.error) as error:
            bad.append(f"{match[1]}/{match[2]} is {error}")
            continue
        if not alignments or min(alignments) < PAGE:
            bad.append(f"{match[1]}/{match[2]} has {min(alignments, default='nothing to load')}")
    yield checked > 0 and not bad, f"16 KB pages: {'; '.join(bad) or f'{checked} 64-bit libraries'}"


def facts(path, version, project):
    """Each fact about the bundle, with whether it is as it should be."""
    with zipfile.ZipFile(path) as bundle:
        names = bundle.namelist()
        with open(path, "rb") as file:
            size = file.seek(0, 2)
        yield True, f"size: {size / 2**20:.1f} MB (a good one is about 22)"
        yield from library_facts(bundle, names)

        manifest = bundle.read("base/manifest/AndroidManifest.xml") if "base/manifest/AndroidManifest.xml" in names else b""
        for name, wanted in (("versionName", version), ("versionCode", str(version_code(version)))):
            found = attribute(manifest, name)
            yield found == wanted, f"{name}: {found or 'missing'}{'' if found == wanted else f', not {wanted}'}"

        resources = bundle.read("base/resources.pb") if "base/resources.pb" in names else b""
        held = project.encode() in resources
        yield held, f"Firebase project: {'found' if held else 'missing, so the App would never be woken'}"

        signed = any(re.fullmatch(r"META-INF/[^/]+\.SF", name) for name in names) and any(re.fullmatch(r"META-INF/[^/]+\.(RSA|EC)", name) for name in names)
        yield signed, f"signature: {'there' if signed else 'missing'}"


def main(argv=None):
    parser = argparse.ArgumentParser(description="Check an Android App Bundle of the App.")
    parser.add_argument("aab")
    parser.add_argument("--version", required=True, help="the version it was built as, such as 0.7.106")
    parser.add_argument("--firebase", required=True, help="the google-services.json it was built with")
    args = parser.parse_args(argv)
    if not re.fullmatch(r"\d+\.\d+\.\d+", args.version):
        parser.error(f"{args.version} is not a version such as 0.7.106")
    try:
        with open(args.firebase, encoding="utf-8") as file:
            project = json.load(file)["project_info"]["project_id"]
    except (OSError, ValueError, KeyError, TypeError):
        sys.exit("The Firebase file names no project.")
    if not isinstance(project, str) or not project:
        sys.exit("The Firebase file names no project.")

    failed = 0
    try:
        for ok, line in facts(args.aab, args.version, project):
            print(f"{'ok  ' if ok else 'FAIL'} {line}")
            failed += not ok
    except (OSError, zipfile.BadZipFile) as error:
        sys.exit(f"The bundle can't be read: {error}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
