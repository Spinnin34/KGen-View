# Blocks

Each block is `{"type": ...}`. A plain string is Markdown. Any block takes `gap`, the space above in points; leave it alone unless something needs it.

Texts accept inline Markdown (`**bold**`, `*italic*`, `` `code` ``, `[link](https://...)`, `$x^2$`, `[^note]`) and `<u>`, `<mark>`, `<sub>`, `<sup>`, `<small>`, `<kbd>`, `<br>`. They can also be a list of spans: `[{"text": "Total", "bold": true, "color": "#8c1c2b", "link": "#anchor"}]`.

## Color

- Any color is `#rrggbb`, `rgb(200, 30, 30)` or a name: black, white, gray, silver, red, crimson, maroon, coral, orange, amber, gold, yellow, olive, lime, green, teal, turquoise, cyan, sky, blue, navy, indigo, purple, violet, magenta, pink, brown, beige. The names in Spanish also work.
- Some words: `<span style="color:red">late</span>`, `<mark>` for a yellow marker, `<mark color="#cfe8ff">` for another one. The style also takes `background`, `font-size` (points), `font-weight`, `font-style` and `text-decoration`.
- In spans: `color`, `highlight` (`true` or a color) and `size` in points.
- Whole blocks: `color` in `heading`, `paragraph`, `list` (and `marker_color` for its numbers and bullets), `quote`, `callout` and the items of `stats`. In a `table`, `header_fill`, `header_color`, and `color` in a column, a row or a cell.
- All the headings: `heading_colors` in `theme`, a color for each level.

Use color to say something, such as a delay or a total, and the same one for the same thing. Text that is hard to read gives a warning.

## Text

- `heading`: `text`, `level` 1-6, `id` (for `#id` links), `toc`, `numbered`, `align`, `color`.
- `paragraph`: `text`, `size` (tiny, small, normal, large, huge, display), `align` (left, center, right, justify), `color`, `muted`, `indent`, `drop_cap`, `keep_with_next`.
- `lead`: larger opening paragraph.
- `list`: `items`, `style` (bullet, number, letter, roman, check, dash, none), `start`, `loose`, `color`, `marker_color`. An item is text or `{text, checked, items, blocks}`.
- `quote`: `text`, `author`, `color`. Short ones become a pull quote.
- `callout`: `kind` (note, tip, important, warning, danger, success), `title`, `text`, `blocks`, `color`.
- `code`: `code`, `language`, `title`, `numbers`.
- `math`: `tex`, `label`, `scale`. LaTeX: fractions, roots, sums, integrals, matrices, cases, aligned, Greek, accents.

## Data

- `table`: `columns` (text or `{header, align, width, color}`), `rows` (lists, or `{cells, fill, bold, color}`), `footer`, `caption`, `style` (lines, striped, grid), `header_fill`, `header_color`, `compact`, `font_scale`, `row_headers`, `full_width`. A cell is text or `{text, align, color, fill, colspan, bold, image, image_height}`. Numbers go to the right by themselves. The header repeats in each page.
- `chart`: see the topic `charts`.
- `stats`: `items` with `{label, value, delta, trend, good, note, spark, color}`, `columns`, `boxed`. `good` says if a change is good, as in costs that go down. `spark` is a list of numbers.
- `key_value`: `items` (object or pairs), `columns`, `layout` (side, stacked), `lines`.
- `totals`: `items` with `{label, value, strong}`, `width`. Goes under a table of prices.
- `progress`: `items` with `{label, value, max, text, color}`.
- `timeline`: `items` with `{date, title, text, blocks}`.
- `steps`: `items` with `{title, text, blocks}`, numbered.

## Pictures

`image`, `gallery`, `feature`, `hero`, `svg` (`svg` code or `path`, `alt`, `width`, `align`, `caption`), `qr` (`data`, `size`, `align`, `caption`). See the topic `images`. `svg` is good for diagrams that you draw yourself.

## Layout

- `columns`: `columns` is a list of lists of blocks, with `widths` (proportions such as `[2, 3]`), `column_gap` and `vertical` (top, center). Its content stays in one page.
- `card`: `title`, `label`, `text`, `blocks`, `image`, `style` (line, fill, outline), `fill`, `accent`, `padding`.
- `group`: the same as a card without any look; `keep_together`.
- `banner`: closing message over a color. `title`, `text`, `blocks`, `fill`, `align`.
- `button`: `text`, `url`, `fill`, `align`.
- `signature`: `items` with `{name, role, date, image}`.
- `divider`, `spacer` (`height`), `page_break`, `toc`, `markdown` (`text`).
- `section`: only at the first level. `blocks`, `columns`, `gutter`, `landscape`, `page_size`, `margin`, `background`, `image`, `veil`, `vertical` (top, center, bottom), `new_page`, `bare` (no header or footer). For wide tables, slides and chapter openings.
