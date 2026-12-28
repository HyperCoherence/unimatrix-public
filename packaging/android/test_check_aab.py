"""check_aab.py on small bundles made here: a good one passes, and each thing that can be wrong with one fails.

    py -3 -m unittest discover -s packaging/android -p "test_*.py"
"""
import contextlib
import io
import json
import os
import struct
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_aab  # noqa: E402

VERSION = "0.7.106"
PROJECT = "robins-sample-project"
PT_DYNAMIC = 2


def elf64(*alignments):
    """The start of a 64-bit library with a loaded part at each alignment, and one that is not loaded at 8."""
    parts = [(check_aab.PT_LOAD, alignment) for alignment in alignments] + [(PT_DYNAMIC, 8)]
    ident = b"\x7fELF" + bytes([2, 1, 1]) + bytes(9)
    header = ident + struct.pack("<HHIQQQIHHHHHH", 3, 183, 1, 0, 64, 0, 0, 64, 56, len(parts), 0, 0, 0)
    return header + b"".join(struct.pack("<IIQQQQQQ", kind, 5, 0, 0, 0, 0, 0, alignment) for kind, alignment in parts)


def elf32(alignment):
    """The start of a 32-bit library with one loaded part."""
    ident = b"\x7fELF" + bytes([1, 1, 1]) + bytes(9)
    header = ident + struct.pack("<HHIIIIIHHHHHH", 3, 40, 1, 0, 52, 0, 0, 52, 32, 1, 0, 0, 0)
    return header + struct.pack("<IIIIIIII", check_aab.PT_LOAD, 0, 0, 0, 0, 0, 5, alignment)


def attribute(name, value):
    """An attribute as the bundle's manifest holds it: its name, then its value, each with its length."""
    return b"\x12" + bytes([len(name)]) + name.encode() + b"\x1a" + bytes([len(value)]) + value.encode() + b"\x28\x01"


def good():
    """Every file of a bundle that is right, by name."""
    library = f"/{check_aab.LIBRARY}"
    return {
        "base/lib/arm64-v8a" + library: elf64(16384, 16384),
        "base/lib/arm64-v8a/libother.so": elf64(65536),
        "base/lib/armeabi-v7a" + library: elf32(4096),
        "base/lib/x86_64" + library: elf64(16384),
        "base/manifest/AndroidManifest.xml": b"\x0a\x08manifest" + attribute("versionCode", "7106") + attribute("versionName", VERSION),
        "base/resources.pb": b"\x12\x0aproject_id\x1a" + bytes([len(PROJECT)]) + PROJECT.encode(),
        "META-INF/RELEASE.SF": b"Signature-Version: 1.0",
        "META-INF/RELEASE.RSA": b"\x30",
    }


class CheckAab(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.bundle = os.path.join(folder.name, "sample.aab")
        self.firebase = os.path.join(folder.name, "google-services.json")
        with open(self.firebase, "w", encoding="utf-8") as file:
            json.dump({"project_info": {"project_id": PROJECT}}, file)

    def check(self, files, version=VERSION):
        """What check_aab.py ends with for a bundle of these files, and the facts it says are wrong."""
        with zipfile.ZipFile(self.bundle, "w") as bundle:
            for name, data in files.items():
                bundle.writestr(name, data)
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            code = check_aab.main([self.bundle, "--version", version, "--firebase", self.firebase])
        self.said = said.getvalue()
        return code, [line for line in self.said.splitlines() if line.startswith("FAIL")]

    def fails_only(self, files, words, version=VERSION):
        code, wrong = self.check(files, version)
        self.assertEqual(code, 1, self.said)
        self.assertEqual(len(wrong), 1, self.said)
        self.assertIn(words, wrong[0])

    def test_a_good_bundle_passes_with_its_32_bit_library_at_4096(self):
        code, wrong = self.check(good())
        self.assertEqual((code, wrong), (0, []), self.said)
        self.assertIn("versionCode: 7106", self.said)
        self.assertIn("Firebase project: found", self.said)
        self.assertNotIn(PROJECT, self.said)

    def test_a_phone_without_the_library_fails(self):
        files = good()
        del files[f"base/lib/armeabi-v7a/{check_aab.LIBRARY}"]
        self.fails_only(files, "missing for armeabi-v7a")

    def test_a_kind_of_phone_the_app_is_not_built_for_fails(self):
        self.fails_only({**good(), "base/lib/x86/libother.so": elf32(4096)}, "also has x86")

    def test_a_64_bit_library_at_4096_fails(self):
        self.fails_only({**good(), "base/lib/x86_64/libother.so": elf64(16384, 4096)}, "x86_64/libother.so has 4096")

    def test_a_wrong_version_code_fails(self):
        files = good()
        files["base/manifest/AndroidManifest.xml"] = attribute("versionCode", "7000") + attribute("versionName", VERSION)
        self.fails_only(files, "versionCode: 7000, not 7106")

    def test_a_wrong_version_name_fails(self):
        files = good()
        files["base/manifest/AndroidManifest.xml"] = attribute("versionCode", "7106") + attribute("versionName", "0.7.0")
        self.fails_only(files, "versionName: 0.7.0, not 0.7.106")

    def test_no_firebase_project_fails(self):
        self.fails_only({**good(), "base/resources.pb": b"\x12\x08app_name"}, "Firebase project: missing")

    def test_no_signature_fails(self):
        files = good()
        del files["META-INF/RELEASE.RSA"]
        self.fails_only(files, "signature: missing")

    def test_a_version_counts_as_tauri_counts_it(self):
        self.assertEqual([check_aab.version_code(version) for version in ("0.7.106", "0.2.14", "1.2.3")], [7106, 2014, 1002003])


if __name__ == "__main__":
    unittest.main()
