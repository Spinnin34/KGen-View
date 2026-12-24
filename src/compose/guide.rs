//! Instructions for the assistant that writes the documents.
const TOPICS: [(&str, &str, &str); 7] = [
    (
        "overview",
        "How to work, fields of the document, themes and covers",
        include_str!("guide/overview.md"),
    ),
    (
        "design",
        "How to get a professional document that does not look generated",
        include_str!("guide/design.md"),
    ),
    (
        "images",
        "Photos, galleries, text around images and full pages",
        include_str!("guide/images.md"),
    ),
    (
        "blocks",
        "Every block with its fields",
        include_str!("guide/blocks.md"),
    ),
    (
        "charts",
        "Kinds of charts and when to use them",
        include_str!("guide/charts.md"),
    ),
    (
        "markdown",
        "Documents written in Markdown",
        include_str!("guide/markdown.md"),
    ),
    (
        "examples",
        "Complete documents to start from",
        include_str!("guide/examples.md"),
    ),
];

/// Name and summary of each topic.
pub(crate) fn topics() -> impl Iterator<Item = (&'static str, &'static str)> {
    TOPICS.into_iter().map(|(name, about, _)| (name, about))
}

pub(crate) fn guide(topic: &str) -> Option<&'static str> {
    TOPICS
        .into_iter()
        .find(|(name, ..)| name.eq_ignore_ascii_case(topic))
        .map(|(.., text)| text)
}
