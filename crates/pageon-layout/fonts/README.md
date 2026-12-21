# Bundled fonts

Liberation Fonts 2.1.5 (https://github.com/liberationfonts/liberation-fonts), SIL Open Font
License 1.1 (see `LICENSE`). Liberation Sans, Serif and Mono are metric-compatible with Arial, Times New Roman
and Courier New. Pageon uses the bundled faces on every host. Chromium can choose
additional system fonts for Arabic, CJK and emoji, which can change line heights.

## Script fallback

The following faces are unmodified from Google Fonts and covered by the [SIL Open Font License 1.1](LICENSE).
The links pin the source directories. Verify the bundled TTF files with `shasum -a 256`.

| Face | SHA-256 |
| --- | --- |
| [IBM Plex Sans Arabic](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/ibmplexsansarabic) | `6f611412270a132bbac838da9259d4c68569b4175f3b3b8fa3fa36a30b56dab9` |
| [M PLUS 1p](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/mplus1p) | `2f294ad496432b1608f070d310e3aa2adcf1de4af429f4901df97ec4bd361ed1` |
| [Noto Emoji](https://github.com/google/fonts/tree/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/notoemoji) | `de6c18832938afc99caf132b39d6a30a19bac7f2e812e28db2535b4608d27551` |

M PLUS 1p uses Japanese forms for shared Han characters. Noto Emoji is monochrome
and can use the same glyph for several variants of a profession.

## List markers

`moz-bullet-font.otf`: the list-marker font (family `Bullet`) from Blitz (blitz-dom
0.3.0-beta.4 `assets/moz-bullet-font.otf`, MIT OR Apache-2.0), derived from Mozilla's bullet
font (Mozilla Public License 2.0, https://mozilla.org/MPL/2.0/).
