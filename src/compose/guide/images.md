# Images

Any picture that KGen View opens works: JPEG, PNG, WebP, HEIC, AVIF, JPEG XL, TIFF, GIF, SVG, DDS, OpenEXR and more. Give the path of a local file, or `data:image/png;base64,...` in `data`. Web addresses are not downloaded.

Photos are turned by their EXIF orientation, cropped without stretching and reduced to 300 dpi, so large originals are fine. Small ones produce a warning: enlarge them first with `image_upscale`.

## Treatment

These fields work in `image`, in each picture of `gallery`, and in the `image` of `cover`, `feature`, `hero`, `card`, `section` and table cells (write it as an object with `path`).

| Field | Meaning |
|---|---|
| `alt` | Description for people who cannot see it. Always give it |
| `focus` | What must stay when it is cropped: `top`, `left`, `bottom-right`..., or `[x, y]` from 0 to 1 |
| `crop` | `[left, top, right, bottom]` parts removed, from 0 to 1 |
| `fit` | `cover` fills the box and crops; `contain` shows it whole |
| `filter` | `mono`, `sepia`, `duotone` (colors of the theme) or `["#dark", "#light"]` |
| `rotate`, `flip` | 90, 180, 270; `true` for a mirror |

`filter: "mono"` or `"duotone"` makes photos of different origins look like a set.

## `image`

```json
{"type": "image", "path": "harbour.jpg", "alt": "The harbour at dawn", "caption": "The new quay, in May.", "width": 0.8, "ratio": "3:2"}
```

- `width`: fraction of the column. `height`: points. `ratio`: `"16:9"`, `"4:5"`, `1.5`; crops to that shape.
- `align`: left, center, right. `radius`, `circle`, `border`, `link`.
- `bleed: true`: from side to side of the paper; at the start of a page it also reaches the top.
- `bleed: "page"`: a photo alone in a whole page. Put it between chapters, not in the middle of a paragraph sequence: the page before it ends there, and a warning says when it stays almost empty.
- `wrap: "left"` or `"right"`: the photo stays on that side and the next paragraphs flow around it. Good with `width` from 0.35 to 0.5.
- `caption_position: "side"`: the caption in a narrow column next to the photo.
- `marks`: numbers over the picture with their explanation below, for screenshots and products: `[{"x": 0.2, "y": 0.4, "text": "Search"}]`.
- `numbered: false`: caption without "Figure 1.".

## `gallery`

```json
{"type": "gallery", "images": ["a.jpg", {"path": "b.jpg", "alt": "...", "caption": "..."}], "layout": "justified"}
```

- `justified` (default): rows of equal height, nothing is cropped. The best one for mixed photos. `row_height` changes the size.
- `grid`: equal cells, `columns` and `ratio`. For products and portraits.
- `mosaic`: 3 to 5 photos, the first one large.
- `logos`: logos with the same visual size.
- `spacing`, `radius`, `bleed`, `caption` for the group.

## Photos with text

- `feature`: photo and text side by side with the same height. `image`, `side` (left, right), `share` (width of the photo, 0.5), `ratio`, `bleed` (reaches the side of the paper), `vertical`, `title`, `text`, `blocks`.
- `hero`: text over a wide photo. `image`, `title`, `text`, `height` (part of the page; 1 is the whole page), `position` (bottom, center), `veil` (darkness under the text, 0.78), `color`.
- `card` with `image`: the photo over the text; `image_ratio`.
- `section` with `image`: a photo behind the whole page, with `veil`.
- Table cells: `{"image": "chair.jpg", "image_height": 40, "text": "Chair"}`.

## Choosing well

One large photo is worth more than four small ones. Give the best photo a `bleed` and the rest a normal width. Do not repeat a photo. Check in the preview that no face is cut and that text over photos reads well; if not, raise `veil` or use `feature`.
