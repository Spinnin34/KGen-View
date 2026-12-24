# Charts

Charts are vector drawings with the fonts and colors of the document.

```json
{"type": "chart", "kind": "bar", "title": "Portugal triples its sales", "subtitle": "Thousands of euros",
 "labels": ["Q1", "Q2", "Q3"], "series": [{"name": "Spain", "values": [820, 910, 980]}, {"name": "Portugal", "values": [120, 210, 370]}],
 "caption": "Source: accounting."}
```

- `kind`: `bar` (vertical), `hbar`, `stacked`, `stacked_hbar`, `line`, `area`, `pie`, `donut`, `scatter`.
- One series: `data: [["A", 10], ["B", 20]]`. Several: `labels` and `series` with `{name, values, color}`. `null` leaves a gap.
- `scatter`: `series` with `{name, points: [[x, y], ...]}`.
- `prefix`, `suffix`, `decimals`, `compact` (1.2M), `values` (write each value), `min`, `max`, `height`, `target` (`{value, label}`: a dashed line), `alt`.

## Which one

- Compare amounts: `bar`; with long names or more than eight, `hbar`, sorted from high to low.
- Change over time: `line`. `area` only for one series.
- Parts of a total: `stacked`, or `donut` with five parts at most.
- Relation between two measures: `scatter`.
- One or two figures: no chart, write them or use `stats`.
- Many exact values: a `table`.

The title says the conclusion and the subtitle the unit. Do not give colors by hand except to follow a brand. Two measures with different units are two charts.
