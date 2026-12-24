//! Toolbox that works without a window. The MCP server and the console share this list, so a tool
//! behaves the same way in both.
use std::path::PathBuf;

use serde_json::{Value, json};

pub(crate) mod args;
mod create;
mod files;
mod images;
mod models;
mod pdf;

pub(crate) use args::Args;
use args::{flag, integer, list, number, object, one_of, text};

/// What a tool can use while it works.
pub(crate) struct Context<'a> {
    pub cancelled: &'a (dyn Fn() -> bool + Sync),
    /// Done, total and message.
    pub progress: &'a (dyn Fn(f64, f64, &str) + Sync),
}

impl Context<'_> {
    pub fn check(&self) -> Result<(), String> {
        if (self.cancelled)() {
            Err("Cancelled.".into())
        } else {
            Ok(())
        }
    }
}

pub(crate) struct Picture {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

pub(crate) struct Reply {
    pub value: Value,
    /// Text to read in place of the value.
    pub text: Option<String>,
    pub pictures: Vec<Picture>,
}

impl From<Value> for Reply {
    fn from(value: Value) -> Self {
        Self {
            value,
            text: None,
            pictures: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Does not change anything.
    Reads,
    /// Creates files and only replaces others when asked.
    Creates,
    /// Changes files of the user.
    Changes,
}

pub(crate) struct Tool {
    pub name: &'static str,
    pub about: &'static str,
    pub effect: Effect,
    /// Creation of documents belongs to the assistant and is not in the console.
    pub assistant_only: bool,
    pub schema: fn() -> Value,
    pub run: fn(&Args, &Context) -> Result<Reply, String>,
}

const fn tool(
    name: &'static str,
    effect: Effect,
    schema: fn() -> Value,
    run: fn(&Args, &Context) -> Result<Reply, String>,
    about: &'static str,
) -> Tool {
    Tool {
        name,
        about,
        effect,
        assistant_only: false,
        schema,
        run,
    }
}

pub(crate) fn all() -> impl Iterator<Item = &'static Tool> {
    [
        create::TOOLS,
        pdf::TOOLS,
        images::TOOLS,
        models::TOOLS,
        files::TOOLS,
    ]
    .into_iter()
    .flatten()
}

pub(crate) fn find(name: &str) -> Option<&'static Tool> {
    all().find(|tool| tool.name == name)
}

impl Tool {
    /// Checks the arguments and runs. `base` is the folder of the relative paths; without it every
    /// path must be absolute.
    pub fn call(
        &self,
        arguments: &Value,
        base: Option<PathBuf>,
        context: &Context,
    ) -> Result<Reply, String> {
        args::validate(&(self.schema)(), arguments, "")?;
        with_com(|| (self.run)(&Args::new(arguments, base), context))
    }
}

/// Windows codecs need COM in the thread that uses them.
fn with_com<T>(work: impl FnOnce() -> T) -> T {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _apartment = Apartment(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    work()
}

pub(crate) use images::{edit_step, export_target, operations as edit_operations, reduced};

/// Where the results of a tool that can take several files go.
fn output_fields(mut fields: Vec<(&'static str, Value)>) -> Vec<(&'static str, Value)> {
    fields.extend([
        (
            "output",
            text("File to write. Only with one input."),
        ),
        (
            "output_folder",
            text("Folder of the results. It is created when missing. By default, next to each input."),
        ),
        (
            "suffix",
            text("Text added to the names, such as \"-small\"."),
        ),
        overwrite(),
    ]);
    fields
}

fn overwrite() -> (&'static str, Value) {
    (
        "overwrite",
        flag("Replace files that already exist. False by default."),
    )
}

/// Size of the pictures that the assistant looks at.
const LOOK_SIDE: u32 = 1400;

/// A picture to look at: JPEG, or PNG when it has transparent parts.
fn picture(width: u32, height: u32, bgra: &[u8]) -> Result<Picture, String> {
    use image::{ExtendedColorType, ImageEncoder, codecs};
    let mut bytes = Vec::new();
    let opaque = bgra.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255);
    let result = if opaque {
        let rgb: Vec<u8> = bgra
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[blue, green, red, _]| [red, green, blue])
            .collect();
        codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 88).write_image(
            &rgb,
            width,
            height,
            ExtendedColorType::Rgb8,
        )
    } else {
        codecs::png::PngEncoder::new(&mut bytes).write_image(
            &straight_rgba(bgra),
            width,
            height,
            ExtendedColorType::Rgba8,
        )
    };
    result.map_err(|error| format!("The picture could not be prepared: {error}"))?;
    Ok(Picture {
        bytes,
        mime: if opaque { "image/jpeg" } else { "image/png" },
    })
}

/// The viewer keeps premultiplied BGRA pixels.
fn straight_rgba(bgra: &[u8]) -> Vec<u8> {
    bgra.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[blue, green, red, alpha]| {
            let straight = |value: u8| {
                ((u32::from(value) * 255 + u32::from(alpha) / 2) / u32::from(alpha.max(1))).min(255)
                    as u8
            };
            [straight(red), straight(green), straight(blue), alpha]
        })
        .collect()
}

fn hex([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn parse_color(value: &str) -> Result<[u8; 3], String> {
    let digits = value.trim().trim_start_matches('#');
    let wrong = || format!("'{value}' is not a color. Use #rrggbb.");
    let full = match digits.len() {
        3 => digits.chars().flat_map(|digit| [digit, digit]).collect(),
        6 => digits.to_owned(),
        _ => return Err(wrong()),
    };
    let number = u32::from_str_radix(&full, 16).map_err(|_| wrong())?;
    let [_, red, green, blue] = number.to_be_bytes();
    Ok([red, green, blue])
}

#[cfg(test)]
mod tests;
