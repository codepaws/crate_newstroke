# Stroke-font Prefix Operator Semantics

This document describes observable geometric behaviour only.

## Prefix Transformations

| Prefix  | Transformation                                                                          |
| ------- | --------------------------------------------------------------------------------------- |
| `!`     | Mirror the glyph about the vertical axis.                                               |
| `-`     | Mirror the glyph about the horizontal axis using the lowercase letter reference height. |
| `=`     | Mirror the glyph about the horizontal axis using the uppercase letter reference height. |
| `~`     | Mirror the glyph about the horizontal axis using the symbol reference height.           |
| `+`     | Rotate the glyph 180° using the lowercase letter reference height.                      |
| `%`     | Rotate the glyph 180° using the uppercase letter reference height.                      |
| `*`     | Rotate the glyph 180° using the symbol reference height.                                |
| `^`     | Apply superscript vertical positioning.                                                 |
| `` ` `` | Mirror the glyph about the vertical axis, then apply superscript vertical positioning.  |
| `.`     | Apply subscript vertical positioning.                                                   |
| `,`     | Mirror the glyph about the vertical axis, then apply subscript vertical positioning.    |

---

