//! Folders, archives, stars and keywords, copies and the screen.
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::UNIX_EPOCH,
};

use super::{args::writable, *};
use crate::{catalog, platform::tags};

pub(super) const TOOLS: &[Tool] = &[
    tool(
        "folder_list",
        Effect::Reads,
        || {
            object(
                &["folder"],
                vec![
                    ("folder", text("Folder.")),
                    (
                        "kind",
                        one_of(
                            "Files to list. all by default: everything that KGen View opens.",
                            &["all", "image", "video", "pdf", "archive"],
                        ),
                    ),
                    ("recursive", flag("Also the folders inside.")),
                    (
                        "sort",
                        one_of(
                            "name by default. date and size start with the newest and the largest.",
                            &["name", "date", "size"],
                        ),
                    ),
                    ("limit", integer("200 by default.", 1, 5000)),
                    ("offset", integer("Files to skip.", 0, 1_000_000)),
                ],
            )
        },
        folder_list,
        "Pictures, videos, PDF and ZIP files of a folder, with their size and date.",
    ),
    tool(
        "find_duplicates",
        Effect::Reads,
        || {
            object(
                &["folder"],
                vec![
                    ("folder", text("Folder.")),
                    ("recursive", flag("Also the folders inside.")),
                ],
            )
        },
        find_duplicates,
        "Find copies of the same picture in a folder, also with another size, format or quality. The first one of each group is the best. Nothing is deleted.",
    ),
    tool(
        "tags_read",
        Effect::Reads,
        || {
            object(
                &["paths"],
                vec![(
                    "paths",
                    list("Pictures, folders or names with * and ?.", text("Path.")),
                )],
            )
        },
        tags_read,
        "Stars and keywords of pictures, the same ones that Windows and other photo programs show.",
    ),
    tool(
        "tags_write",
        Effect::Changes,
        || {
            object(
                &["paths"],
                vec![
                    (
                        "paths",
                        list("Pictures, folders or names with * and ?.", text("Path.")),
                    ),
                    ("stars", integer("0 removes them.", 0, 5)),
                    ("keywords", list_or_empty("Replaces every keyword.")),
                    ("add", list_or_empty("Keywords to add.")),
                    ("remove", list_or_empty("Keywords to remove.")),
                ],
            )
        },
        tags_write,
        "Change stars and keywords. They are written in the file, or in an .xmp next to it when the format has no room for them.",
    ),
    tool(
        "archive_list",
        Effect::Reads,
        || object(&["path"], vec![("path", text("ZIP or CBZ file."))]),
        archive_list,
        "Content of a ZIP or a CBZ comic.",
    ),
    tool(
        "archive_extract",
        Effect::Creates,
        || {
            object(
                &["path", "output_folder"],
                vec![
                    ("path", text("ZIP or CBZ file.")),
                    ("output_folder", text("Folder of the results.")),
                    (
                        "names",
                        list(
                            "Names of 'archive_list'. Everything by default.",
                            text("Name."),
                        ),
                    ),
                    overwrite(),
                ],
            )
        },
        archive_extract,
        "Take files out of a ZIP or a CBZ comic.",
    ),
    tool(
        "screen_capture",
        Effect::Creates,
        || {
            object(
                &[],
                vec![
                    (
                        "screen",
                        integer(
                            "Number of the screen, from 1. All of them by default.",
                            1,
                            16,
                        ),
                    ),
                    (
                        "region",
                        list(
                            "Part: [left, top, width, height] in pixels of the desktop.",
                            json!({"type": "integer"}),
                        ),
                    ),
                    (
                        "output",
                        text("PNG file to write. Without it the capture is only shown."),
                    ),
                    overwrite(),
                ],
            )
        },
        screen_capture,
        "Capture the screen of this computer: everything, one screen or a part. The result can contain private things of the user, so use it only when the task needs it.",
    ),
];

fn list_or_empty(about: &str) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "description": about})
}

/// Files that pass a check, without following links to other folders.
fn walk(
    folder: &Path,
    recursive: bool,
    context: &Context,
    accept: &dyn Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        context.check()?;
        let entries = match std::fs::read_dir(&folder) {
            Ok(entries) => entries,
            // A folder without permission does not stop the others.
            Err(_) if !found.is_empty() || !folders.is_empty() => continue,
            Err(error) => return Err(format!("{}: {error}", folder.display())),
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && recursive {
                folders.push(path);
            } else if kind.is_file() && accept(&path) {
                found.push(path);
            }
        }
    }
    found.sort_by(|a, b| catalog::natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    Ok(found)
}

fn is_archive(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        crate::formats::ARCHIVE_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

fn kind_of(path: &Path) -> Option<&'static str> {
    if catalog::is_supported(path) {
        Some("image")
    } else if catalog::is_video(path) {
        Some("video")
    } else if catalog::is_pdf(path) {
        Some("pdf")
    } else if is_archive(path) {
        Some("archive")
    } else {
        None
    }
}

fn folder_list(args: &Args, context: &Context) -> Result<Reply, String> {
    let folder = args.folder("folder")?;
    let wanted = args.text("kind").unwrap_or("all");
    let paths = walk(&folder, args.flag("recursive"), context, &|path| {
        kind_of(path).is_some_and(|kind| wanted == "all" || wanted == kind)
    })?;
    let mut files: Vec<_> = paths
        .into_iter()
        .map(|path| {
            let data = std::fs::metadata(&path).ok();
            let bytes = data.as_ref().map_or(0, std::fs::Metadata::len);
            let modified = data
                .and_then(|data| data.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_secs());
            (path, bytes, modified)
        })
        .collect();
    match args.text("sort") {
        Some("date") => files.sort_by_key(|(.., modified)| std::cmp::Reverse(*modified)),
        Some("size") => files.sort_by_key(|(_, bytes, _)| std::cmp::Reverse(*bytes)),
        _ => {}
    }
    let offset = args.integer("offset").unwrap_or(0) as usize;
    let limit = args.integer("limit").unwrap_or(200) as usize;
    let shown: Vec<_> = files
        .iter()
        .skip(offset)
        .take(limit)
        .map(|(path, bytes, modified)| {
            json!({
                "path": path,
                "kind": kind_of(path),
                "bytes": bytes,
                "modified": date(*modified),
            })
        })
        .collect();
    let more = offset + shown.len() < files.len();
    Ok(json!({"folder": folder, "total": files.len(), "more": more, "files": shown}).into())
}

/// UTC date of a time in seconds, as `2026-12-24T10:20:30Z`.
fn date(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days of the civil calendar, with years that start in March.
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn find_duplicates(args: &Args, context: &Context) -> Result<Reply, String> {
    let folder = args.folder("folder")?;
    let paths = walk(
        &folder,
        args.flag("recursive"),
        context,
        &images::is_picture,
    )?;
    let stop = AtomicBool::new(false);
    let compared = AtomicUsize::new(0);
    let groups = crate::app::duplicate_groups(&paths, &stop, &|| {
        let done = compared.fetch_add(1, Ordering::Relaxed) + 1;
        if (context.cancelled)() {
            stop.store(true, Ordering::Release);
        }
        if done.is_multiple_of(20) {
            (context.progress)(done as f64, paths.len() as f64, "");
        }
    });
    context.check()?;
    let copies: usize = groups.iter().map(|group| group.len() - 1).sum();
    let groups: Vec<_> = groups
        .iter()
        .map(|group| json!({"best": group[0], "copies": group[1..]}))
        .collect();
    Ok(json!({"compared": paths.len(), "copies": copies, "groups": groups}).into())
}

fn tags_read(args: &Args, context: &Context) -> Result<Reply, String> {
    let mut files = Vec::new();
    for path in args.files(images::is_picture)? {
        context.check()?;
        let tags = tags::read(&path);
        files.push(json!({"path": path, "stars": tags.stars, "keywords": tags.keywords}));
    }
    Ok(json!({"files": files}).into())
}

fn tags_write(args: &Args, context: &Context) -> Result<Reply, String> {
    let words = |name: &str| {
        let words: Vec<_> = args.list(name).iter().filter_map(Value::as_str).collect();
        tags::parse_keywords(&words.join(","))
    };
    let (add, remove) = (words("add"), words("remove"));
    if ["stars", "keywords", "add", "remove"]
        .iter()
        .all(|name| args.get(name).is_none())
    {
        return Err("Use 'stars', 'keywords', 'add' or 'remove'.".into());
    }
    let paths = args.files(images::is_picture)?;
    let mut files = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        context.check()?;
        (context.progress)(index as f64, paths.len() as f64, "");
        let before = tags::read(path);
        let mut after = before.clone();
        if let Some(stars) = args.integer("stars") {
            after.stars = stars as u8;
        }
        if args.get("keywords").is_some() {
            after.keywords = words("keywords");
        }
        after.keywords.retain(|word| {
            !remove
                .iter()
                .any(|gone| gone.to_lowercase() == word.to_lowercase())
        });
        for word in &add {
            if !after.has_keyword(word) {
                after.keywords.push(word.clone());
            }
        }
        let mut entry = json!({"path": path, "stars": after.stars, "keywords": after.keywords});
        if after != before
            && let Err(error) = tags::write(path, &after)
        {
            entry = json!({"path": path, "error": error});
        }
        files.push(entry);
    }
    Ok(json!({"files": files}).into())
}

type Archive = zip::ZipArchive<std::fs::File>;

fn open_archive(args: &Args) -> Result<Archive, String> {
    let path = args.file("path")?;
    let file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
    let archive = zip::ZipArchive::new(file)
        .map_err(|error| format!("{} is not a ZIP: {error}", path.display()))?;
    if archive.len() > 100_000 {
        return Err("The ZIP has too many files.".into());
    }
    Ok(archive)
}

fn archive_list(args: &Args, _: &Context) -> Result<Reply, String> {
    let mut archive = open_archive(args)?;
    let mut files = Vec::new();
    for index in 0..archive.len() {
        let file = archive
            .by_index_raw(index)
            .map_err(|error| error.to_string())?;
        if file.is_dir() {
            continue;
        }
        if let Ok(name) = file.name() {
            files.push(json!({"name": name, "bytes": file.size(), "kind": kind_of(Path::new(name.as_ref()))}));
        }
    }
    Ok(json!({"total": files.len(), "files": files}).into())
}

fn archive_extract(args: &Args, context: &Context) -> Result<Reply, String> {
    use std::io::Read;
    const LARGEST: u64 = 4 << 30;
    let mut archive = open_archive(args)?;
    let folder = args
        .path("output_folder")?
        .ok_or("Missing argument: output_folder.")?;
    let names: Vec<_> = args
        .list("names")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut written = Vec::new();
    let mut left = LARGEST;
    let total = archive.len();
    for index in 0..total {
        context.check()?;
        let mut file = archive.by_index(index).map_err(|error| error.to_string())?;
        let name = file.name().map_err(|error| error.to_string())?.into_owned();
        if file.is_dir() || !(names.is_empty() || names.contains(&name.as_str())) {
            continue;
        }
        (context.progress)(index as f64, total as f64, &name);
        // A name such as "../x" must not leave the folder.
        let inside = file
            .enclosed_name()
            .ok_or_else(|| format!("The ZIP has a dangerous name: {name}"))?;
        let path = folder.join(inside);
        writable(&path, args.flag("overwrite"))?;
        let mut output = std::fs::File::create(&path).map_err(|error| error.to_string())?;
        // The size that the ZIP declares can be false.
        let copied = std::io::copy(&mut file.by_ref().take(left + 1), &mut output);
        drop(output);
        let bytes = match copied {
            Ok(bytes) if bytes <= left => bytes,
            result => {
                let _ = std::fs::remove_file(&path);
                return Err(result.map_or_else(
                    |error| format!("{name}: {error}"),
                    |_| "The ZIP has more than 4 GB.".into(),
                ));
            }
        };
        left -= bytes;
        written.push(path);
    }
    if written.is_empty() {
        return Err("There is nothing with those names in the ZIP.".into());
    }
    Ok(json!({"folder": folder, "files": written}).into())
}

fn screen_capture(args: &Args, _: &Context) -> Result<Reply, String> {
    use crate::platform::screenshot::{capture_screen, screens};
    let screens = screens();
    let region: Vec<i32> = args
        .list("region")
        .iter()
        .filter_map(|value| value.as_f64().map(|value| value as i32))
        .collect();
    let area = match (&region[..], args.integer("screen")) {
        ([], None) => None,
        ([], Some(number)) => Some(
            *screens
                .get(number as usize - 1)
                .ok_or_else(|| format!("There are {} screens.", screens.len()))?,
        ),
        ([left, top, width, height], None) if *width > 0 && *height > 0 => Some([
            *left,
            *top,
            left.saturating_add(*width),
            top.saturating_add(*height),
        ]),
        (_, Some(_)) => return Err("Use 'screen' or 'region', not both.".into()),
        _ => return Err("'region' must be [left, top, width, height] and not empty.".into()),
    };
    let output = args.path("output")?.map(|path| path.with_extension("png"));
    if let Some(path) = &output {
        writable(path, args.flag("overwrite"))?;
    }
    let (width, height, bgra) = capture_screen(area)?;
    if let Some(path) = &output {
        image::save_buffer(
            path,
            &straight_rgba(&bgra),
            width,
            height,
            image::ColorType::Rgba8,
        )
        .map_err(|error| error.to_string())?;
    }
    let list: Vec<_> = screens
        .iter()
        .map(|[left, top, right, bottom]| {
            json!({"left": left, "top": top, "width": right - left, "height": bottom - top})
        })
        .collect();
    Ok(Reply {
        pictures: vec![images::reduced(width, height, bgra)?],
        ..json!({"width": width, "height": height, "output": output, "screens": list}).into()
    })
}

#[cfg(test)]
#[test]
fn dates_are_civil() {
    assert_eq!(date(0), "1970-01-01T00:00:00Z");
    assert_eq!(date(951_827_696), "2000-02-29T12:34:56Z");
    assert_eq!(date(1_798_070_400), "2026-12-24T00:00:00Z");
}
