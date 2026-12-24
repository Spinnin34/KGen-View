# Design: documents that do not look generated

The engine already takes care of hierarchy, spacing, hyphenation, widows and alignment. What makes a document look generic is what is put in it.

## Do

- **Write real content.** Specific titles ("Portugal triples its sales"), figures with their unit and comparison, names, dates. A title should say something, not just name a section.
- **Let one thing lead each page**: a photo, a figure or a sentence. The rest is quieter.
- **Use running text.** Two or three good paragraphs read better than nine bullet points.
- **Use few kinds of blocks.** A report needs headings, paragraphs, tables, charts and photos. The other blocks are for the moment that needs them.
- **Vary the rhythm with scale**: a wide photo, then text, then a short quote. Not with more boxes and colors.
- **Leave white space.** It is not a problem to fix.
- **One accent color.** It marks links, numbers and one highlight per page.

## Avoid

- Emojis and icons as decoration, in headings above all.
- Three equal cards with a title of two words and a vague sentence. If the content is a list, write a list; if it is a comparison, use a table.
- Rounded boxes, colored backgrounds and side bars around normal text.
- A `callout` in each section. One or two in a whole document.
- `stats` with invented or trivial figures. Without good figures, leave them out.
- Everything centered. Only certificates, invitations and short covers.
- Headings for a single line of text, and more than three levels.
- Filler: "In today's world...", "It is important to note...", conclusions that repeat the introduction.
- Invented data, quotes, people or logos. If something is missing, ask the user or leave a clear blank.
- Photos that only decorate. A photo shows the thing the text talks about.

## By kind of document

- **Report**: cover, table of contents from six pages on, a first page with the conclusions, one idea per chart with a title that states it, sources in footnotes.
- **Proposal or quote**: what the client gets, how much, when, and what they must do now. Prices in a `table` with `totals`.
- **Invoice**: no cover. `columns` with the title and the issuer, `key_value` for the data, `table`, `totals`.
- **Resume**: `minimal`, one or two pages, `timeline` for the jobs. No progress bars for skills.
- **Magazine, travel, portfolio**: `editorial` or `modern`. Photos with `bleed`, `drop_cap` in the first paragraph, `quote`, `gallery`.
- **Catalogue**: `gallery`, `card` with `image` in `columns`, tables with `image` in the cells.
- **Manual**: `tech`, `steps`, screenshots with `marks`, `code`.
- **Slides**: `page.size` "slide", one `section` with `new_page` per slide, few words, large photos (`hero` with `height` 1).
- **Certificate**: `elegant`, landscape, `border`, everything centered with `section` `vertical` "center", and `signature`.
- **Paper**: `academic`, `columns` 2, `math`, footnotes.

## Checks before giving it to the user

- No page ends with a heading or has only a few lines, unless it is the last one.
- Faces and important things are inside the crop: move them with `focus`.
- Charts say what to see in their title, and have units.
- No warnings left.
