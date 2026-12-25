//! Finds SVG definitions that refer to themselves before they are converted.
//!
//! usvg breaks the direct cycles, but it follows the ones that go through an
//! inherited color or through several definitions until the stack overflows,
//! and that closes the program.
use resvg::usvg::roxmltree::{Document, Node, NodeId, ParsingOptions};
use std::collections::{HashMap, HashSet};

/// Hostile files could repeat the same content for every definition.
const MAX_VISITED: usize = 4_000_000;
const INHERITED: [&str; 2] = ["fill", "stroke"];
const OWN: [&str; 3] = ["clip-path", "mask", "filter"];

/// The definition that a property names, and whether the reference is inside
/// the definition that is being read instead of inherited from outside.
#[derive(Clone, Copy)]
struct Reference<'a> {
    id: &'a str,
    inside: bool,
}

type Inherited<'a> = [Option<Reference<'a>>; INHERITED.len()];

pub(super) fn is_circular(text: &str) -> bool {
    if !["pattern", "mask", "clipPath", "filter"]
        .iter()
        .any(|name| text.contains(name))
    {
        return false;
    }
    let options = ParsingOptions {
        allow_dtd: true,
        ..ParsingOptions::default()
    };
    // usvg explains why a damaged file cannot be read.
    let Ok(document) = Document::parse_with_options(text, options) else {
        return false;
    };
    let css: String = document
        .descendants()
        .filter(|node| node.has_tag_name("style") || node.tag_name().name() == "style")
        .filter_map(|node| node.text())
        .collect();
    let css = without_comments(&css);
    Drawing::new(&document, &css).is_circular()
}

struct Drawing<'a, 'input> {
    ids: HashMap<&'a str, Node<'a, 'input>>,
    definitions: Vec<Node<'a, 'input>>,
    places: HashMap<NodeId, usize>,
    rules: Vec<Rule<'a>>,
}

impl<'a, 'input> Drawing<'a, 'input> {
    fn new(document: &'a Document<'input>, css: &'a str) -> Self {
        let mut ids = HashMap::new();
        let mut definitions = Vec::new();
        let mut places = HashMap::new();
        for node in document.descendants().filter(Node::is_element) {
            if let Some(id) = node.attribute("id") {
                ids.insert(id, node);
            }
            if is_definition(node) {
                places.insert(node.id(), definitions.len());
                definitions.push(node);
            }
        }
        Self {
            ids,
            definitions,
            places,
            rules: read_rules(css),
        }
    }

    fn is_circular(&self) -> bool {
        let mut visited = 0;
        let mut links = Vec::with_capacity(self.definitions.len());
        for definition in &self.definitions {
            links.push(self.links(*definition, &mut visited));
            if visited > MAX_VISITED {
                return true;
            }
        }
        has_cycle(&links)
    }

    /// The other definitions that this one needs.
    fn links(&self, definition: Node<'a, 'input>, visited: &mut usize) -> Vec<usize> {
        let mut found = HashSet::new();
        let place = self.places[&definition.id()];
        // Only the shape of what is inside a clip matters.
        let clip = definition.tag_name().name() == "clipPath";
        let mut add = |reference: Reference<'_>| {
            let Some(target) = self.ids.get(reference.id) else {
                return;
            };
            let Some(&target) = self.places.get(&target.id()) else {
                return;
            };
            // usvg already removes these.
            if target != place || !reference.inside {
                found.insert(target);
            }
        };

        let mut ancestors: Vec<_> = definition.ancestors().skip(1).collect();
        ancestors.reverse();
        let mut inherited = Inherited::default();
        for ancestor in ancestors {
            self.inherit(ancestor, false, &mut inherited);
        }
        self.inherit(definition, true, &mut inherited);
        if let Some(id) = link(definition)
            && self.ids.get(id).is_some_and(Node::has_children)
        {
            add(Reference { id, inside: false });
        }

        let mut used = HashSet::new();
        let mut pending: Vec<_> = definition
            .children()
            .map(|child| (child, inherited))
            .collect();
        while let Some((node, mut inherited)) = pending.pop() {
            if !node.is_element() {
                continue;
            }
            *visited += 1;
            if *visited > MAX_VISITED {
                break;
            }
            self.inherit(node, true, &mut inherited);
            if !clip {
                inherited.into_iter().flatten().for_each(&mut add);
            }
            for kind in OWN {
                if (!clip || kind == "clip-path")
                    && let Some(id) = self.value(node, kind).and_then(reference)
                {
                    add(Reference { id, inside: true });
                }
            }
            if matches!(node.tag_name().name(), "use" | "feImage")
                && let Some(target) = link(node).and_then(|id| self.ids.get(id))
                && used.insert(target.id())
            {
                pending.push((*target, inherited));
            }
            pending.extend(node.children().map(|child| (child, inherited)));
        }
        found.into_iter().collect()
    }

    fn inherit(&self, node: Node<'a, 'input>, inside: bool, inherited: &mut Inherited<'a>) {
        for (property, current) in INHERITED.iter().zip(inherited) {
            if let Some(value) = self
                .value(node, property)
                .filter(|value| *value != "inherit")
            {
                *current = reference(value).map(|id| Reference { id, inside });
            }
        }
    }

    /// The value of a property, from its style, the style sheet or the attribute.
    fn value(&self, node: Node<'a, 'input>, property: &str) -> Option<&'a str> {
        node.attribute("style")
            .and_then(|style| declared(style, property))
            .or_else(|| {
                self.rules
                    .iter()
                    .rev()
                    .filter(|rule| rule.applies_to(node))
                    .find_map(|rule| declared(rule.declarations, property))
            })
            .or_else(|| node.attribute(property))
            .map(str::trim)
    }
}

fn is_definition(node: Node) -> bool {
    matches!(
        node.tag_name().name(),
        "pattern" | "mask" | "clipPath" | "filter"
    )
}

fn link<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute("href")
        .or_else(|| node.attribute(("http://www.w3.org/1999/xlink", "href")))?
        .trim()
        .strip_prefix('#')
}

/// The name inside `url(#name)`.
fn reference(value: &str) -> Option<&str> {
    let (_, rest) = value.split_once("url(")?;
    let (inside, _) = rest.split_once(')')?;
    inside
        .trim()
        .trim_matches(['"', '\''])
        .trim()
        .strip_prefix('#')
}

fn declared<'a>(declarations: &'a str, property: &str) -> Option<&'a str> {
    declarations
        .split(';')
        .rev()
        .filter_map(|declaration| declaration.split_once(':'))
        .find_map(|(name, value)| (name.trim() == property).then(|| value.trim()))
}

struct Rule<'a> {
    selectors: &'a str,
    declarations: &'a str,
}

impl Rule<'_> {
    /// Only looks at the last part of each selector. A rule that applies to
    /// more elements than it should can only find more cycles.
    fn applies_to(&self, node: Node) -> bool {
        self.selectors.split(',').any(|selector| {
            let last = selector
                .split([' ', '\t', '\r', '\n', '>', '+', '~'])
                .rfind(|part| !part.is_empty())
                .unwrap_or_default();
            let last = last.split([':', '[']).next().unwrap_or_default();
            !last.is_empty() && matches_simple(last, node)
        })
    }
}

fn matches_simple(selector: &str, node: Node) -> bool {
    let mut rest = selector;
    let name_end = rest.find(['.', '#']).unwrap_or(rest.len());
    let (name, mut tail) = rest.split_at(name_end);
    if !matches!(name, "" | "*") && name != node.tag_name().name() {
        return false;
    }
    while let Some(kind) = tail.chars().next() {
        rest = &tail[kind.len_utf8()..];
        let (value, next) = rest.split_at(rest.find(['.', '#']).unwrap_or(rest.len()));
        let found = if kind == '#' {
            node.attribute("id") == Some(value)
        } else {
            node.attribute("class")
                .is_some_and(|classes| classes.split_whitespace().any(|class| class == value))
        };
        if !found {
            return false;
        }
        tail = next;
    }
    true
}

fn read_rules(css: &str) -> Vec<Rule<'_>> {
    css.split('}')
        .filter_map(|block| {
            let (selectors, declarations) = block.rsplit_once('{')?;
            // Skips the opening of a group such as "@media".
            let selectors = selectors.rsplit(['{', ';']).next().unwrap_or(selectors);
            declarations.contains("url(").then_some(Rule {
                selectors,
                declarations,
            })
        })
        .collect()
}

fn without_comments(css: &str) -> String {
    let mut clean = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        clean.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, after)| after);
    }
    clean.push_str(rest);
    clean
}

fn has_cycle(links: &[Vec<usize>]) -> bool {
    // Removes the definitions that need no other one until none is left.
    let mut users = vec![Vec::new(); links.len()];
    let mut needs: Vec<_> = links.iter().map(Vec::len).collect();
    for (user, targets) in links.iter().enumerate() {
        for &target in targets {
            users[target].push(user);
        }
    }
    let mut ready: Vec<_> = (0..links.len())
        .filter(|&index| needs[index] == 0)
        .collect();
    let mut removed = 0;
    while let Some(index) = ready.pop() {
        removed += 1;
        for &user in &users[index] {
            needs[user] -= 1;
            if needs[user] == 0 {
                ready.push(user);
            }
        }
    }
    removed < links.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing(root: &str, content: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30" {root}>{content}</svg>"#
        )
    }

    fn pattern(id: &str, attributes: &str) -> String {
        format!(
            r#"<pattern id="{id}" width="4" height="4" patternUnits="userSpaceOnUse"><circle r="2" {attributes}/></pattern>"#
        )
    }

    #[test]
    fn cycles_that_would_overflow_the_stack_are_found() {
        let shape = r#"<rect width="9" height="9" fill="url(#p)"/>"#;
        let mixed = pattern("p", r##"stroke="url(#q)""##) + &pattern("q", r##"fill="url(#p)""##);
        let three = pattern("p", r##"fill="url(#q)""##)
            + &pattern("q", r##"style="fill: url('#r')""##)
            + &pattern("r", r##"fill="url(#p)""##);
        let masked = pattern("p", r##"mask="url(#m)""##)
            + r##"<mask id="m"><rect width="9" height="9" fill="url(#p)"/></mask>"##;
        let linked =
            r##"<pattern id="p" href="#q"/>"##.to_owned() + &pattern("q", r##"fill="url(#p)""##);
        for svg in [
            drawing(r##"fill="url(#p)""##, &pattern("p", "")),
            drawing(
                "",
                &format!(r##"<g stroke="url(#p)">{}</g>"##, pattern("p", "")),
            ),
            drawing(
                "",
                &format!("<style>svg{{fill:url(#p)}}</style>{}", pattern("p", "")),
            ),
            drawing("", &(mixed + shape)),
            drawing("", &(three + shape)),
            drawing("", &(masked + shape)),
            drawing("", &(linked + shape)),
        ] {
            assert!(is_circular(&svg), "{svg}");
        }
    }

    #[test]
    fn ordinary_drawings_are_not_circular() {
        let shape = r##"<rect class="a" width="9" height="9"/>"##;
        let style = "<style>/* svg{fill:url(#p)} */ .a{fill:url(#p)}</style>";
        let chain = pattern("p", r##"fill="url(#q)""##) + &pattern("q", r#"fill="red""#);
        for svg in [
            drawing("", &format!("{style}{}{shape}", pattern("p", ""))),
            drawing(r#"fill="none""#, &(chain.clone() + shape)),
            // The own color of the content replaces the inherited one.
            drawing(r##"fill="url(#p)""##, &pattern("p", r#"fill="red""#)),
            // usvg already ignores a definition that names itself and the
            // clips, masks and markers that cannot follow each other.
            drawing("", &(pattern("p", r##"fill="url(#p)""##) + shape)),
            drawing(
                "",
                r##"<mask id="m"><path clip-path="url(#c)"/></mask><clipPath id="c"><path mask="url(#m)"/></clipPath>"##,
            ),
            drawing("", shape),
            "<svg><pattern".to_owned(),
        ] {
            assert!(!is_circular(&svg), "{svg}");
        }
    }
}
