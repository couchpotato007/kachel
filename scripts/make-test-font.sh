#!/usr/bin/env bash
# make-test-font.sh OUTDIR: writes the two test fonts of the golden suite and the demo, "Kachel Mono" regular and bold, made
# from DejaVu Sans Mono (fonts-dejavu-core, Bitstream Vera licence: changed copies must not carry its names). The copies keep
# printable ASCII only, drop the hinting and the layout tables, and get the family name "Kachel Mono". The licence text is
# written beside them (LICENSE-DejaVu.txt) with the notices that the licence requires. Needs nix (fonttools from nixpkgs).
set -euo pipefail
out=${1:?usage: make-test-font.sh OUTDIR}
src=/usr/share/fonts/truetype/dejavu
lic=/usr/share/doc/fonts-dejavu-core/copyright
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# The interpreter of the fonttools package and its site-packages (both named by the ttx launcher).
nix shell --inputs-from "$(dirname "$0")/.." nixpkgs#python3Packages.fonttools -c sh -c \
  'w="$(dirname "$(which ttx)")/.ttx-wrapped"; sp=$(grep -o "/nix/store[^'"'"']*site-packages" "$w" | head -1)
   PYTHONPATH="$sp" exec "$(sed -n 1p "$w" | cut -c3-)" - "$@"' sh "$src" "$out" "$tmp" <<'PY'
import shutil, subprocess, sys
from fontTools.ttLib import TTFont
src, out, tmp = sys.argv[1:4]
# name IDs that carry the family's names, and the new text for each
RENAME = {1: "Kachel Mono", 3: "Kachel Mono", 4: "Kachel Mono", 6: "KachelMono"}
for style, file, sub in (("Regular", "DejaVuSansMono.ttf", "Regular"), ("Bold", "DejaVuSansMono-Bold.ttf", "Bold")):
    stage = f"{tmp}/{style}.ttf"
    subprocess.run([shutil.which("pyftsubset"), f"{src}/{file}", "--unicodes=U+0020-007E", "--no-hinting",
                    "--drop-tables+=GPOS,GSUB,GDEF,kern,DSIG,hdmx,VDMX,LTSH,gasp,FFTM",
                    "--layout-features=", f"--output-file={stage}"], check=True)
    font = TTFont(stage)
    font.recalcTimestamp = False  # the same bytes on every run
    name = font["name"]
    # Keep the names of the family and the style; drop the copyright, trademark, designer and description records.
    keep = []
    for rec in name.names:
        if rec.nameID in RENAME:
            rec.string = {4: f"Kachel Mono {sub}", 6: f"KachelMono-{sub}"}.get(rec.nameID, RENAME.get(rec.nameID))
            keep.append(rec)
        elif rec.nameID in (2, 17):
            rec.string = sub
            keep.append(rec)
    name.names = keep
    font.save(f"{out}/KachelMono-{style}.ttf")
PY
cp "$lic" "$out/LICENSE-DejaVu.txt"
