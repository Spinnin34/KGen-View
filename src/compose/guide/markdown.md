# Markdown

`{"markdown": "..."}` makes a complete document, good for long texts. Combine it with the fields of the description: `theme`, `cover`, `toc`, `page`...

```
---
title: Field guide
subtitle: Birds of the marsh
author: Nadia Omar
date: today
---

# First part

Text with a note[^1], a [link](https://example.com) and a formula $E = mc^2$.

![A heron at dawn](heron.jpg "The heron, in April.")

> [!TIP]
> Alerts: NOTE, TIP, IMPORTANT, WARNING, CAUTION.

- [x] Tasks
- [ ] and lists

| Bird | Pairs |
|---|---:|
| Heron | 14 |

[^1]: Text of the note.
```

Words take color with `<span style="color:red">` and `<mark>`; see `blocks`.

Besides: tables, code with a language, `$$` for display formulas, `<!-- pagebreak -->` and `<!-- toc -->`.

Any other block goes in a fenced block with its JSON, `chart` or `kgen`:

````
```kgen
{"type": "gallery", "layout": "grid", "images": ["a.jpg", "b.jpg", "c.jpg"]}
```
````
