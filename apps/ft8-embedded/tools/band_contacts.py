#!/usr/bin/env python3
"""Write CALL,BAND of past contacts, for the console's marks of entities by band.

Inputs are ADIF files (WSJT-X, or a report downloaded from LoTW) and TQSL's
uploaded.db. All of them together make up the output.
"""

import argparse
import re
import sqlite3
from pathlib import Path

FIELD = re.compile(r"<([A-Za-z_]\w*)(?::(\d+)(?::\w)?)?>")
# Own callsign, band, callsign, frequency, mode, date and time without separators.
# The band tells where the frequency starts after a callsign such as JA1ABC/1.
MEGAHERTZ = {"160M": "1", "80M": "3", "40M": "7", "30M": "10", "20M": "14", "17M": "18",
             "15M": "21", "12M": "24", "10M": "2[89]", "6M": "5[0-4]", "2M": "14[4-8]"}
UPLOADED = re.compile("|".join(
    rf"(?P<b{i}>{band})(?P<c{i}>[A-Z0-9/]+){mhz}\.\d+[A-Z][A-Z0-9]*\d{{4}}-\d\d-\d\d\d\d:"
    for i, (band, mhz) in enumerate(MEGAHERTZ.items())))


def adif(path):
    text = path.read_text(encoding="utf-8", errors="replace")
    header = re.search(r"<eoh>", text, re.I)
    place = header.end() if header else 0
    fields = {}
    while match := FIELD.search(text, place):
        place = match.end()
        name = match[1].upper()
        if name == "EOR":
            if fields.get("CALL") and fields.get("BAND"):
                yield fields["CALL"], fields["BAND"]
            fields = {}
        elif match[2]:
            fields[name] = text[place : place + int(match[2])]
            place += int(match[2])


def uploaded(path, own):
    database = sqlite3.connect(f"{path.resolve().as_uri()}?mode=ro", uri=True)
    for (contact,) in database.execute("select tContact from QSOs"):
        match = UPLOADED.match(contact.removeprefix(own)) if contact.startswith(own) else None
        if match is None:
            raise ValueError(f"cannot read a contact in {path}")
        band, call = (text for text in match.groups() if text)
        yield call, band


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--own", default="", help="own callsign, needed for uploaded.db")
    cli.add_argument("output", type=Path)
    cli.add_argument("inputs", type=Path, nargs="+")
    args = cli.parse_args()
    found = set()
    for path in args.inputs:
        rows = uploaded(path, args.own) if path.suffix == ".db" else adif(path)
        found.update((call.strip().upper(), band.strip().lower()) for call, band in rows)
    lines = "".join(f"{call},{band}\n" for call, band in sorted(found))
    args.output.write_text(lines, encoding="utf-8", newline="\n")
    print(f"{len(found)} stations and bands written to {args.output}")


if __name__ == "__main__":
    main()
