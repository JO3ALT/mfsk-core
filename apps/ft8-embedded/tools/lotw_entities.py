#!/usr/bin/env python3
"""Export confirmed LoTW DXCC entities and their reference prefixes."""

import argparse
import csv
import json
import re
import unicodedata
from email import policy
from email.parser import BytesParser
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urlsplit
from urllib.request import urlopen


REFERENCE = (
    "https://raw.githubusercontent.com/k0swe/dxcc-json/"
    "d9b36ad02e212ae2d2207422ffc5a373bfb67a26/dxcc.json"
)

# LoTW labels that differ from the DXCC reference names.
ENTITY_CODES = {
    "FEDERAL REPUBLIC OF GERMANY": 230,
    "FIJI ISLAND": 176,
    "KINGDOM OF ESWATINI": 468,
    "MADEIRA ISLAND": 256,
    "MAURITIUS ISLAND": 165,
    "OGASAWARA": 192,
    "REPUBLIC OF KOREA": 137,
    "REPUBLIC OF NAOERO": 157,
    "REPUBLIC OF SOUTH AFRICA": 462,
    "REUNION ISLAND": 453,
    "RODRIGUEZ ISLAND": 207,
    "SLOVAK REPUBLIC": 504,
}


class AwardTable(HTMLParser):
    def __init__(self):
        super().__init__()
        self.depth = 0
        self.award_depth = None
        self.found_header = False
        self.cells = None
        self.cell = None
        self.confirmed = False
        self.entities = []

    def handle_starttag(self, tag, attrs):
        if tag == "table":
            self.depth += 1
        elif tag == "tr":
            self.cells = []
            self.confirmed = False
        elif tag in ("td", "th") and self.cells is not None:
            self.cell = []
        elif tag == "a" and self.award_depth == self.depth and self.cells:
            href = dict(attrs).get("href") or ""
            if urlsplit(href).path.rstrip("/").rsplit("/", 1)[-1] == "qsodetail":
                self.confirmed = True

    def handle_data(self, data):
        if self.cell is not None:
            self.cell.append(data)

    def handle_endtag(self, tag):
        if tag in ("td", "th") and self.cell is not None:
            self.cells.append(" ".join("".join(self.cell).split()))
            self.cell = None
        elif tag == "tr" and self.cells is not None:
            if self.cells and self.cells[0].casefold() == "dxcc entity":
                self.award_depth = self.depth
                self.found_header = True
            elif self.cells and self.award_depth == self.depth and self.confirmed:
                self.entities.append(self.cells[0])
            self.cells = None
        elif tag == "table":
            if self.award_depth == self.depth:
                self.award_depth = None
            self.depth -= 1


def read_html(path):
    raw = path.read_bytes()
    if path.suffix.lower() in (".mht", ".mhtml") or raw.startswith(b"From: <Saved by"):
        part = BytesParser(policy=policy.default).parsebytes(raw).get_body(preferencelist=("html",))
        if part is None:
            raise ValueError("MHTML has no HTML part")
        return part.get_content()
    if raw.startswith((b"\xff\xfe", b"\xfe\xff")):
        return raw.decode("utf-16")
    charset = re.search(rb"charset\s*=\s*['\"]?([\w-]+)", raw[:8192], re.I)
    if charset:
        return raw.decode(charset[1].decode("ascii"), errors="replace").lstrip("\ufeff")
    try:
        return raw.decode("utf-8-sig")
    except UnicodeDecodeError:
        return raw.decode("cp1252")


def normalize(name):
    name = unicodedata.normalize("NFKD", name.upper())
    name = "".join(ch for ch in name if not unicodedata.combining(ch))
    name = name.replace("(DELETED)", "").replace("&", " AND ")
    name = re.sub(r"\b(?:IS|I)\.", "ISLAND", name)
    name = re.sub(r"\bISLANDS\b", "ISLAND", name)
    name = re.sub(r"\bST\b", "SAINT", name)
    return " ".join(re.findall(r"[A-Z0-9]+", name))


def export_rows(entities, reference):
    by_code = {row["entityCode"]: row for row in reference}
    by_name = {}
    for row in reference:
        by_name.setdefault((normalize(row["name"]), row["deleted"]), []).append(row)

    result, unresolved = [], []
    for entity in dict.fromkeys(entities):
        name = normalize(entity)
        deleted = entity.upper().endswith("(DELETED)")
        code = ENTITY_CODES.get(name) if not deleted else None
        matches = [by_code[code]] if code in by_code else by_name.get((name, deleted), [])
        if len(matches) != 1 or not matches[0]["prefix"]:
            unresolved.append(entity)
            continue
        prefixes = dict.fromkeys(
            prefix.strip() for prefix in matches[0]["prefix"].split(",") if prefix.strip()
        )
        result.append([entity, *prefixes])
    if unresolved:
        raise ValueError("No unique DXCC prefix match for: " + ", ".join(unresolved))
    return result


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("input", type=Path, help="saved LoTW HTML or MHTML")
    cli.add_argument("output", type=Path, help="headerless UTF-8 CSV")
    cli.add_argument("--prefix-db", type=Path, help="local dxcc.json for offline runs")
    args = cli.parse_args()

    try:
        if args.input.resolve() == args.output.resolve():
            raise ValueError("input and output must be different files")
        table = AwardTable()
        table.feed(read_html(args.input))
        if not table.found_header:
            raise ValueError("no DXCC Entity table found")
        if args.prefix_db:
            reference = json.loads(args.prefix_db.read_text(encoding="utf-8-sig"))
        else:
            with urlopen(REFERENCE, timeout=20) as response:
                reference = json.load(response)
        rows = export_rows(table.entities, reference["dxcc"])
        with args.output.open("w", encoding="utf-8", newline="") as output:
            csv.writer(output).writerows(rows)
    except (OSError, ValueError, KeyError, TypeError) as exc:
        cli.exit(1, f"{cli.prog}: {exc}\n")
    print(f"{len(rows)} entities written to {args.output}")


if __name__ == "__main__":
    main()
