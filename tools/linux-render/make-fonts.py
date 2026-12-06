#!/usr/bin/env python3
"""Write copies of URW Nimbus Sans renamed to "Helvetica Neue".

GPUI on Linux finds fonts through cosmic-text/fontdb, which matches the
family name exactly and ignores fontconfig <alias> rules, so an alias alone
can't satisfy hearth's `FONT = "Helvetica Neue"`. Nimbus Sans is a
metric-compatible Helvetica clone, so layouts stay close to the Mac.

usage: make-fonts.py <out-dir>   (needs fontTools; only needed when the fonts are missing; render.sh runs it via uv)
"""
import pathlib
import sys

from fontTools.ttLib import TTFont

SRC = pathlib.Path("/usr/share/fonts/opentype/urw-base35")
FAMILY = "Helvetica Neue"
STYLES = {
    "Regular": "NimbusSans-Regular.otf",
    "Bold": "NimbusSans-Bold.otf",
    "Italic": "NimbusSans-Italic.otf",
    "Bold Italic": "NimbusSans-BoldItalic.otf",
}


def main() -> None:
    out = pathlib.Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    for style, file in STYLES.items():
        font = TTFont(SRC / file)
        name = font["name"]
        ps = "HelveticaNeue-" + style.replace(" ", "") if style != "Regular" else "HelveticaNeue"
        for record in list(name.names):
            if record.nameID in (16, 17, 21, 22):  # typographic/WWS names would win over ID 1
                name.removeNames(nameID=record.nameID)
        for name_id, value in (
            (1, FAMILY),
            (2, style),
            (3, f"kiln-render: {ps} (Nimbus Sans)"),
            (4, f"{FAMILY} {style}" if style != "Regular" else FAMILY),
            (6, ps),
        ):
            name.setName(value, name_id, 3, 1, 0x409)
            name.setName(value, name_id, 1, 0, 0)
        if "CFF " in font:
            cff = font["CFF "].cff
            cff.fontNames = [ps]
            top = cff.topDictIndex[0]
            top.FamilyName = FAMILY
            top.FullName = f"{FAMILY} {style}"
        font.save(out / f"{ps}.otf")
        print(out / f"{ps}.otf")


if __name__ == "__main__":
    main()
