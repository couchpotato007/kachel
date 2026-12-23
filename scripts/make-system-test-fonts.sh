#!/usr/bin/env bash
# make-system-test-fonts.sh OUTDIR: writes the system fonts of the golden suite and the unit tests (M7-14, ADR 0079): a
# directory that `KACHEL_FONT_DIRS` names, so that the tests never read the fonts of the machine. The files are made from
# nixpkgs (pinned by flake.lock) and subset to the characters the tests use, all under the SIL OFL 1.1:
#
# KachelSans-Regular.ttf  "Kachel Sans": Liberation Sans regular, printable ASCII only.
# KachelCJK.ttc           "Kachel CJK": a collection of two faces (weight 400 and 700) of Noto Sans CJK, with printable
#                         ASCII and the three characters of "Japanese language". Both come from the variable font.
# KachelCJK-Bold.ttf      "Kachel CJK": the bold face of KachelCJK.ttc as a file of its own (sorts before it).
# KachelEmoji.ttf         "Kachel Emoji": Noto Color Emoji, the bitmap (CBDT) glyphs of U+1F600 and U+1F680 only.
# KachelVar.otf           "Kachel Var": Noto Sans CJK as a variable font (weight 100 to 900, 100 by default) with U+5909
#                         and U+5316 only.
#
# The copies get family names of their own, so no test can take them for an installed font, and their licence texts are
# written beside them with the notices that the licence requires. The script drops the hinting and the layout tables.
# Needs nix (fonttools from nixpkgs); the sources are fetched by the flake's nixpkgs.
set -euo pipefail
out=${1:?usage: make-system-test-fonts.sh OUTDIR}
repo=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$out"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
liberation=$(nix build --inputs-from "$repo" --no-link --print-out-paths nixpkgs#liberation_ttf)
cjk=$(nix build --inputs-from "$repo" --no-link --print-out-paths nixpkgs#noto-fonts-cjk-sans)
emoji=$(nix build --inputs-from "$repo" --no-link --print-out-paths nixpkgs#noto-fonts-color-emoji)
# The interpreter of the fonttools package and its site-packages (both named by the ttx launcher).
nix shell --inputs-from "$repo" nixpkgs#python3Packages.fonttools -c sh -c \
  'w="$(dirname "$(which ttx)")/.ttx-wrapped"; sp=$(grep -o "/nix/store[^'"'"']*site-packages" "$w" | head -1)
   PYTHONPATH="$sp" exec "$(sed -n 1p "$w" | cut -c3-)" - "$@"' sh "$liberation" "$cjk" "$emoji" "$out" "$tmp" <<'PY'
import shutil, subprocess, sys
from fontTools.ttLib import TTFont, TTCollection
from fontTools.varLib import instancer
liberation, cjk, emoji, out, tmp = sys.argv[1:6]
ASCII = "U+0020-007E"

def subset(src, dst, unicodes, extra=()):
    args = [shutil.which("pyftsubset"), src, f"--unicodes={unicodes}", "--no-hinting",
            "--drop-tables+=GPOS,GSUB,GDEF,kern,DSIG,hdmx,VDMX,LTSH,gasp,FFTM", "--layout-features=",
            f"--output-file={dst}", *extra]
    subprocess.run(args, check=True)

def rename(font, family, sub, weight=None):
    # The name records that name the family and its style; the copyright and designer records are dropped.
    name = font["name"]
    full = f"{family} {sub}"
    keep = []
    for rec in name.names:
        if rec.nameID in (1, 3, 4, 6, 16, 17, 2, 25):
            rec.string = {1: family, 3: f"{full};kachel", 4: full, 6: f"{family.replace(' ', '')}-{sub}",
                          16: family, 17: sub, 2: sub, 25: family.replace(" ", "")}[rec.nameID]
            keep.append(rec)
    name.names = keep
    font.recalcTimestamp = False  # the same bytes on every run
    if weight is not None:
        font["OS/2"].usWeightClass = weight

# Liberation Sans regular: printable ASCII
stage = f"{tmp}/sans.ttf"
subset(f"{liberation}/share/fonts/truetype/LiberationSans-Regular.ttf", stage, ASCII)
font = TTFont(stage)
rename(font, "Kachel Sans", "Regular", 400)
font.save(f"{out}/KachelSans-Regular.ttf")

# Noto Sans CJK, the variable font: subset, then the two named weights as static faces in one collection
stage = f"{tmp}/cjk-vf.otf"
cjk_stage = stage
subset(f"{cjk}/share/fonts/opentype/noto-cjk/NotoSansCJK-VF.otf.ttc", stage, f"{ASCII},U+65E5,U+672C,U+8A9E",
       extra=["--font-number=0"])
faces = []
for weight, sub in ((400, "Regular"), (700, "Bold")):
    font = TTFont(stage)
    static = instancer.instantiateVariableFont(font, {"wght": weight}, updateFontNames=False)
    rename(static, "Kachel CJK", sub, weight)
    faces.append(static)
ttc = TTCollection()
ttc.fonts = faces
ttc.save(f"{out}/KachelCJK.ttc")
# The bold face alone, as a file of its own: its name sorts before KachelCJK.ttc, so it is the first face of the family
# in the catalogue. A text in the regular weight must still draw the regular face (M7-14, the weight of a family).
bold = instancer.instantiateVariableFont(TTFont(cjk_stage), {"wght": 700}, updateFontNames=False)
rename(bold, "Kachel CJK", "Bold", 700)
bold.save(f"{out}/KachelCJK-Bold.ttf")

# The variable font itself, as the package of Noto Sans CJK installs it: its default weight is 100.
stage = f"{tmp}/var.otf"
subset(f"{cjk}/share/fonts/opentype/noto-cjk/NotoSansCJK-VF.otf.ttc", stage, "U+5909,U+5316", extra=["--font-number=0"])
font = TTFont(stage)
rename(font, "Kachel Var", "Regular")
font.save(f"{out}/KachelVar.otf")

# Noto Color Emoji (CBDT bitmaps): two glyphs
stage = f"{tmp}/emoji.ttf"
subset(f"{emoji}/share/fonts/noto/NotoColorEmoji.ttf", stage, "U+1F600,U+1F680")
font = TTFont(stage)
rename(font, "Kachel Emoji", "Regular", 400)
font.save(f"{out}/KachelEmoji.ttf")

# The licence texts: the copyright lines of each source font (its name ID 0, read from the file) above the text of the
# SIL Open Font License 1.1, which is the LICENSE file of the Liberation package in the nix store (the three sources are
# OFL 1.1: their name ID 13 says so). The copyright lines are printed, so that they can be checked against the notice.
def copyright(path):
    font = TTCollection(path).fonts[0] if path.endswith(".ttc") else TTFont(path)
    names = [r.toUnicode() for r in font["name"].names if r.nameID == 0 and r.platformID == 3 and r.langID == 0x409]
    lines = []
    for text in names:
        if text not in lines:
            lines.append(text)
    print("copyright (name ID 0) of", path.split("/")[-1], ":", " / ".join(lines))
    return "\n".join(lines)
ofl = open(f"{liberation}/share/doc/liberation-fonts-2.1.5/LICENSE").read()
ofl = ofl[ofl.index("SIL OPEN FONT LICENSE Version 1.1"):]
open(f"{out}/LICENSE-Liberation.txt", "w").write(
    "Liberation Sans (KachelSans-Regular.ttf, changed copy). Copyright notices of the source font:\n"
    + copyright(f"{liberation}/share/fonts/truetype/LiberationSans-Regular.ttf") + "\n\n" + ofl)
open(f"{out}/LICENSE-NotoSansCJK.txt", "w").write(
    "Noto Sans CJK (KachelCJK.ttc, KachelCJK-Bold.ttf and KachelVar.otf, changed copies). Copyright notices of the source font:\n"
    + copyright(f"{cjk}/share/fonts/opentype/noto-cjk/NotoSansCJK-VF.otf.ttc") + "\n\n" + ofl)
open(f"{out}/LICENSE-NotoColorEmoji.txt", "w").write(
    "Noto Color Emoji (KachelEmoji.ttf, changed copy). Copyright notices of the source font:\n"
    + copyright(f"{emoji}/share/fonts/noto/NotoColorEmoji.ttf") + "\n\n" + ofl)
PY
