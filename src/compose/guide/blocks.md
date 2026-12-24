# Blocks

Each block is `{"type": ...}`. A plain string is Markdown. Any block takes `gap`, the space above in points; leave it alone unless something needs it.

Texts accept inline Markdown (`**bold**`, `*italic*`, `` `code` ``, `[link](https://...)`, `$x^2$`, `[^note]`) and `<u>`, `<mark>`, `<sub>`, `<sup>`, `<small>`, `<kbd>`, `<br>`, `<span style="color:#b00">`. They can also be a list of spans: `[{"text": "Total", "bold": true, "color": "#8c1c2b", "link": "#anchor"}]`.

## Text

- `heading`: `text`, `level` 1-6, `id` (for `#id` links), `toc`, `numbered`, `align`, `color`.
- `paragraph`: `text`, `size` (tiny, small, normal, large, huge, display), `align` (left, center, right, justify), `color`, `muted`, `indent`, `drop_cap`, `keep_with_next`.
- `lead`: larger opening paragraph.
- `list`: `items`, `style` (bullet, number, letter, roman, check, dash, none), `start`, `loose`. An item is text or `{text, checked, items, blocks}`.
- `quote`: `text`, `author`. Short ones become a pull quote.
- `callout`: `kind` (note, tip, important, warning, danger, success), `title`, `text`, `blocks`.
- `code`: `code`, `language`, `title`, `numbers`.
- `math`: `tex`, `label`, `scale`. LaTeX: fractions, roots, sums, integrals, matrices, cases, aligned, Greek, accents.

## Data

- `table`: `columns` (text or `{header, align, width}`), `rows` (lists, or `{cells, fill, bold}`), `footer`, `caption`, `style` (lines, striped, grid), `compact`, `font_scale`, `row_headers`, `full_width`. A cell is text or `{text, align, color, fill, colspan, bold, image, image_height}`. Numbers go to the right by themselves. The header repeats in each page.
- `chart`: see the topic `charts`.
- `stats`: `items` with `{label, value, delta, trend, good, note, spark}`, `columns`, `boxed`. `good` says if a change is good, as in costs that go down. `spark` is a list of numbers.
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
