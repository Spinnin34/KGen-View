//! The toolbox in a console: `kgen-cli` runs this program with `--cli`.
//!
//! The commands come from the list of tools, so the console and the MCP server cannot say different
//! things. Creation of documents belongs to the assistant and is refused here.
use std::{
    fmt::Write as _,
    io::{IsTerminal, Write as _, stderr, stdout},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Mutex,
    time::Duration,
};

use serde_json::{Map, Value, json};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

use crate::{
    platform::{first_run, update_window, whats_new},
    settings::Settings,
    tools::{self, Context, Reply, Tool},
};

const ONLY_THE_ASSISTANT: &str = "Creating PDF documents belongs to the AI assistant, through the MCP server.\n'kgen-cli connect' explains how to connect one.";

/// Words for the console that are not arguments of a tool.
#[derive(Default)]
struct Options {
    json: bool,
    save: Option<PathBuf>,
}

pub(crate) fn run(arguments: Vec<String>) -> ExitCode {
    // The installed program has no console of its own. With this one, Ctrl+C stops the work.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    match start(&arguments) {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(stderr(), "{error}");
            ExitCode::from(2)
        }
    }
}

/// A reader such as `more` can close before the end. That is not a problem.
fn print(text: &str) {
    let _ = writeln!(stdout(), "{}", text.trim_end());
}

fn available() -> impl Iterator<Item = &'static Tool> {
    tools::all().filter(|tool| !tool.assistant_only)
}

fn start(arguments: &[String]) -> Result<ExitCode, String> {
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words.first().copied() {
        None | Some("list" | "--help" | "-h" | "/?") => print(&overview()),
        Some("help") if words.len() == 1 => print(&overview()),
        Some("help") => print(&manual(find(&words[1..])?.0)),
        Some("connect") => print(&connection()?),
        Some("update-demo") => update_demo(&words[1..])?,
        Some("install-demo") => install_demo(&words[1..])?,
        Some("whats-new") => show_changes(&words[1..])?,
        Some("--version" | "version") => {
            print(concat!("KGen View ", env!("CARGO_PKG_VERSION")));
        }
        Some(_) => {
            let (tool, used) = find(&words)?;
            let rest = &arguments[used..];
            if rest.iter().any(|word| word == "--help" || word == "-h") {
                print(&manual(tool));
                return Ok(ExitCode::SUCCESS);
            }
            return execute(tool, rest);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `image_convert`, `image-convert` and `image convert` are the same tool.
fn find(words: &[&str]) -> Result<(&'static Tool, usize), String> {
    for count in (1..=words.len().min(3)).rev() {
        let name = words[..count].join("_").replace('-', "_").to_lowercase();
        if let Some(tool) = tools::find(&name) {
            return if tool.assistant_only {
                Err(ONLY_THE_ASSISTANT.into())
            } else {
                Ok((tool, count))
            };
        }
    }
    let word = words.first().copied().unwrap_or_default();
    let near: Vec<_> = available()
        .map(command_name)
        .filter(|name| name.split(' ').any(|part| part == word))
        .collect();
    Err(if near.is_empty() {
        format!("There is no command '{word}'. 'kgen-cli list' shows them all.")
    } else {
        format!("Commands of '{word}': {}.", near.join(", "))
    })
}

fn command_name(tool: &Tool) -> String {
    tool.name.replace('_', " ")
}

fn first_sentence(text: &str) -> &str {
    text.split_inclusive(". ").next().unwrap_or(text).trim_end()
}

fn overview() -> String {
    let mut text = String::from(
        "KGen View in the console. Only update-demo, install-demo and whats-new open a window.\n\nUsage: kgen-cli <command> [files] [--option value] [--json]\n\n",
    );
    for tool in available() {
        let _ = writeln!(
            text,
            "  {:<18} {}",
            command_name(tool),
            first_sentence(tool.about)
        );
    }
    text.push_str(
        "  connect            How to connect an AI assistant to KGen View.\n  \
        update-demo [secs] Show the update window without updating anything.\n  \
        install-demo [secs] Show the first installation without installing anything.\n  \
        whats-new [count]  Show the latest changes of KGen View.\n\n\
        'kgen-cli help <command>' shows its options.\n\n\
        Examples:\n  \
        kgen-cli image convert *.png --format jpg --quality 85 --output-folder web\n  \
        kgen-cli image upscale photo.jpg --model KGen-Photo_x4\n  \
        kgen-cli image edit photo.jpg --operations \"op=resize width=1600\" --suffix=-small\n  \
        kgen-cli pdf merge cover.pdf report.pdf --output all.pdf\n",
    );
    text
}

fn fields(schema: &Value) -> impl Iterator<Item = (&String, &Value)> {
    schema["properties"].as_object().into_iter().flatten()
}

fn required(schema: &Value) -> Vec<&str> {
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn option_name(field: &str) -> String {
    format!("--{}", field.replace('_', "-"))
}

fn kind_of(schema: &Value) -> &str {
    match &schema["type"] {
        Value::Array(kinds) => kinds.first(),
        kind => Some(kind),
    }
    .and_then(Value::as_str)
    .unwrap_or("string")
}

fn manual(tool: &Tool) -> String {
    let schema = (tool.schema)();
    let needed = required(&schema);
    let mut text = format!("{}\n\nUsage: kgen-cli {}", tool.about, command_name(tool));
    for field in &needed {
        let many = kind_of(&schema["properties"][*field]) == "array";
        let _ = write!(text, " <{field}{}>", if many { "..." } else { "" });
    }
    text.push_str(" [options]\n\n");
    for (name, field) in fields(&schema) {
        let _ = write!(text, "  {}", option_name(name));
        text.push_str(match kind_of(field) {
            "boolean" => "",
            "integer" | "number" => " <number>",
            "array" => " <value>...",
            "object" => " <name=value>...",
            _ => " <text>",
        });
        if needed.contains(&name.as_str()) {
            text.push_str("  (required)");
        }
        text.push('\n');
        if let Some(about) = field["description"].as_str() {
            let _ = writeln!(text, "      {about}");
        }
        if let Some(options) = field["enum"].as_array() {
            let options: Vec<_> = options.iter().map(line).collect();
            let _ = writeln!(text, "      One of: {}.", options.join(", "));
        }
        for (name, part) in fields(&field["items"]) {
            let about = part["description"].as_str().unwrap_or_default();
            let _ = write!(text, "        {name}=  {about}");
            if let Some(options) = part["enum"].as_array() {
                let options: Vec<_> = options.iter().map(line).collect();
                let _ = write!(text, " One of: {}.", options.join(", "));
            }
            text.push('\n');
        }
    }
    text.push_str(
        "  --json\n      Print the result as JSON.\n  --save <file>\n      Keep the pictures that the command only shows to an assistant.\n",
    );
    if fields(&schema)
        .any(|(_, field)| kind_of(field) == "object" || kind_of(&field["items"]) == "object")
    {
        text.push_str(
            "\nValues with names are written as \"op=resize width=800\", with 'single quotes' around\ntext with spaces, as JSON, or as @file.json.\n",
        );
    }
    text
}

/// The seconds are those of each phase.
fn phase_seconds(words: &[&str], default: u64) -> Option<u64> {
    match words {
        [] => Some(default),
        [seconds] => seconds
            .parse()
            .ok()
            .filter(|seconds| (1..=120).contains(seconds)),
        _ => None,
    }
}

fn update_demo(words: &[&str]) -> Result<(), String> {
    let seconds = phase_seconds(words, 5)
        .ok_or("Usage: kgen-cli update-demo [seconds of each phase, from 1 to 120]")?;
    let language = Settings::saved_language();
    update_window::demo(language, Duration::from_secs(seconds)).map_err(|error| error.to_string())
}

fn install_demo(words: &[&str]) -> Result<(), String> {
    let seconds = phase_seconds(words, first_run::PHASE_SECONDS)
        .ok_or("Usage: kgen-cli install-demo [seconds of each phase, from 1 to 120]")?;
    first_run::demo(Settings::saved_language(), seconds).map_err(|error| error.to_string())
}

/// The count is that of changes, newest first.
fn show_changes(words: &[&str]) -> Result<(), String> {
    let count = match words {
        [] => Some(1),
        [count] => count
            .parse::<usize>()
            .ok()
            .filter(|count| (1..=100).contains(count)),
        _ => None,
    }
    .ok_or("Usage: kgen-cli whats-new [number of changes, from 1 to 100]")?;
    whats_new::open(&count.to_string()).map_err(|error| error.to_string())
}

fn connection() -> Result<String, String> {
    let program = std::env::current_exe().map_err(|error| error.to_string())?;
    let configuration = json!({
        "mcpServers": {"kgen-view": {"command": program, "args": ["--mcp"]}}
    });
    Ok(format!(
        "An AI assistant uses KGen View through its MCP server: this same toolbox, creation of\nPDF documents and control of the viewer. It works on this computer and opens no port.\n\nClaude Code:\n  claude mcp add --scope user kgen-view -- \"{}\" --mcp\n\nOther programs, in their MCP configuration:\n{configuration:#}",
        program.display()
    ))
}

fn execute(tool: &Tool, words: &[String]) -> Result<ExitCode, String> {
    let folder = std::env::current_dir().map_err(|error| error.to_string())?;
    let schema = (tool.schema)();
    let (arguments, options) = parse(&schema, words, &folder).map_err(|error| {
        format!(
            "{error}\n'kgen-cli help {}' shows the options.",
            command_name(tool)
        )
    })?;
    if let Some(path) = &options.save {
        tools::args::writable(path, arguments["overwrite"] == true)?;
    }

    let shows_progress = stderr().is_terminal();
    let shown = Mutex::new(0_usize);
    let progress = |done: f64, total: f64, message: &str| {
        let line = if total > 0.0 {
            format!("{:3.0} %  {message}", (done / total * 100.0).min(100.0))
        } else {
            message.to_owned()
        };
        let line: String = line.chars().take(76).collect();
        if let Ok(mut shown) = shown.lock() {
            let _ = write!(stderr(), "\r{line:<width$}", width = *shown);
            let _ = stderr().flush();
            *shown = line.chars().count();
        }
    };
    let silent = |_: f64, _: f64, _: &str| {};
    let context = Context {
        cancelled: &|| false,
        progress: if shows_progress { &progress } else { &silent },
    };
    let result = tool.call(&arguments, Some(folder), &context);
    if let Ok(width) = shown.lock()
        && *width > 0
    {
        let _ = write!(stderr(), "\r{:width$}\r", "", width = *width);
    }
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => {
            let _ = writeln!(stderr(), "{error}");
            return Ok(ExitCode::FAILURE);
        }
    };
    if options.json {
        print(&format!("{:#}", reply.value));
    } else if let Some(text) = &reply.text {
        print(text);
    } else {
        print(&readable(&reply.value, 0));
    }
    keep_pictures(&reply, &options)?;
    let failed = reply.value["failed"]
        .as_u64()
        .is_some_and(|count| count > 0);
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// The pictures that an assistant would see.
fn keep_pictures(reply: &Reply, options: &Options) -> Result<(), String> {
    let Some(wanted) = &options.save else {
        return Ok(());
    };
    if reply.pictures.is_empty() {
        return Err("The command has no picture to save.".into());
    }
    let several = reply.pictures.len() > 1;
    for (index, picture) in reply.pictures.iter().enumerate() {
        let mut path = wanted.clone();
        if several {
            let stem = wanted.file_stem().unwrap_or_default().to_string_lossy();
            path.set_file_name(format!("{stem}-{}", index + 1));
        }
        path.set_extension(if picture.mime == "image/png" {
            "png"
        } else {
            "jpg"
        });
        std::fs::write(&path, &picture.bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let _ = writeln!(stderr(), "Saved: {}", path.display());
    }
    Ok(())
}

/// The arguments of a tool, in the order that people write them.
fn parse(schema: &Value, words: &[String], folder: &Path) -> Result<(Value, Options), String> {
    let mut options = Options::default();
    let mut given: Vec<(String, Vec<String>)> = Vec::new();
    let mut loose = Vec::new();
    let mut words = words.iter().peekable();
    while let Some(word) = words.next() {
        let Some(option) = word.strip_prefix("--").filter(|option| !option.is_empty()) else {
            loose.push(word.clone());
            continue;
        };
        let (name, value) = option
            .split_once('=')
            .map_or((option, None), |(name, value)| {
                (name, Some(value.to_owned()))
            });
        let name = name.replace('-', "_");
        if name == "json" {
            options.json = true;
            continue;
        }
        let mut values = Vec::from_iter(value);
        let field = &schema["properties"][&name];
        let kind = kind_of(field);
        if values.is_empty() {
            let is_next = |word: &&String| !word.starts_with("--");
            match kind {
                // Only a word that says so belongs to the option.
                "boolean" if !field.is_null() => {
                    values.extend(
                        words
                            .next_if(|word| matches!(word.as_str(), "true" | "false"))
                            .cloned(),
                    );
                    if values.is_empty() {
                        values.push("true".into());
                    }
                }
                "array" | "object" => {
                    while let Some(word) = words.next_if(is_next) {
                        values.push(word.clone());
                    }
                }
                _ => values.extend(words.next_if(is_next).cloned()),
            }
        }
        if values.is_empty() {
            return Err(format!("{} needs a value.", option_name(&name)));
        }
        if name == "save" {
            options.save = values.pop().map(|path| folder.join(path));
            continue;
        }
        if field.is_null() {
            return Err(format!("There is no option {}.", option_name(&name)));
        }
        match given.iter_mut().find(|(known, _)| *known == name) {
            Some((_, known)) if matches!(kind, "array" | "object") => known.extend(values),
            Some((_, known)) => *known = values,
            None => given.push((name, values)),
        }
    }

    // Words without an option fill what the tool needs, in order.
    let mut loose = loose.into_iter().peekable();
    for field in required(schema) {
        if loose.peek().is_none() {
            break;
        }
        if given.iter().any(|(name, _)| name == field) {
            continue;
        }
        let many = matches!(kind_of(&schema["properties"][field]), "array" | "object");
        let count = if many { usize::MAX } else { 1 };
        given.push((field.to_owned(), loose.by_ref().take(count).collect()));
    }
    if let Some(word) = loose.next() {
        return Err(format!("'{word}' does not belong to any option."));
    }

    let mut arguments = Map::new();
    for (name, values) in given {
        let field = &schema["properties"][&name];
        let values = if name == "paths" || name == "parts" {
            expand(values, folder)?
        } else {
            values
        };
        let value = read(field, &values, folder)
            .map_err(|error| format!("{}: {error}", option_name(&name)))?;
        arguments.insert(name, value);
    }
    Ok((Value::Object(arguments), options))
}

fn read(schema: &Value, words: &[String], folder: &Path) -> Result<Value, String> {
    match kind_of(schema) {
        "array" => {
            let items = &schema["items"];
            let mut values = Vec::new();
            for word in words {
                match document(word, folder)? {
                    Some(Value::Array(list)) => values.extend(list),
                    Some(value) => values.push(value),
                    None if kind_of(items) == "object" => values.push(named(items, word)?),
                    // Numbers of a region are easier as 10,20,300,200.
                    None if kind_of(items) != "string" => {
                        for part in word.split(',').filter(|part| !part.is_empty()) {
                            values.push(simple(items, part)?);
                        }
                    }
                    None => values.push(simple(items, word)?),
                }
            }
            Ok(values.into())
        }
        "object" => {
            let mut all = Map::new();
            for word in words {
                let value = match document(word, folder)? {
                    Some(value) => value,
                    None => named(schema, word)?,
                };
                match value {
                    Value::Object(map) => all.extend(map),
                    _ => return Err("this needs names and values.".into()),
                }
            }
            Ok(all.into())
        }
        _ => simple(schema, words.last().map_or("", String::as_str)),
    }
}

/// JSON in the line, or in a file with `@file.json`.
fn document(word: &str, folder: &Path) -> Result<Option<Value>, String> {
    let read = |text: &str| {
        serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map(Some)
            .map_err(|error| format!("this JSON is not valid: {error}"))
    };
    if let Some(path) = word.strip_prefix('@') {
        let path = folder.join(path);
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        return read(&text);
    }
    if word.starts_with(['{', '[']) {
        return read(word);
    }
    Ok(None)
}

fn simple(schema: &Value, word: &str) -> Result<Value, String> {
    Ok(match kind_of(schema) {
        "boolean" => word
            .parse::<bool>()
            .map_err(|_| format!("'{word}' must be true or false."))?
            .into(),
        "integer" => word
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("'{word}' is not a whole number."))?
            .into(),
        "number" => word
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .ok_or_else(|| format!("'{word}' is not a number."))?
            .into(),
        _ => word.into(),
    })
}

/// `op=resize width=800 text='with spaces'`. A word without names is the path of the item.
fn named(schema: &Value, word: &str) -> Result<Value, String> {
    let known = &schema["properties"];
    let free = known.as_object().is_none_or(Map::is_empty);
    let is_named = word
        .split_once('=')
        .is_some_and(|(name, _)| free || !known[name.trim()].is_null() || known["path"].is_null());
    if !is_named {
        return if known["path"].is_null() {
            Err(format!("'{word}' must be written as name=value."))
        } else {
            Ok(json!({"path": word}))
        };
    }
    let mut map = Map::new();
    let mut rest = word.trim();
    while !rest.is_empty() {
        let (name, after) = rest
            .split_once('=')
            .ok_or_else(|| format!("'{rest}' must be written as name=value."))?;
        let (value, left) = if let Some(quoted) = after.strip_prefix('\'') {
            quoted
                .split_once('\'')
                .ok_or("a single quote is not closed.")?
        } else if free {
            // The shell already separates the fields of a form.
            (after, "")
        } else {
            after.split_once(char::is_whitespace).unwrap_or((after, ""))
        };
        let name = name.trim();
        let field = &known[name];
        let value = match value {
            "true" => true.into(),
            "false" => false.into(),
            value if matches!(kind_of(field), "array" | "object") => {
                read(field, &[value.to_owned()], Path::new(""))?
            }
            value => simple(field, value)?,
        };
        map.insert(name.to_owned(), value);
        rest = left.trim_start();
    }
    Ok(map.into())
}

/// The console of Windows does not expand `*.png`.
fn expand(words: Vec<String>, folder: &Path) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for word in words {
        let path = folder.join(&word);
        let pattern = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .filter(|name| name.contains(['*', '?']));
        let (Some(pattern), false) = (pattern, word.starts_with(['{', '[', '@'])) else {
            paths.push(word);
            continue;
        };
        let parent = path.parent().unwrap_or(folder);
        let mut found: Vec<_> = std::fs::read_dir(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?
            .flatten()
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                entry.path().is_file() && matches(&pattern, &name)
            })
            .map(|entry| entry.path().to_string_lossy().into_owned())
            .collect();
        if found.is_empty() {
            return Err(format!("No file matches '{word}'."));
        }
        found.sort_by_key(|path| path.to_lowercase());
        paths.append(&mut found);
    }
    Ok(paths)
}

fn matches(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<_>, Vec<_>) = (pattern.chars().collect(), name.chars().collect());
    let (mut at, mut from) = (0, 0);
    // The last star and where it stops: it takes one more letter after each failure.
    let mut star = None;
    while from < name.len() {
        match pattern.get(at) {
            Some('*') => {
                star = Some((at, from));
                at += 1;
            }
            Some(&char) if char == '?' || char == name[from] => {
                at += 1;
                from += 1;
            }
            _ => {
                let Some((position, taken)) = star else {
                    return false;
                };
                star = Some((position, taken + 1));
                at = position + 1;
                from = taken + 1;
            }
        }
    }
    pattern[at..].iter().all(|char| *char == '*')
}

/// The result as indented lines, with names that people can read.
fn readable(value: &Value, depth: usize) -> String {
    let space = "  ".repeat(depth);
    let mut text = String::new();
    let is_short = |value: &Value| match value {
        Value::Array(list) => list
            .iter()
            .all(|item| !item.is_object() && !item.is_array()),
        value => !value.is_object(),
    };
    match value {
        Value::Object(map) => {
            for (name, value) in map {
                let name = name.replace('_', " ");
                let empty = match value {
                    Value::Null => true,
                    Value::String(text) => text.is_empty(),
                    Value::Array(list) => list.is_empty(),
                    Value::Object(map) => map.is_empty(),
                    _ => false,
                };
                if empty {
                    continue;
                }
                if is_short(value) {
                    let _ = writeln!(text, "{space}{name}: {}", line(value));
                } else {
                    let _ = writeln!(text, "{space}{name}:");
                    text.push_str(&readable(value, depth + 1));
                }
            }
        }
        Value::Array(list) => {
            for item in list {
                let item = readable(item, depth + 1);
                // The first line of each item has the mark.
                let _ = write!(text, "{space}- {}", item.trim_start());
            }
        }
        value => {
            let _ = writeln!(text, "{space}{}", line(value));
        }
    }
    text
}

fn line(value: &Value) -> String {
    match value {
        Value::Bool(true) => "yes".into(),
        Value::Bool(false) => "no".into(),
        Value::String(text) => text.clone(),
        Value::Array(list) => list.iter().map(line).collect::<Vec<_>>().join(", "),
        value => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(command: &str, words: &[&str]) -> Result<Value, String> {
        let schema = (tools::find(command).unwrap().schema)();
        let words: Vec<_> = words.iter().map(|word| (*word).to_owned()).collect();
        let (value, _) = parse(&schema, &words, Path::new("C:\\"))?;
        tools::args::validate(&schema, &value, "")?;
        Ok(value)
    }

    #[test]
    fn words_become_the_arguments_of_the_tool() {
        assert_eq!(
            arguments(
                "image_convert",
                &[
                    "a.png",
                    "b.png",
                    "--format",
                    "webp",
                    "--quality=80",
                    "--overwrite"
                ]
            )
            .unwrap(),
            json!({"paths": ["a.png", "b.png"], "format": "webp", "quality": 80, "overwrite": true})
        );
        assert_eq!(
            arguments("pdf_search", &["a.pdf", "dos palabras", "--limit", "3"]).unwrap(),
            json!({"path": "a.pdf", "query": "dos palabras", "limit": 3})
        );
        assert_eq!(
            arguments(
                "image_edit",
                &[
                    "a.png",
                    "--operations",
                    "op=resize width=800",
                    "op=flip axis=vertical",
                    "--suffix=-b"
                ]
            )
            .unwrap(),
            json!({"paths": ["a.png"], "operations": [{"op": "resize", "width": 800}, {"op": "flip", "axis": "vertical"}], "suffix": "-b"})
        );
        assert_eq!(
            arguments(
                "pdf_merge",
                &["a.pdf", "path=b.pdf pages='1, 3'", "--output", "c.pdf"]
            )
            .unwrap(),
            json!({"parts": [{"path": "a.pdf"}, {"path": "b.pdf", "pages": "1, 3"}], "output": "c.pdf"})
        );
        assert_eq!(
            arguments(
                "pdf_fill",
                &["a.pdf", "b.pdf", "Nombre completo=Ana López", "ok=true"]
            )
            .unwrap(),
            json!({"path": "a.pdf", "output": "b.pdf", "fields": {"Nombre completo": "Ana López", "ok": true}})
        );
        assert_eq!(
            arguments("image_ocr", &["a.png", "--region", "1,2,30,40"]).unwrap(),
            json!({"path": "a.png", "region": [1, 2, 30, 40]})
        );
    }

    #[test]
    fn mistakes_have_an_explanation() {
        for (command, words) in [
            ("image_info", &["a.png", "b.png"][..]),
            ("image_info", &["a.png", "--color"]),
            ("image_convert", &["a.png", "--format"]),
            (
                "image_convert",
                &["a.png", "--format", "webp", "--quality", "alta"],
            ),
            ("image_edit", &["a.png", "--operations", "resize"]),
        ] {
            assert!(arguments(command, words).is_err(), "{command} {words:?}");
        }
    }

    #[test]
    fn documents_are_only_created_by_the_assistant() {
        for name in ["pdf_create", "pdf create", "pdf-from-images", "pdf guide"] {
            let words: Vec<_> = name.split(' ').collect();
            assert_eq!(find(&words).err().as_deref(), Some(ONLY_THE_ASSISTANT));
        }
        assert!(!overview().contains("pdf create"));
        assert_eq!(find(&["image", "convert", "a.png"]).ok().unwrap().1, 2);
        assert_eq!(find(&["ai", "model", "install"]).ok().unwrap().1, 3);
        assert!(find(&["pdf"]).err().unwrap().contains("pdf merge"));
    }

    #[test]
    fn every_command_has_a_manual_without_words_twice() {
        for tool in available() {
            let schema = (tool.schema)();
            assert!(manual(tool).contains("Usage: kgen-cli"));
            for (name, _) in fields(&schema) {
                assert!(name != "json" && name != "save", "{}", tool.name);
            }
        }
    }

    #[test]
    fn patterns_choose_files() {
        assert!(matches("*.png", "a.png"));
        assert!(matches("a*b?.p*", "axxbyb1.png"));
        assert!(!matches("*.png", "a.png.jpg"));
        assert!(!matches("?.png", ".png"));
    }

    #[test]
    fn results_are_readable() {
        let value = json!({"a_b": true, "files": [{"name": "x", "sizes": [1, 2]}, {"name": "y"}], "none": null});
        assert_eq!(
            readable(&value, 0),
            "a b: yes\nfiles:\n  - name: x\n    sizes: 1, 2\n  - name: y\n"
        );
    }
}
