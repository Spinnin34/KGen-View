# Examples

Change the texts and the paths of the photos. The structure is what matters.

## Magazine feature

```json
{"title": "The white hour", "subtitle": "Three days on foot through the northern valleys", "author": "Nadia Omar", "lang": "en",
 "theme": "editorial",
 "cover": {"image": {"path": "cover.jpg", "focus": "top", "alt": "Fog over the valley"}, "label": "Travel notebooks, 12"},
 "header": {"left": "Travel notebooks", "right": "{section}", "line": false},
 "content": [
  {"type": "heading", "text": "The first day"},
  {"type": "lead", "text": "You leave at night, with the coffee still hot in the flask."},
  {"type": "paragraph", "drop_cap": true, "text": "The fog comes in before dawn..."},
  {"type": "image", "path": "hut.jpg", "alt": "The hut", "wrap": "right", "width": 0.44, "ratio": "4:5", "caption": "The hut, from the bridge."},
  "Two or three paragraphs that flow around the photo...",
  {"type": "quote", "text": "Nobody comes up here to take a photo.", "author": "Iker, keeper of the hut"},
  {"type": "hero", "image": {"path": "ridge.jpg", "alt": "The ridge"}, "title": "The second day", "text": "The path leaves the forest.", "height": 0.55},
  "More text...",
  {"type": "gallery", "images": ["1.jpg", "2.jpg", "3.jpg", "4.jpg", "5.jpg"], "caption": "From the lagoon to the pass.", "numbered": false}
 ]}
```

## Report

```json
{"title": "Annual report 2026", "author": "Finance", "date": "today", "lang": "en", "theme": "corporate", "cover": true, "toc": true,
 "content": [
  {"type": "heading", "text": "Sales grow 18 % with half the new customers"},
  {"type": "lead", "text": "Portugal explains most of the increase."},
  {"type": "stats", "items": [{"label": "Revenue", "value": "€4.82 M", "delta": "+18 %"}, {"label": "Churn", "value": "2.1 %", "delta": "-0.6 points", "good": true}]},
  "Paragraphs with the reasons...",
  {"type": "chart", "kind": "bar", "title": "Portugal triples its sales", "subtitle": "Thousands of euros", "labels": ["Q1", "Q2", "Q3", "Q4"],
   "series": [{"name": "Spain", "values": [820, 910, 980, 1120]}, {"name": "Portugal", "values": [120, 210, 290, 370]}]},
  {"type": "table", "caption": "Sales by region", "columns": ["Region", "2025", "2026"], "rows": [["Spain", "€3,310", "€3,830"]], "footer": ["Total", "€3,808", "€5,004"]}
 ]}
```

## Invoice

```json
{"title": "Invoice 2026-0184", "show_title": false, "lang": "en", "theme": "corporate",
 "footer": {"center": "North Studio · VAT B00000000"},
 "content": [
  {"type": "columns", "widths": [3, 2], "columns": [
    [{"type": "heading", "text": "Invoice"}, {"type": "paragraph", "text": "No. 2026-0184", "muted": true}],
    [{"type": "paragraph", "align": "right", "text": "**North Studio**<br>12 High Street"}]]},
  {"type": "key_value", "layout": "stacked", "columns": 3, "items": {"Customer": "Lario Wines", "Date": "24/12/2026", "Due": "23/01/2027"}},
  {"type": "table", "columns": ["Item", "Units", "Price", "Amount"], "rows": [["Website", 1, "€2,400.00", "€2,400.00"]]},
  {"type": "totals", "items": [{"label": "Subtotal", "value": "€2,400.00"}, {"label": "VAT 21 %", "value": "€504.00"}, {"label": "Total", "value": "€2,904.00", "strong": true}]}
 ]}
```

## Catalogue page

```json
{"type": "columns", "columns": [
  [{"type": "card", "image": {"path": "table.jpg", "alt": "Oak table"}, "title": "Node table", "text": "Oak, 180 × 90 cm. €1,840."}],
  [{"type": "card", "image": {"path": "chair.jpg", "alt": "Beech chair"}, "title": "Weft chair", "text": "Beech and paper cord. €320."}]]}
```

## Slides

```json
{"title": "New season", "lang": "en", "theme": "modern", "page": {"size": "slide"}, "cover": {"image": "team.jpg"},
 "content": [
  {"type": "section", "new_page": true, "blocks": [{"type": "heading", "text": "We open in Lisbon"}, {"type": "feature", "image": "lisbon.jpg", "side": "right", "text": "A shop of 90 m² in Chiado, in March."}]},
  {"type": "section", "image": "sea.jpg", "vertical": "bottom", "bare": true, "blocks": [{"type": "paragraph", "size": "display", "text": "Thank you"}]}
 ]}
```

## Certificate

```json
{"title": "Certificate", "show_title": false, "lang": "en", "theme": "elegant", "page": {"size": "a4", "orientation": "landscape"}, "border": true, "footer": false,
 "content": [{"type": "section", "vertical": "center", "blocks": [
   {"type": "paragraph", "align": "center", "size": "large", "muted": true, "text": "Certificate of completion"},
   {"type": "paragraph", "align": "center", "size": "display", "text": "Lucía Ferrer"},
   {"type": "paragraph", "align": "center", "size": "large", "text": "has completed the course *Advanced photography*."},
   {"type": "signature", "items": [{"name": "Elena Prats", "role": "Director"}, {"name": "24 December 2026", "role": "Date"}]}]}]}
```
