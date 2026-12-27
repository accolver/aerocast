"""Maintainer-only import. Cargo and the launcher use the committed TSV."""

import hashlib
from pathlib import Path
import sys
import urllib.request
import xml.etree.ElementTree as ET

CLDR = "https://raw.githubusercontent.com/unicode-org/cldr/release-47/common/"
SOURCES = {
    "annotations": (CLDR + "annotations/en.xml",
                    "b33e2e88ed2fb8c438c1efa9747b9d845e8d7d74ef0c32342a805c0f46fdd7ec"),
    "annotationsDerived": (CLDR + "annotationsDerived/en.xml",
                           "4f93a6780bcf83f85bf727af80ca18525b290910c378da169d5cb2ce938d765d"),
    "emoji-test": ("https://www.unicode.org/Public/emoji/16.0/emoji-test.txt",
                   "24f0c534e86cf142e2496953e8f0e46a3e702392911eddcd29c6cced85139697"),
}


def read(name):
    url, digest = SOURCES[name]
    if len(sys.argv) > 1:
        data = (Path(sys.argv[1]) / name).read_bytes()
    else:
        with urllib.request.urlopen(url, timeout=60) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Unexpected input: {name}")
    return data.decode("utf-8")


def generate():
    names, keywords = {}, {}
    for file in ("annotations", "annotationsDerived"):
        for node in ET.fromstring(read(file)).iter("annotation"):
            key = node.attrib["cp"]
            if node.get("type") == "tts":
                names[key] = node.text
            else:
                keywords[key] = [s.strip().lower() for s in node.text.split("|")]

    # CLDR omits VS16 in keys. Restore it at every position from UTS #51.
    qualified = {}
    for line in read("emoji-test").splitlines():
        if "; fully-qualified" in line:
            glyph = "".join(chr(int(cp, 16)) for cp in line.split(";")[0].split())
            qualified[glyph.replace("\ufe0f", "")] = glyph
    if len(qualified) != 3781 or not qualified.keys() <= names.keys():
        raise ValueError("Incomplete UTS #51 mapping")
    for key, name in sorted(names.items()):
        fields = [qualified.get(key, key), name, *keywords.get(key, [])]
        if any(not f or not f.isprintable() for f in fields[1:]):
            raise ValueError(fields)
        yield "\t".join(fields) + "\n"


if __name__ == "__main__":
    dest = Path(__file__).resolve().parents[1] / "crates/cast-plugins-builtin/data/emoji.tsv"
    dest.parent.mkdir(exist_ok=True)
    dest.write_bytes("".join(generate()).encode("utf-8"))
