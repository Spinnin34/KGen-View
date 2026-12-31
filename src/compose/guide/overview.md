# Creating PDFs with KGen View

`pdf_create` turns a description into a finished document: real typography, vector charts, photos, links, outline and accessibility tags. Read this page before the first document. Other topics: `design`, `images`, `blocks`, `charts`, `markdown`, `examples`.

## How to work

1. Decide who reads it and what they must take from it. Gather the real content and the real photos first.
2. Pick one theme and, at most, change its `accent`. Do not restyle every block.
3. Call `pdf_create` with `preview: true`. **Look at the pages** and fix what is wrong: a page nearly empty, a photo cropped badly, a title that breaks in an ugly place.
4. Read `warnings`: each one is a real defect, such as an unknown field or a blurred photo.
5. Give the file to the user only when the pages look finished.

## The description

```json
{
  "title": "Annual report",
  "subtitle": "What changed in 2026",
  "author": "Lucía Ferrer",
  "date": "today",
  "lang": "en",
  "theme": "corporate",
  "cover": {"image": "C:/photos/harbour.jpg", "label": "Report no. 12"},
  "toc": true,
  "content": [
    {"type": "heading", "text": "Results"},
    "Plain strings are **Markdown**.",
    {"type": "chart", "kind": "bar", "data": [["Q1", 820], ["Q2", 910]]}
  ]
}
```

`content` is a list of blocks; `markdown` can replace it or go before it.

| Field | Meaning |
|---|---|
| `title`, `subtitle`, `author` or `authors`, `description`, `keywords` | Shown in the document and stored in its properties |
| `date` | Any text; `"today"` writes the date in the language |
| `lang` | `es` by default. Sets hyphenation, number format, quotation marks and automatic words. Always set it |
| `theme` | A name or an object, see below |
| `page` | `size` (a3, a4, a5, a6, letter, legal, tabloid, slide, slide-4:3, square, or [width, height] in points), `orientation`, `margins` (points, or top/right/bottom/left), `columns` 1-4, `gutter` |
| `cover` | `true` or `{style, title, subtitle, label, footer, image, logo, color}` |
| `toc` | `true` or `{title, depth, own_page}` |
| `header`, `footer` | Text, `false`, or `{left, center, right, logo, line}` with `{page}`, `{pages}`, `{title}`, `{section}`, `{date}` |
| `show_title` | `false` hides the title block in documents without cover |
| `number_headings`, `hyphenate` | `true` or `false` |
| `watermark` | Text or `{text, color, opacity}` |
| `border` | `true` or a color: double frame, only for certificates |
| `notes` | `{"name": "text"}` for footnotes, cited with `[^name]` |
| `fonts` | Paths of font files to use in `theme` |
| `image_dpi`, `image_quality` | 300 and 90. Larger photos are reduced to this resolution |
| `standard` | `tagged` (default), `pdf/a-2b`, `pdf/a-2a`, `pdf/a-3b`, `pdf/ua-1`, `pdf/a-2a+ua-1`. Archive standards do not allow some features; the error explains which |

Lengths are points (72 per inch) and widths of images are fractions of the column, from 0 to 1. Relative paths start in the folder of the output file.

## Themes

- `corporate`: navy, Segoe UI Variable. Reports, proposals, invoices.
- `modern`: black, white and vermilion, Bahnschrift titles on a grid. Products, studios, brands.
- `elegant`: Palatino and bronze. Certificates, menus, premium proposals.
- `minimal`: black and white. Letters, resumes, contracts, portfolios.
- `academic`: Cambria, justified, numbered, book tables. Papers and theses.
- `editorial`: Sitka in its display cut and burgundy. Magazines, essays, photo stories.
- `tech`: graphite and green, compact, grid tables. Manuals and documentation.
- `nature`: forest green, Constantia titles. Food, travel, health, education.

As an object: `{"base": "modern", "accent": "#0b5d4e", "font_size": 10.5}`. It also takes `primary`, `text`, `muted`, `line`, `surface`, `paper`, `heading_font`, `body_font`, `code_font`, `line_height`, `radius`, `heading_weight`, `justify`, `heading_colors` (one for each level), `headings` (plain, rule) and `tables` (lines, striped, grid).

If the user has a brand, use its color as `accent` (and `primary` if it is dark) and its logo in the cover and the header.

## Covers

- `type`: only letters, large, over a color or over paper. The default without a photo.
- `photo`: the photo above and the title below on paper. The safest one with any photo.
- `full`: the photo in the whole page with the title over its lower part. Needs a calm lower part.
- `split`: title on the left, photo on the right half. Needs a photo that survives a tall crop.
- `inset`: the photo with margins, like a catalogue.
- `minimal`: small, centered and quiet.

Skip the cover in documents of one or two pages, such as letters, invoices and resumes.
