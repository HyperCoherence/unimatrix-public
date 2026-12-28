#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES.txt: what UniMatrix is built with, and the license texts that go along with it.

    python packaging/notices.py [--speech <a checkout of parakeet.cpp with its submodules>] [--voice <a checkout of neutts with its submodules>]

Run it again and commit the file when Cargo.lock, the parakeet.cpp or neutts submodules, the parts of the App's pages that
others made, or the models change. --speech and --voice are for a worktree, which has no submodules of its own: they name the main
checkout's crates/speech/parakeet.cpp and crates/voice/neutts.

It stops without writing when a license isn't in ACCEPTED, such as the GPL or none at all, or when a text it counts on
is gone. The same commit gives the same file on every computer. Standard library only; Cargo fetches the crates that
are missing.
"""
import argparse
import collections
import itertools
import json
import os
import pathlib
import re
import subprocess
import sys
import textwrap

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "THIRD-PARTY-NOTICES.txt"
SPEECH = "crates/speech/parakeet.cpp"
VOICE = "crates/voice/neutts"
WIDTH = 110

# The licenses that go with giving the programs away. An "A OR B" needs one of them, an "A AND B" both.
ACCEPTED = {
    "0BSD", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-1-Clause", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0",
    "CC0-1.0", "CDLA-Permissive-2.0", "ISC", "MIT", "MIT-0", "MPL-2.0", "Unicode-3.0", "Unlicense", "Zlib",
}

# Native code a crate brings along and builds only with one of its features: its license goes in only with that feature.
OPTIONAL_PARTS = [
    ("libdbus-sys", "vendor/", "vendored"),
    ("libsqlite3-sys", "sqlcipher/", "bundled-sqlcipher"),
    ("xn", "third_party/kleidiai/", "kai"),
]

LICENSE_FILE = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense|patents|authors|third[-_ ]?party)", re.I)
NOT_A_TEXT = {".a", ".c", ".h", ".html", ".js", ".json", ".rs", ".spdx", ".toml", ".yml"}
# What a file has when it is a license itself, rather than a word on which one applies.
LICENSE_BODY = re.compile(
    r"permission is hereby granted|permission to use copy|terms and conditions|redistribution and use in source"
    r"|free and unencumbered software|mozilla public license version|this software is provided as is"
    r"|community data license agreement|statement of purpose|boost software license")

MIT = """\
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""

BSD_3 = """\
Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors
   may be used to endorse or promote products derived from this software
   without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""

# LICENSE.txt of Microsoft's NuGet package Microsoft.Web.WebView2, whose loader webview2-com-sys carries without it.
WEBVIEW2 = """\
Copyright (C) Microsoft Corporation. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

   * Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
   * Redistributions in binary form must reproduce the above
copyright notice, this list of conditions and the following disclaimer
in the documentation and/or other materials provided with the
distribution.
   * The name of Microsoft Corporation, or the names of its contributors
may not be used to endorse or promote products derived from this
software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE."""

# For a crate that brings no text: the license taken where there is a choice, the first of these that it offers.
STANDARD = {
    "MIT": "Copyright (c) the authors of each\n\n" + MIT,
    "BSD-3-Clause": "Copyright (c) the authors of each\n\n" + BSD_3,
    # Long, and brought whole by other crates: the text that starts with these words.
    "MPL-2.0": "mozilla public license version 2 0",
    "Apache-2.0": "apache license version 2 0 january 2004",
}
LONG = {"MPL-2.0", "Apache-2.0"}

# Models downloaded by the Bridge Service (bridge/core/src/speech.rs, speaker.rs, phonon.rs, neutts.rs)
# and the datasets behind the bundled NeuTTS built-in voices (bridge/core/voices/).
MODELS = [
    ("Fluid Speech Pro, by FluidVoice", "CC BY 4.0", "https://creativecommons.org/licenses/by/4.0/",
     "https://huggingface.co/FluidVoice-Labs/fluid-speech-pro-gguf",
     "Turns speech into text. Built on Parakeet TDT 0.6B v3 by NVIDIA (CC BY 4.0)."),
    ("Phonon 40M Multilingual, by Gradium", "CC BY-NC 4.0, not for commercial use", "https://creativecommons.org/licenses/by-nc/4.0/",
     "https://huggingface.co/gradium/phonon-40m-multilingual",
     "Speaks the answers. Builds on Pocket TTS and the Mimi codec by Kyutai."),
    ("Phonon voices, by Gradium", "Apache 2.0", "https://www.apache.org/licenses/LICENSE-2.0",
     "https://huggingface.co/gradium/phonon-voices",
     "The voices Phonon speaks with."),
    ("NeuTTS Mini 1, by Neuphonic", "NeuTTS Open License 1.1 (free commercial use under $1M annual revenue)",
     "https://github.com/neuphonic/neutts/blob/main/LICENSE",
     "https://huggingface.co/neuphonic/neutts-mini-1",
     "Speaks the answers locally in English, German, French, Spanish and Portuguese."),
    ("NeuTTS Mini 1 voice encoder, by Neuphonic", "Apache 2.0", "https://www.apache.org/licenses/LICENSE-2.0",
     "https://huggingface.co/neuphonic/neutts-mini-1",
     "Encodes a local recording into a custom voice on demand. Derived from Qwen3-TTS-Tokenizer-12Hz (Apache 2.0)."),
    ("CSTR VCTK Corpus (NeuTTS English voices: miles, hugh, edwin, maeve, delia, pippa)", "CC BY 4.0",
     "https://creativecommons.org/licenses/by/4.0/",
     "https://huggingface.co/kyutai/tts-voices",
     "Six English reference voices encoded from recordings of the CSTR VCTK Corpus by Junichi Yamagishi, Christophe Veaux "
     "and Kirsten MacDonald, The Centre for Speech Technology Research (CSTR), University of Edinburgh "
     "(https://datashare.ed.ac.uk/handle/10283/3443), which Kyutai cleaned with ai-coustics, and bundled with the Bridge "
     "Service."),
    ("voice-zero / LibriVox (NeuTTS English voices: default, bryony)", "CC0 1.0",
     "https://creativecommons.org/publicdomain/zero/1.0/",
     "https://huggingface.co/kyutai/tts-voices",
     "Two English reference voices encoded from public-domain LibriVox recordings and bundled with the Bridge Service."),
    ("Mozilla Common Voice 17.0 (NeuTTS announcer voice)", "CC0 1.0",
     "https://creativecommons.org/publicdomain/zero/1.0/",
     "https://commonvoice.mozilla.org",
     "The announcer voice (amelia), encoded by Neuphonic from Mozilla Common Voice and bundled with the Bridge Service."),
    ("FLEURS by Google and FLoRes by Meta (NeuTTS German, French, Spanish and Portuguese voices)",
     "CC BY 4.0 (audio) and CC BY-SA 4.0 (reference transcripts)",
     "https://creativecommons.org/licenses/by/4.0/",
     "https://huggingface.co/datasets/google/fleurs",
     "Eleven native non-English voices encoded by Neuphonic from FLEURS (several cleaned with NVIDIA NemotronLabs RE-USE, "
     "OpenMDW 1.1), with reference transcripts from FLoRes (https://github.com/facebookresearch/flores, CC BY-SA 4.0, "
     "https://creativecommons.org/licenses/by-sa/4.0/), bundled with the Bridge Service."),
]


class Problem(Exception):
    """Why the file can't be written."""


def run(*command):
    done = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE)
    if done.returncode:
        raise Problem(f"{' '.join(command[:3])} failed.")
    return done.stdout.decode("utf-8")


# ---- the texts ------------------------------------------------------------------------------------------------------

def tidy(text):
    """The text with LF, no spaces at the ends of lines and no empty lines around it."""
    return "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")


def read(path):
    raw = path.read_bytes()
    try:
        return tidy(raw.decode("utf-8-sig"))
    except UnicodeDecodeError:
        return tidy(raw.decode("latin-1"))


def words(text):
    """What two copies of one text have in common when only their spacing, punctuation or http and https differ."""
    return " ".join(re.sub(r"[\W_]+", " ", text.lower().replace("https:", "http:")).split())


class Texts:
    """Every license text once, with all it is for. A text is numbered when a part of the file first points at it."""

    def __init__(self):
        self.copies = collections.defaultdict(collections.Counter)
        self.users = collections.defaultdict(set)
        self.numbers = {}

    def add(self, user, text):
        key = words(text)
        self.copies[key][tidy(text)] += 1
        self.users[key].add(user)
        return key

    def add_standard(self, user, name):
        if name not in LONG:
            return self.add(user, STANDARD[name])
        # The copy most crates bring, so that one crate's own additions don't stand for the license.
        whole = sorted((-sum(self.copies[key].values()), key) for key in self.copies if key.startswith(STANDARD[name]))
        if not whole:
            raise Problem(f"{user} brings no text, and no other crate brings that of {name}.")
        self.users[whole[0][1]].add(user)
        return whole[0][1]

    def refer(self, keys):
        for key in keys:
            self.numbers.setdefault(key, len(self.numbers) + 1)
        return "[" + ", ".join(str(number) for number in sorted({self.numbers[key] for key in keys})) + "]" if keys else ""

    def printed(self, key):
        copies = self.copies[key]
        return min(copies, key=lambda text: (-copies[text], text))


# ---- the crates -----------------------------------------------------------------------------------------------------

def alternatives(expression):
    """The sets of licenses that each satisfy an SPDX expression, in its order. The older "MIT/Apache-2.0" is an OR."""
    tokens = re.findall(r"[()/]|[^\s()/]+", expression)

    def either():
        found = both()
        while tokens and tokens[0] in ("OR", "/"):
            tokens.pop(0)
            found = found + both()
        return found

    def both():
        found = one()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            found = [left | right for left, right in itertools.product(found, one())]
        return found

    def one():
        if not tokens:
            raise Problem(f"The license {expression!r} can't be read.")
        token = tokens.pop(0)
        if token == "(":
            found = either()
            if not tokens or tokens.pop(0) != ")":
                raise Problem(f"The license {expression!r} can't be read.")
            return found
        if tokens and tokens[0] == "WITH":
            token = f"{token} WITH {tokens[1]}"
            del tokens[:2]
        return [frozenset([token])]

    found = either()
    if tokens:
        raise Problem(f"The license {expression!r} can't be read.")
    return found


def shipped_crates():
    """The crates of others that are in the programs, on any system, each with its features. Those only tests and
    build scripts use are left out."""
    metadata = json.loads(run(os.environ.get("CARGO", "cargo"), "metadata", "--locked", "--format-version", "1"))
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    found, left = set(), list(metadata["workspace_members"])
    while left:
        crate = left.pop()
        if crate in found:
            continue
        found.add(crate)
        left += [dep["pkg"] for dep in nodes[crate]["deps"] if any(kind["kind"] is None for kind in dep["dep_kinds"])]
    others = [(packages[crate], set(nodes[crate]["features"])) for crate in found if packages[crate]["source"]]
    return sorted(others, key=lambda crate: (crate[0]["name"], crate[0]["version"]))


def license_files(package, features):
    """The license and notice files in a crate's folder, by their path in it, but for parts that aren't built."""
    folder = pathlib.Path(package["manifest_path"]).parent
    left_out = tuple(part for name, part, feature in OPTIONAL_PARTS if name == package["name"] and feature not in features)
    found = {}
    for where, _, names in os.walk(folder):
        for name in names:
            path = pathlib.Path(where, name)
            inside = path.relative_to(folder).as_posix()
            wanted = LICENSE_FILE.match(name) or "LICENSES/" in inside or inside == package["license_file"]
            if wanted and path.suffix.lower() not in NOT_A_TEXT and not (left_out and inside.startswith(left_out)):
                found[inside] = read(path)
    return dict(sorted(found.items()))


def add_crates(texts):
    """Each crate as its name, version, license and texts, and the texts by crate and file for the parts that name one."""
    crates, by_file, without, problems = [], {}, [], []
    for package, features in shipped_crates():
        title = f"{package['name']} {package['version']}"
        if not package["license"]:
            problems.append(f"{title} names no license.")
            continue
        free = [one for one in alternatives(package["license"]) if one <= ACCEPTED]
        if not free:
            problems.append(f"{title} is under {package['license']}.")
            continue
        keys = []
        for inside, text in license_files(package, features).items():
            folder = inside.rpartition("/")[0]
            key = texts.add(f"{title} ({folder})" if folder else title, text)
            by_file[package["name"], inside] = key
            keys.append(key)
        entry = [package["name"], package["version"], package["license"].replace(" / ", "/").replace("/", " OR "), keys]
        crates.append(entry)
        if not any(LICENSE_BODY.search(key) for key in keys):
            without.append((title, package, free, entry))
    # Only now, since a long standard text comes from the other crates.
    for title, package, free, entry in without:
        standard = list(STANDARD)
        offered = [one for one in free if one <= set(standard)]
        if not offered:
            problems.append(f"{title} brings no text, and the script has none for {package['license']}.")
            continue
        taken = min(offered, key=lambda one: sorted(standard.index(name) for name in one))
        people = ", ".join(re.sub(r"\s*<[^>]*>", "", person).strip() for person in package["authors"])
        user = f"{title} (by {people})" if people else title
        entry[3] += [texts.add_standard(user, name) for name in sorted(taken)]
    if problems:
        raise Problem("\n".join(problems))
    return crates, by_file, len(without)


# ---- the rest -------------------------------------------------------------------------------------------------------

def check_speech(speech):
    """That the folder is parakeet.cpp with its ggml, each at the commit this checkout builds."""
    for folder, commit in ((speech, f"HEAD:{SPEECH}"), (speech / "third_party/ggml", "HEAD:third_party/ggml")):
        if not (folder / "LICENSE").is_file():
            raise Problem("parakeet.cpp is missing: run git submodule update --init --recursive, or in a worktree name "
                          f"the main checkout's with --speech <its {SPEECH}>.")
        within = ROOT if folder == speech else speech
        if run("git", "-C", str(folder), "rev-parse", "HEAD") != run("git", "-C", str(within), "rev-parse", commit):
            raise Problem(f"{folder.name} isn't at the commit this checkout builds: run git submodule update --recursive.")


def check_voice(voice):
    """That the folder is neutts with its ggml, each at the commit this checkout builds."""
    for folder, commit in ((voice, f"HEAD:{VOICE}"), (voice / "runtime/third_party/ggml", "HEAD:runtime/third_party/ggml")):
        if not (folder / "LICENSE").is_file():
            raise Problem("neutts is missing: run git submodule update --init --recursive, or in a worktree name "
                          f"the main checkout's with --voice <its {VOICE}>.")
        within = ROOT if folder == voice else voice
        if run("git", "-C", str(folder), "rev-parse", "HEAD") != run("git", "-C", str(within), "rev-parse", commit):
            raise Problem(f"{folder.name} isn't at the commit this checkout builds: run git submodule update --recursive.")


def part_of(path, pattern):
    """The passage of a source file that the pattern's group 1 finds."""
    found = re.search(pattern, read(path), re.S)
    if not found:
        raise Problem(f"{path.name} no longer has the notice this script takes from it.")
    return found[1]


def native_parts(speech, voice, by_file):
    """C and C++ in the programs: name, license, what it is, and its texts, or a text's key where a crate brings it.
    crates/speech/build.rs says what is built of parakeet.cpp: neither ced.cpp nor voice-detect.cpp.
    crates/voice/build.rs builds NeuTTS with NEUTTS_CHINESE=OFF and NEUTTS_JAPANESE=OFF, so jieba, pypinyin,
    Open JTalk and MeCab are not included."""
    ggml = speech / "third_party/ggml"
    cpu = ggml / "src/ggml-cpu"
    sgemm = re.sub(r"(?m)^// ?", "", part_of(cpu / "llamafile/sgemm.cpp", r"\A((?://[^\n]*\n)+)"))
    yarn = part_of(cpu / "ops.cpp", r"MIT licensed\. (Copyright \(c\) [^\n]+)")
    part_of(cpu / "vec.h", r"(adapted from arm limited optimized routine)")
    voice_licenses = voice / "runtime/licenses"

    def crate(name, *files):
        try:
            return [by_file[name, file] for file in files]
        except KeyError as missing:
            raise Problem(f"{name} no longer brings {missing.args[0][1]}.")

    return [
        ("parakeet.cpp", "MIT", "runs the speech model, https://github.com/mudler/parakeet.cpp", [read(speech / "LICENSE")], []),
        ("dr_wav", "Unlicense OR MIT-0", "in parakeet.cpp, https://github.com/mackron/dr_libs",
         [part_of(speech / "third_party/dr_wav.h", r"(This software is available as a choice of the following licenses.*?)\*/\s*\Z")], []),
        ("NeuTTS", "NeuTTS Open License 1.1", "runs the speaking voice and local voice cloning, https://github.com/neuphonic/neutts",
         [read(voice / "LICENSE")], []),
        ("ggml", "MIT", "in parakeet.cpp and NeuTTS, https://github.com/ggml-org/ggml",
         [read(ggml / "LICENSE"), read(voice_licenses / "ggml.txt")], []),
        ("llamafile's matrix multiplication", "MIT", "in ggml, by the Mozilla Foundation", [sgemm], []),
        ("YaRN", "MIT", "in ggml, https://github.com/jquesnelle/yarn", [f"{yarn}\n\n{MIT}"], []),
        ("Arm Optimized Routines", "MIT", "in ggml and NeuTTS, https://github.com/ARM-software/optimized-routines",
         [f"Copyright (c) 1999-2022, Arm Limited.\n\n{MIT}"], []),
        ("llama.cpp tokenizer and Unicode tables", "MIT", "in NeuTTS, https://github.com/ggml-org/llama.cpp",
         [read(voice_licenses / "llama.cpp.txt")], []),
        ("SentencePiece", "Apache-2.0", "unigram tokenizer in NeuTTS, https://github.com/google/sentencepiece",
         [read(voice_licenses / "sentencepiece.txt")], []),
        ("ICU 78.3", "Unicode-3.0", "trimmed text front-end library in NeuTTS, https://github.com/unicode-org/icu",
         [read(voice_licenses / "ICU.txt")], []),
        ("Opus", "BSD-3-Clause", "packs speech, turned into Rust as unsafe-libopus", [], crate("unsafe-libopus", "LICENSE")),
        ("libwebp", "BSD-3-Clause", "through libwebp-sys", [], crate("libwebp-sys", "vendor/COPYING", "vendor/PATENTS")),
        ("BoringSSL", "Apache-2.0 AND ISC", "in ring", [], crate("ring", "LICENSE-BoringSSL", "LICENSE-other-bits")),
        ("SQLite", "public domain", "through libsqlite3-sys, https://www.sqlite.org/copyright.html", [], []),
        ("WebView2 loader", "BSD-3-Clause", "by Microsoft, through webview2-com-sys, on Windows", [WEBVIEW2], []),
        ("Rust's standard library", "MIT OR Apache-2.0", "in every program, https://www.rust-lang.org",
         [f"Copyright (c) The Rust Project Contributors\n\n{MIT}"], []),
    ]


def page_parts():
    """What isn't ours in app/ui, bridge/desktop/ui and shared-ui, in the form of native_parts."""
    shared = ROOT / "shared-ui"
    return [
        ("Inter", "OFL-1.1", "the typeface, https://github.com/rsms/inter", [read(shared / "inter-license.txt")], []),
        ("Lucide", "ISC AND MIT", "the icons, https://lucide.dev", [read(shared / "lucide-license.txt")], []),
        ("Simple Icons", "CC0-1.0", "the marks of the agent programs, which stay their makers' trademarks, https://simpleicons.org", [], []),
    ]


# ---- the file -------------------------------------------------------------------------------------------------------

def heading(title):
    return f"\n\n{'=' * WIDTH}\n{title}\n{'=' * WIDTH}\n"


def filled(text, indent=""):
    return textwrap.fill(text, WIDTH, initial_indent=indent, subsequent_indent=indent, break_long_words=False, break_on_hyphens=False)


def build(speech, voice):
    """The file's text, how many crates it lists, how many of those came without a license text, and the texts."""
    check_speech(speech)
    check_voice(voice)
    texts = Texts()
    crates, by_file, without = add_crates(texts)

    def listed(parts):
        for name, license, what, own, brought in parts:
            keys = [texts.add(name, text) for text in own] + brought
            for key in brought:
                texts.users[key].add(name)
            yield f"\n{name}: {license} {texts.refer(keys)}".rstrip() + f"\n{filled(what, '    ')}\n"

    out = ["Third-party notices\n\n", filled(
        "UniMatrix is under the license in LICENSE.md. What is listed here was made by others and stays under its own "
        "license. The numbers in brackets are those of the license texts in part 5."), "\n\n",
        "packaging/notices.py writes this file, so changes made by hand are lost.\n"]
    out += [heading("1. C and C++ in the programs"), *listed(native_parts(speech, voice, by_file))]
    out += [heading("2. In the App's and the Bridge Service's pages"), *listed(page_parts())]
    out += [heading("3. Voice and speech models"), "\n", filled(
        "The speech and voice models are not in the package: the Bridge Service downloads them when Voice is switched on, "
        "from UniMatrix's CDN or Hugging Face, and uses them unchanged. NeuTTS's built-in encoded voices come with the "
        "Bridge Service."), "\n"]
    for name, license, terms, source, what in MODELS:
        out.append(f"\n{name}: {license}\n    {terms}\n    {source}\n{filled(what, '    ')}\n")

    out += [heading("4. Rust crates"), "\n", filled(
        f"The {len(crates)} crates in the programs on any system, used unchanged. The source of each, also of those under "
        "the Mozilla Public License (MPL-2.0), is at https://crates.io/crates/<name>/<version>."), "\n\n"]
    names = max(len(f"{name} {version}") for name, version, _, _ in crates)
    for name, version, license, keys in crates:
        out.append(f"{f'{name} {version}':{names}}  {license} {texts.refer(keys)}\n")

    out.append(heading("5. License texts"))
    for key, number in texts.numbers.items():
        users = sorted(texts.users[key], key=lambda user: (user.lower(), user))
        out.append(f"\n{'-' * WIDTH}\n{filled(f'[{number}] ' + ', '.join(users))}\n{'-' * WIDTH}\n\n{texts.printed(key)}\n")
    return "".join(out), crates, without, texts


def main(argv=None):
    parser = argparse.ArgumentParser(description="Write THIRD-PARTY-NOTICES.txt.")
    parser.add_argument("--speech", type=pathlib.Path, default=ROOT / SPEECH, help="a checkout of parakeet.cpp with its submodules")
    parser.add_argument("--voice", type=pathlib.Path, default=ROOT / VOICE, help="a checkout of neutts with its submodules")
    args = parser.parse_args(argv)
    try:
        text, crates, without, texts = build(args.speech.resolve(), args.voice.resolve())
    except Problem as problem:
        sys.exit(f"{problem}\n{OUT.name} was not written.")
    OUT.write_bytes(text.encode("utf-8"))
    licenses = collections.Counter(license for _, _, license, _ in crates)
    print(f"{OUT.name}: {len(crates)} crates under {len(licenses)} license expressions, {without} of them with the standard "
          f"text, {len(texts.numbers)} texts, {len(text.encode('utf-8')) // 1024} KB")
    for license, count in sorted(licenses.items(), key=lambda one: (-one[1], one[0])):
        print(f"{count:5}  {license}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
