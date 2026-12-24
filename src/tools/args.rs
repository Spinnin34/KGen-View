//! Arguments of the tools: how they are described, checked and read.
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

pub(crate) fn text(about: &str) -> Value {
    json!({"type": "string", "description": about})
}

pub(crate) fn flag(about: &str) -> Value {
    json!({"type": "boolean", "description": about})
}

pub(crate) fn number(about: &str, least: f64, most: f64) -> Value {
    json!({"type": "number", "minimum": least, "maximum": most, "description": about})
}

pub(crate) fn integer(about: &str, least: u32, most: u32) -> Value {
    json!({"type": "integer", "minimum": least, "maximum": most, "description": about})
}

pub(crate) fn one_of(about: &str, options: &[&str]) -> Value {
    json!({"type": "string", "enum": options, "description": about})
}

pub(crate) fn list(about: &str, item: Value) -> Value {
    json!({"type": "array", "items": item, "minItems": 1, "description": about})
}

pub(crate) fn object(required: &[&str], fields: Vec<(&'static str, Value)>) -> Value {
    let fields: Map<String, Value> = fields
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    json!({
        "type": "object",
        "properties": fields,
        "required": required,
        "additionalProperties": false,
    })
}

fn is(value: &Value, kind: &str) -> bool {
    match kind {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_f64().is_some_and(|value| value.fract() == 0.0),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

/// The part of JSON Schema that the tools use.
pub(crate) fn validate(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let name = if path.is_empty() {
        "The arguments"
    } else {
        path
    };
    let kinds: Vec<&str> = match &schema["type"] {
        Value::String(kind) => vec![kind],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => return Ok(()),
    };
    if !kinds.iter().any(|kind| is(value, kind)) {
        return Err(format!("{name} must be: {}.", kinds.join(" or ")));
    }
    if let Some(options) = schema["enum"].as_array()
        && !options.contains(value)
    {
        let options: Vec<_> = options
            .iter()
            .map(|option| option.to_string().trim_matches('"').to_owned())
            .collect();
        return Err(format!("{name} must be one of: {}.", options.join(", ")));
    }
    if let Some(number) = value.as_f64() {
        let least = schema["minimum"].as_f64().unwrap_or(f64::MIN);
        let most = schema["maximum"].as_f64().unwrap_or(f64::MAX);
        if !(least..=most).contains(&number) {
            return Err(format!("{name} must be between {least} and {most}."));
        }
    }
    if let Some(items) = value.as_array() {
        if items.is_empty() && schema["minItems"].as_u64().is_some() {
            return Err(format!("{name} is empty."));
        }
        for (index, item) in items.iter().enumerate() {
            validate(&schema["items"], item, &format!("{path}[{index}]"))?;
        }
    }
    if let (Some(map), Some(fields)) = (value.as_object(), schema["properties"].as_object()) {
        let at = |field: &str| {
            if path.is_empty() {
                field.to_owned()
            } else {
                format!("{path}.{field}")
            }
        };
        for field in schema["required"].as_array().into_iter().flatten() {
            let field = field.as_str().unwrap_or_default();
            if map.get(field).is_none_or(Value::is_null) {
                return Err(format!("Missing argument: {}.", at(field)));
            }
        }
        for (field, value) in map {
            match fields.get(field) {
                Some(_) if value.is_null() => {}
                Some(schema) => validate(schema, value, &at(field))?,
                None if schema["additionalProperties"] == false => {
                    let known: Vec<_> = fields.keys().map(String::as_str).collect();
                    return Err(format!(
                        "Unknown argument: {}. Known ones: {}.",
                        at(field),
                        known.join(", ")
                    ));
                }
                None => {}
            }
        }
    }
    Ok(())
}

pub(crate) struct Args<'a> {
    value: &'a Value,
    base: Option<PathBuf>,
}

impl<'a> Args<'a> {
    pub fn new(value: &'a Value, base: Option<PathBuf>) -> Self {
        Self { value, base }
    }

    pub fn get(&self, name: &str) -> Option<&'a Value> {
        self.value.get(name).filter(|value| !value.is_null())
    }

    pub fn text(&self, name: &str) -> Option<&'a str> {
        self.get(name)?.as_str()
    }

    pub fn required(&self, name: &str) -> Result<&'a str, String> {
        self.text(name)
            .ok_or_else(|| format!("Missing argument: {name}."))
    }

    pub fn flag(&self, name: &str) -> bool {
        self.get(name).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.get(name)?.as_f64()
    }

    pub fn integer(&self, name: &str) -> Option<u32> {
        self.number(name).map(|value| value as u32)
    }

    pub fn list(&self, name: &str) -> &'a [Value] {
        self.get(name)
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    pub fn resolve(&self, raw: &str) -> Result<PathBuf, String> {
        // One kind of separator, so the results do not mix both.
        let raw = raw.trim().trim_matches('"').replace('/', "\\");
        if raw.is_empty() {
            return Err("The path is empty.".into());
        }
        let path = Path::new(&raw);
        if path.is_absolute() {
            return Ok(path.to_path_buf());
        }
        match &self.base {
            Some(base) => Ok(base.join(path)),
            None => Err(format!("The path must be absolute: {raw}")),
        }
    }

    pub fn path(&self, name: &str) -> Result<Option<PathBuf>, String> {
        self.text(name).map(|raw| self.resolve(raw)).transpose()
    }

    /// A file that must exist.
    pub fn file(&self, name: &str) -> Result<PathBuf, String> {
        let path = self.resolve(self.required(name)?)?;
        existing(path)
    }

    pub fn folder(&self, name: &str) -> Result<PathBuf, String> {
        let path = self.resolve(self.required(name)?)?;
        if path.is_dir() {
            Ok(path)
        } else {
            Err(format!("The folder does not exist: {}", path.display()))
        }
    }

    /// Files of `paths`. A folder means its files, and names accept `*` and `?`.
    pub fn files(&self, accept: fn(&Path) -> bool) -> Result<Vec<PathBuf>, String> {
        let mut files = Vec::new();
        for raw in self.list("paths").iter().filter_map(Value::as_str) {
            let path = self.resolve(raw)?;
            let pattern = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| name.contains(['*', '?']));
            let folder = match &pattern {
                Some(_) => path.parent().map(Path::to_path_buf),
                None => path.is_dir().then(|| path.clone()),
            };
            let Some(folder) = folder else {
                files.push(existing(path)?);
                continue;
            };
            let mut found: Vec<_> = std::fs::read_dir(&folder)
                .map_err(|error| format!("{}: {error}", folder.display()))?
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.is_file()
                        && accept(path)
                        && pattern.as_deref().is_none_or(|pattern| {
                            path.file_name().is_some_and(|name| {
                                matches(pattern, &name.to_string_lossy().to_lowercase())
                            })
                        })
                })
                .collect();
            if found.is_empty() {
                return Err(format!("There are no files for: {raw}"));
            }
            found.sort_by(|a, b| {
                crate::catalog::natural_cmp(&a.to_string_lossy(), &b.to_string_lossy())
            });
            files.extend(found);
        }
        if files.is_empty() {
            return Err("There are no files to work with.".into());
        }
        Ok(files)
    }
}

pub(crate) fn existing(path: PathBuf) -> Result<PathBuf, String> {
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("The file does not exist: {}", path.display()))
    }
}

/// `*` and `?` in a file name. The name is already in lower case.
fn matches(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let name: Vec<char> = name.chars().collect();
    let (mut at, mut from, mut star) = (0, 0, None);
    while from < name.len() {
        match pattern.get(at) {
            Some('*') => {
                star = Some((at, from));
                at += 1;
            }
            Some(&letter) if letter == '?' || letter == name[from] => {
                at += 1;
                from += 1;
            }
            _ => {
                let Some((back, taken)) = star else {
                    return false;
                };
                star = Some((back, taken + 1));
                at = back + 1;
                from = taken + 1;
            }
        }
    }
    pattern[at..].iter().all(|letter| *letter == '*')
}

/// Checks a file before writing it and creates its folder.
pub(crate) fn writable(path: &Path, overwrite: bool) -> Result<(), String> {
    if path.is_dir() {
        return Err(format!(
            "There is a folder with that name: {}",
            path.display()
        ));
    }
    if path.exists() && !overwrite {
        return Err(format!(
            "The file already exists: {}. Choose another name or use 'overwrite'.",
            path.display()
        ));
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    Ok(())
}

/// Pages such as "1-3, 7, last" or "all", from 1 in the text and from 0 in the result.
pub(crate) fn pages(text: Option<&str>, count: usize) -> Result<Vec<usize>, String> {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok((0..count).collect());
    };
    let mut pages = Vec::new();
    let one = |part: &str| -> Result<usize, String> {
        let part = part.trim();
        let page = if part.eq_ignore_ascii_case("last") {
            count
        } else {
            part.parse().map_err(|_| {
                format!("'{part}' is not a page. Use something like \"1-3, 7, last\".")
            })?
        };
        if (1..=count).contains(&page) {
            Ok(page - 1)
        } else {
            Err(format!(
                "There is no page {page}: the document has {count}."
            ))
        }
    };
    for part in text.split(',').filter(|part| !part.trim().is_empty()) {
        match part.trim() {
            word if word.eq_ignore_ascii_case("all") => pages.extend(0..count),
            word if word.eq_ignore_ascii_case("odd") => pages.extend((0..count).step_by(2)),
            word if word.eq_ignore_ascii_case("even") => pages.extend((1..count).step_by(2)),
            word => match word.split_once('-') {
                Some((first, last)) => {
                    let first = one(if first.trim().is_empty() { "1" } else { first })?;
                    let last = one(if last.trim().is_empty() { "last" } else { last })?;
                    if first <= last {
                        pages.extend(first..=last);
                    } else {
                        pages.extend((last..=first).rev());
                    }
                }
                None => pages.push(one(word)?),
            },
        }
    }
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_accept_wildcards() {
        assert!(matches("*.JPG", "photo.jpg"));
        assert!(matches("img_??.*", "img_01.png"));
        assert!(matches("a*b*c", "a__b_bc"));
        assert!(!matches("*.jpg", "photo.jpeg"));
        assert!(!matches("?", ""));
    }

    #[test]
    fn page_lists_are_understood() {
        assert_eq!(pages(None, 3).unwrap(), [0, 1, 2]);
        assert_eq!(pages(Some("1-2, last"), 5).unwrap(), [0, 1, 4]);
        assert_eq!(pages(Some("4-"), 5).unwrap(), [3, 4]);
        assert_eq!(pages(Some("3-1"), 5).unwrap(), [2, 1, 0]);
        assert_eq!(pages(Some("even"), 5).unwrap(), [1, 3]);
        assert!(pages(Some("6"), 5).is_err());
        assert!(pages(Some("x"), 5).is_err());
    }

    #[test]
    fn wrong_arguments_say_which_one() {
        let schema = object(
            &["path"],
            vec![
                ("path", text("")),
                ("size", integer("", 1, 10)),
                ("mode", one_of("", &["a", "b"])),
            ],
        );
        let error = |value: Value| validate(&schema, &value, "").unwrap_err();
        assert!(validate(&schema, &json!({"path": "x", "size": 3, "mode": null}), "").is_ok());
        assert!(error(json!({})).contains("path"));
        assert!(error(json!({"path": 1})).contains("string"));
        assert!(error(json!({"path": "x", "size": 11})).contains("between 1 and 10"));
        assert!(error(json!({"path": "x", "size": 1.5})).contains("integer"));
        assert!(error(json!({"path": "x", "mode": "c"})).contains("a, b"));
        assert!(error(json!({"path": "x", "extra": 1})).contains("extra"));
    }

    #[test]
    fn relative_paths_need_a_folder() {
        let value = json!({});
        assert!(Args::new(&value, None).resolve("a.png").is_err());
        let args = Args::new(&value, Some("C:\\photos".into()));
        assert_eq!(
            args.resolve("a.png").unwrap(),
            Path::new("C:\\photos\\a.png")
        );
        assert_eq!(args.resolve("D:\\b.png").unwrap(), Path::new("D:\\b.png"));
    }
}
