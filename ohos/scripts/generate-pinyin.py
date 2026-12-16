#!/usr/bin/env python3
"""Generate the compact offline Pinyin-to-Hanzi table used by the OHOS client.

The source is Unicode 17.0.0 Unihan.  GB2312 defines the deliberately bounded
set of Simplified Chinese characters shipped in the app.  No third-party Python
packages are required, and normal application builds use only the generated ETS
file, so they neither run this script nor access the network.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import re
import sys
import unicodedata
import urllib.request
import zipfile
from collections import defaultdict
from pathlib import Path


UNICODE_VERSION = "17.0.0"
UNIHAN_URL = f"https://www.unicode.org/Public/{UNICODE_VERSION}/ucd/Unihan.zip"
UNIHAN_SHA256 = "f7a48b2b545acfaa77b2d607ae28747404ce02baefee16396c5d2d7a8ef34b5e"
OUTPUT = Path(__file__).resolve().parents[1] / "entry/src/main/ets/utils/PinyinData.ets"


def normalize_pinyin(value: str) -> str:
    """Remove tone marks and represent ü with the keyboard-friendly v."""
    value = value.lower().replace("u:", "ü")
    # Preserve the umlaut distinction before stripping combining tone marks.
    value = value.translate(str.maketrans({"ü": "v", "ǖ": "v", "ǘ": "v", "ǚ": "v", "ǜ": "v"}))
    decomposed = unicodedata.normalize("NFD", value)
    plain = "".join(c for c in decomposed if unicodedata.category(c) != "Mn")
    return plain


def gb2312_hanzi() -> dict[str, tuple[int, int]]:
    """Return every GB2312 Han character with (level, encoding order)."""
    chars: dict[str, tuple[int, int]] = {}
    order = 0
    for high in range(0xA1, 0xFF):
        for low in range(0xA1, 0xFF):
            try:
                char = bytes((high, low)).decode("gb2312")
            except UnicodeDecodeError:
                continue
            if len(char) == 1 and "\u4e00" <= char <= "\u9fff":
                # GB2312 level one is the common-character, Pinyin-ordered area.
                chars[char] = (1 if high <= 0xD7 else 2, order)
                order += 1
    return chars


def read_source(path: Path | None) -> bytes:
    if path is not None:
        data = path.read_bytes()
    else:
        print(f"Downloading {UNIHAN_URL}", file=sys.stderr)
        with urllib.request.urlopen(UNIHAN_URL) as response:
            data = response.read()
    digest = hashlib.sha256(data).hexdigest()
    if digest != UNIHAN_SHA256:
        raise SystemExit(f"Unihan.zip SHA-256 mismatch: expected {UNIHAN_SHA256}, got {digest}")
    return data


def records(zipped: zipfile.ZipFile, name: str):
    for raw in zipped.read(name).decode("utf-8").splitlines():
        if not raw or raw.startswith("#"):
            continue
        codepoint, prop, value = raw.split("\t", 2)
        yield chr(int(codepoint[2:], 16)), prop, value


def build(data: bytes) -> dict[str, list[str]]:
    gb = gb2312_hanzi()
    pinlu: dict[str, dict[str, int]] = defaultdict(dict)
    mandarin: dict[str, str] = {}
    grades: dict[str, int] = {}
    traditional: set[str] = set()

    with zipfile.ZipFile(io.BytesIO(data)) as zipped:
        for char, prop, value in records(zipped, "Unihan_Readings.txt"):
            if char not in gb:
                continue
            if prop == "kHanyuPinlu":
                for reading, frequency in re.findall(r"([^\s()]+)\((\d+)\)", value):
                    pinyin = normalize_pinyin(reading)
                    pinlu[char][pinyin] = pinlu[char].get(pinyin, 0) + int(frequency)
            elif prop == "kMandarin":
                mandarin[char] = normalize_pinyin(value.split()[0])

        for char, prop, value in records(zipped, "Unihan_DictionaryLikeData.txt"):
            if char in gb and prop == "kGradeLevel":
                grades[char] = int(value)

        for char, prop, _value in records(zipped, "Unihan_Variants.txt"):
            if char in gb and prop == "kSimplifiedVariant":
                traditional.add(char)

    candidates: dict[str, list[str]] = defaultdict(list)
    syllable_frequency: dict[str, int] = defaultdict(int)
    missing: list[str] = []
    for char in gb:
        readings = dict(pinlu.get(char, {}))
        default = mandarin.get(char)
        if default:
            readings.setdefault(default, 0)
        if not readings:
            missing.append(char)
            continue
        for pinyin, frequency in readings.items():
            candidates[pinyin].append(char)
            syllable_frequency[pinyin] += frequency

    if missing:
        raise SystemExit(f"GB2312 Han characters without Mandarin readings: {''.join(missing)}")

    result: dict[str, list[str]] = {}
    # The floating T9 keyboard cycles syllables that share the same digit code.
    # Preserve global spoken frequency here so the first cycle is useful.
    for pinyin in sorted(candidates, key=lambda p: (-syllable_frequency[p], p)):
        # Prefer common readings, then taught and simplified characters in GB2312 order.
        result[pinyin] = sorted(candidates[pinyin], key=lambda c: (
            -pinlu[c].get(pinyin, 0), grades.get(c, 99), c in traditional, gb[c]
        ))
    return result


def validate(table: dict[str, list[str]]) -> None:
    gb = gb2312_hanzi()
    covered = {char for chars in table.values() for char in chars}
    if len(covered) != len(gb) or set(gb) != covered:
        raise SystemExit(f"coverage mismatch: {len(covered)} of {len(gb)} GB2312 Han characters")
    if len(covered) < 6_000:
        raise SystemExit(f"too few Han characters: {len(covered)}")
    if any("ü" in pinyin or re.search(r"[^a-z]", pinyin) for pinyin in table):
        raise SystemExit("Pinyin keys must contain lowercase ASCII letters only")
    if any(len(chars) != len(set(chars)) for chars in table.values()):
        raise SystemExit("duplicate character in a Pinyin candidate list")

    expected = {
        "你": ("ni",), "好": ("hao",), "我": ("wo",), "是": ("shi",),
        "的": ("de", "di"), "了": ("le", "liao"), "他": ("ta",),
        "中": ("zhong",), "文": ("wen",), "国": ("guo",), "输": ("shu",),
        "入": ("ru",), "法": ("fa",), "重": ("zhong", "chong"),
        "长": ("zhang", "chang"), "行": ("xing", "hang"),
        "乐": ("le", "yue"), "还": ("hai", "huan"),
        "得": ("de", "dei"), "女": ("nv",), "绿": ("lv",),
    }
    for char, readings in expected.items():
        for pinyin in set(readings):
            if char not in table.get(pinyin, []):
                raise SystemExit(f"expected {char} in {pinyin} candidates")


def render(table: dict[str, list[str]]) -> str:
    lines = [
        "// Generated by ohos/scripts/generate-pinyin.py from Unicode 17.0.0 Unihan.",
        "// Unicode data license: ohos/entry/src/main/resources/rawfile/UNICODE-LICENSE.txt",
        "// Pinyin uses v for ü so it can be entered directly on the floating keyboard.",
        "export const PINYIN_DATA: string[] = [",
    ]
    for pinyin, chars in table.items():
        lines.append(f"  '{pinyin} {''.join(chars)}',")
    lines.append("];\n")
    return "\n".join(lines)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--unihan", type=Path, help="use an already downloaded Unicode 17 Unihan.zip")
    parser.add_argument("--output", type=Path, default=OUTPUT)
    args = parser.parse_args()
    table = build(read_source(args.unihan))
    validate(table)
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(render(table), encoding="utf-8")
    covered = len({char for chars in table.values() for char in chars})
    print(f"Wrote {args.output}: {len(table)} Pinyin syllables, {covered} unique GB2312 Han characters")


if __name__ == "__main__":
    main()
