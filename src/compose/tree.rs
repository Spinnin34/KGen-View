//! Logical structure of the document, which screen readers and conversions follow.
use std::num::{NonZeroU16, NonZeroU32};

use krilla::tagging::{
    Identifier, ListNumbering, TableHeaderScope, Tag, TagGroup, TagKind, TagTree,
};

use super::draw::NodeId;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Role {
    Root,
    Title,
    Heading(u8, String),
    Paragraph,
    Quote,
    Section,
    List(ListNumbering),
    ListItem,
    Label,
    ListBody,
    Table,
    TableHead,
    TableBody,
    Row,
    HeaderCell(u32),
    /// First cell of a row that names it.
    RowHeader(u32),
    Cell(u32),
    Figure(String),
    Formula(String),
    Caption,
    Code,
    Link,
    Note,
    Contents,
    ContentsItem,
}

enum Child {
    Node(NodeId),
    Content(Identifier),
}

struct Node {
    role: Role,
    children: Vec<Child>,
    /// Joins its parent when its first content is painted, to keep the reading order.
    pending: Option<NodeId>,
}

pub(super) struct Tree {
    nodes: Vec<Node>,
}

impl Tree {
    pub const ROOT: NodeId = 0;

    pub fn new() -> Self {
        Self {
            nodes: vec![Node {
                role: Role::Root,
                children: Vec::new(),
                pending: None,
            }],
        }
    }

    pub fn add(&mut self, parent: NodeId, role: Role) -> NodeId {
        let id = self.inline(parent, role);
        self.nodes[id].pending = None;
        self.nodes[parent].children.push(Child::Node(id));
        id
    }

    pub fn inline(&mut self, parent: NodeId, role: Role) -> NodeId {
        self.nodes.push(Node {
            role,
            children: Vec::new(),
            pending: Some(parent),
        });
        self.nodes.len() - 1
    }

    pub fn content(&mut self, node: NodeId, identifier: Identifier) {
        if let Some(parent) = self.nodes[node].pending.take() {
            self.nodes[parent].children.push(Child::Node(node));
        }
        self.nodes[node].children.push(Child::Content(identifier));
    }

    pub fn is_formula(&self, node: NodeId) -> bool {
        matches!(self.nodes[node].role, Role::Formula(_) | Role::Figure(_))
    }

    pub fn finish(mut self, lang: &str) -> TagTree {
        let mut tree = TagTree::new().with_lang(Some(lang.to_owned()));
        for child in std::mem::take(&mut self.nodes[Self::ROOT].children) {
            match child {
                Child::Node(id) => {
                    if let Some(group) = self.group(id) {
                        tree.push(group);
                    }
                }
                Child::Content(identifier) => tree.push(identifier),
            }
        }
        tree
    }

    fn group(&mut self, id: NodeId) -> Option<TagGroup> {
        let children = std::mem::take(&mut self.nodes[id].children);
        let role = self.nodes[id].role.clone();
        // Empty cells matter; an empty paragraph does not.
        if children.is_empty()
            && !matches!(
                role,
                Role::HeaderCell(_) | Role::RowHeader(_) | Role::Cell(_)
            )
        {
            return None;
        }
        let span = |count: u32| NonZeroU32::new(count).filter(|count| count.get() > 1);
        let kind: TagKind = match role {
            Role::Root | Role::Section => Tag::Section.into(),
            Role::Title => Tag::Title.into(),
            Role::Heading(level, title) => Tag::Hn(
                NonZeroU16::new(u16::from(level)).unwrap_or(NonZeroU16::MIN),
                Some(title),
            )
            .into(),
            Role::Paragraph => Tag::P.into(),
            Role::Quote => Tag::BlockQuote.into(),
            Role::List(numbering) => Tag::L(numbering).into(),
            Role::ListItem => Tag::LI.into(),
            Role::Label => Tag::Lbl.into(),
            Role::ListBody => Tag::LBody.into(),
            Role::Table => Tag::Table.into(),
            Role::TableHead => Tag::THead.into(),
            Role::TableBody => Tag::TBody.into(),
            Role::Row => Tag::TR.into(),
            Role::HeaderCell(count) => Tag::TH(TableHeaderScope::Column)
                .with_col_span(span(count))
                .into(),
            Role::RowHeader(count) => Tag::TH(TableHeaderScope::Row)
                .with_col_span(span(count))
                .into(),
            Role::Cell(count) => Tag::TD.with_col_span(span(count)).into(),
            Role::Figure(alt) => Tag::Figure(Some(alt)).into(),
            Role::Formula(alt) => Tag::Formula(Some(alt)).into(),
            Role::Caption => Tag::Caption.into(),
            Role::Code => Tag::Code.into(),
            Role::Link => Tag::Link.into(),
            Role::Note => Tag::Note.into(),
            Role::Contents => Tag::TOC.into(),
            Role::ContentsItem => Tag::TOCI.into(),
        };
        let mut group = TagGroup::new(kind);
        for child in children {
            match child {
                Child::Node(id) => {
                    if let Some(child) = self.group(id) {
                        group.push(child);
                    }
                }
                Child::Content(identifier) => group.push(identifier),
            }
        }
        Some(group)
    }
}
