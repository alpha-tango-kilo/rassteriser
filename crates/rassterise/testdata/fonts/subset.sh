#!/usr/bin/env bash
# Regenerate the test fonts: DejaVu Sans and Serif cut down to the glyphs of
# "Hello World", which is all the tests render. Needs uv and the system's
# DejaVu fonts.
set -o errexit -o nounset -o pipefail

cd "$(dirname "$(readlink --canonicalize "$0")")"
for font in DejaVuSans DejaVuSerif; do
    uvx --quiet --from fonttools pyftsubset \
        "/usr/share/fonts/truetype/dejavu/$font.ttf" \
        --text="Hello World" \
        --output-file="$font.ttf" \
        --no-hinting \
        --layout-features='' \
        --name-IDs=0,1,2,4,6,7 \
        --name-languages=0x409 \
        --no-glyph-names \
        --drop-tables+=FFTM,GDEF,GPOS,GSUB,MATH,kern,gasp
done
