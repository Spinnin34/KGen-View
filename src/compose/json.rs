//! Reads the description of a document. Errors say where the problem is, and unknown names become
//! warnings, so whoever wrote it can fix it.
use std::{cell::RefCell, ops::RangeInclusive, rc::Rc};

use serde_json::{Map, Value};

use super::theme::Color;

pub(super) type Warnings = Rc<RefCell<Vec<String>>>;

pub(super) fn warn(warnings: &Warnings, text: String) {
    let mut list = warnings.borrow_mut();
    if list.len() < 60 && !list.contains(&text) {
        list.push(text);
    }
}

pub(super) struct Fields<'a> {
    map: &'a Map<String, Value>,
    pub path: String,
    used: Vec<&'a str>,
    warnings: Warnings,
}

impl<'a> Fields<'a> {
    pub fn new(value: &'a Value, path: String, warnings: &Warnings) -> Result<Self, String> {
        Ok(Self {
            map: value
                .as_object()
                .ok_or_else(|| format!("{path} must be an object."))?,
            path,
            used: Vec::new(),
            warnings: warnings.clone(),
        })
    }

    pub fn child(&self, name: &str, value: &'a Value) -> Result<Self, String> {
        Self::new(value, self.at(name), &self.warnings)
    }

    pub fn at(&self, name: &str) -> String {
        if self.path.is_empty() {
            name.to_owned()
        } else {
            format!("{}.{name}", self.path)
        }
    }

    pub fn warn(&self, text: String) {
        let place = if self.path.is_empty() {
            text
        } else {
            format!("{}: {text}", self.path)
        };
        warn(&self.warnings, place);
    }

    /// A value that another part of the code will take.
    pub fn peek(&self, name: &str) -> Option<&'a Value> {
        self.map.get(name).filter(|value| !value.is_null())
    }

    /// Takes a value. The second time there is nothing.
    pub fn take(&mut self, name: &str) -> Option<&'a Value> {
        let (key, value) = self.map.get_key_value(name)?;
        if self.used.contains(&key.as_str()) {
            return None;
        }
        self.used.push(key);
        (!value.is_null()).then_some(value)
    }

    pub fn text(&mut self, name: &str) -> Result<Option<&'a str>, String> {
        let path = self.at(name);
        self.take(name)
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| format!("{path} must be a string."))
            })
            .transpose()
    }

    pub fn flag(&mut self, name: &str) -> Result<Option<bool>, String> {
        let path = self.at(name);
        self.take(name)
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| format!("{path} must be true or false."))
            })
            .transpose()
    }

    pub fn number(
        &mut self,
        name: &str,
        range: RangeInclusive<f32>,
    ) -> Result<Option<f32>, String> {
        let path = self.at(name);
        self.take(name)
            .map(|value| {
                value
                    .as_f64()
                    .map(|value| value as f32)
                    .filter(|value| range.contains(value))
                    .ok_or_else(|| {
                        format!(
                            "{path} must be a number from {} to {}.",
                            range.start(),
                            range.end()
                        )
                    })
            })
            .transpose()
    }

    pub fn list(&mut self, name: &str) -> Result<Option<&'a Vec<Value>>, String> {
        let path = self.at(name);
        self.take(name)
            .map(|value| {
                value
                    .as_array()
                    .ok_or_else(|| format!("{path} must be an array."))
            })
            .transpose()
    }

    pub fn required_list(&mut self, name: &str) -> Result<&'a Vec<Value>, String> {
        self.list(name)?
            .filter(|list| !list.is_empty())
            .ok_or_else(|| format!("{} is required and cannot be empty.", self.at(name)))
    }

    pub fn color(&mut self, name: &str) -> Result<Option<Color>, String> {
        let path = self.at(name);
        self.text(name)?
            .map(|text| {
                Color::parse(text).ok_or_else(|| {
                    format!("{path} must be a color such as \"#1f6fd6\" or \"red\".")
                })
            })
            .transpose()
    }

    pub fn choice<T: Copy>(
        &mut self,
        name: &str,
        options: &[(&str, T)],
    ) -> Result<Option<T>, String> {
        let path = self.at(name);
        self.text(name)?
            .map(|text| {
                options
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(text))
                    .map(|(_, value)| *value)
                    .ok_or_else(|| {
                        let names: Vec<_> = options.iter().map(|(name, _)| *name).collect();
                        format!("{path} must be one of: {}.", names.join(", "))
                    })
            })
            .transpose()
    }

    /// Reports the names that nothing has used.
    pub fn finish(self) {
        let unknown: Vec<_> = self
            .map
            .keys()
            .filter(|key| !self.used.contains(&key.as_str()))
            .map(|key| format!("'{key}'"))
            .collect();
        if !unknown.is_empty() {
            self.warn(format!("ignored unknown fields {}.", unknown.join(", ")));
        }
    }
}
