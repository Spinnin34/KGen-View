//! Stars and tags of an image. They go in the file itself with the fields that
//! Explorer shows, or in an XMP file next to it when the format has none.
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use crate::imaging::is_camera_raw;
use windows::{
    Win32::{
        Foundation::{ERROR_SHARING_VIOLATION, PROPERTYKEY},
        System::Com::{
            CoTaskMemFree,
            StructuredStorage::{
                InitPropVariantFromStringVector, PROPVARIANT, PropVariantToStringVectorAlloc,
                PropVariantToUInt32WithDefault,
            },
        },
        UI::Shell::PropertiesSystem::{
            GETPROPERTYSTOREFLAGS, GPS_DEFAULT, GPS_READWRITE, IPropertyStore,
            SHGetPropertyStoreFromParsingName,
        },
    },
    core::{GUID, PCWSTR, PWSTR},
};

const RATING: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x64440492_4c8b_11d1_8b70_080036b11a03),
    pid: 9,
};
const KEYWORDS: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9),
    pid: 5,
};
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
/// Marks the XMP files that KGen View can rewrite.
const TOOLKIT: &str = "KGen View";
const MAX_SIDECAR_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    /// From 0, without rating, to 5.
    pub stars: u8,
    pub keywords: Vec<String>,
}

impl Tags {
    pub fn is_empty(&self) -> bool {
        self.stars == 0 && self.keywords.is_empty()
    }

    pub fn has_keyword(&self, wanted: &str) -> bool {
        let wanted = wanted.to_lowercase();
        self.keywords
            .iter()
            .any(|keyword| keyword.to_lowercase() == wanted)
    }

    pub fn stars_text(&self) -> String {
        stars_text(self.stars)
    }
}

pub fn stars_text(stars: u8) -> String {
    (1..=5)
        .map(|star| if star <= stars { '★' } else { '☆' })
        .collect()
}

/// Splits the text of the tag prompt.
pub fn parse_keywords(text: &str) -> Vec<String> {
    let mut keywords: Vec<String> = Vec::new();
    for keyword in text.split([',', ';']).map(str::trim) {
        if !keyword.is_empty()
            && !keywords
                .iter()
                .any(|known| known.to_lowercase() == keyword.to_lowercase())
        {
            keywords.push(keyword.to_owned());
        }
    }
    keywords
}

pub fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".xmp");
    name.into()
}

pub fn read(path: &Path) -> Tags {
    // What was marked here replaces what the camera wrote.
    if is_camera_raw(path)
        && let Some(tags) = read_sidecar(&sidecar(path))
    {
        return tags;
    }
    let mut tags = read_properties(path).unwrap_or_default();
    if let Some(extra) = read_sidecar(&sidecar(path)) {
        if tags.stars == 0 {
            tags.stars = extra.stars;
        }
        if tags.keywords.is_empty() {
            tags.keywords = extra.keywords;
        }
    }
    tags
}

pub fn write(path: &Path, tags: &Tags) -> Result<(), String> {
    let companion = sidecar(path);
    if is_camera_raw(path) {
        return write_sidecar(&companion, tags);
    }
    match write_properties(path, tags) {
        // The file has the data now, so an older companion is not needed.
        Ok(()) => write_sidecar(&companion, &Tags::default()),
        Err(error) if error.code() == ERROR_SHARING_VIOLATION.to_hresult() => {
            Err(format!("Otro programa está usando la imagen: {error}"))
        }
        Err(_) => write_sidecar(&companion, tags),
    }
}

/// Moves the companion of an image that has just been renamed.
pub fn follow_rename(from: &Path, to: &Path) {
    let (from, to) = (sidecar(from), sidecar(to));
    if from.is_file()
        && !to.exists()
        && let Err(error) = fs::rename(&from, &to)
    {
        eprintln!("KGen View could not move the XMP file: {error}");
    }
}

fn open_store(path: &Path, flags: GETPROPERTYSTOREFLAGS) -> windows::core::Result<IPropertyStore> {
    let mut wide = crate::platform::explorer::shell_path_units(path);
    wide.push(0);
    unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(wide.as_ptr()), None, flags) }
}

fn read_properties(path: &Path) -> windows::core::Result<Tags> {
    let store = open_store(path, GPS_DEFAULT)?;
    let rating = unsafe { store.GetValue(&RATING)? };
    let stars = from_windows_rating(unsafe { PropVariantToUInt32WithDefault(&rating, 0) });
    let value = unsafe { store.GetValue(&KEYWORDS)? };
    Ok(Tags {
        stars,
        keywords: strings(&value),
    })
}

fn strings(value: &PROPVARIANT) -> Vec<String> {
    let mut list: *mut PWSTR = std::ptr::null_mut();
    let mut count = 0;
    if value.is_empty()
        || unsafe { PropVariantToStringVectorAlloc(value, &mut list, &mut count) }.is_err()
        || list.is_null()
    {
        return Vec::new();
    }
    // Every string and the list itself belong to the caller.
    unsafe {
        let texts = std::slice::from_raw_parts(list, count as usize)
            .iter()
            .filter_map(|text| {
                let copy = text.to_string().ok();
                CoTaskMemFree(Some(text.0.cast()));
                copy
            })
            .collect();
        CoTaskMemFree(Some(list.cast()));
        texts
    }
}

fn write_properties(path: &Path, tags: &Tags) -> windows::core::Result<()> {
    const ATTEMPTS: u32 = 6;
    let mut attempt = 1;
    loop {
        let result = commit_properties(path, tags);
        match &result {
            // The viewer may still be reading the same image.
            Err(error)
                if error.code() == ERROR_SHARING_VIOLATION.to_hresult() && attempt < ATTEMPTS =>
            {
                std::thread::sleep(Duration::from_millis(60));
                attempt += 1;
            }
            _ => return result,
        }
    }
}

fn commit_properties(path: &Path, tags: &Tags) -> windows::core::Result<()> {
    let store = open_store(path, GPS_READWRITE)?;
    let rating = if tags.stars == 0 {
        PROPVARIANT::default()
    } else {
        PROPVARIANT::from(to_windows_rating(tags.stars))
    };
    let texts: Vec<Vec<u16>> = tags
        .keywords
        .iter()
        .map(|keyword| keyword.encode_utf16().chain([0]).collect())
        .collect();
    let pointers: Vec<_> = texts.iter().map(|text| PCWSTR(text.as_ptr())).collect();
    let keywords = if pointers.is_empty() {
        PROPVARIANT::default()
    } else {
        unsafe { InitPropVariantFromStringVector(Some(&pointers))? }
    };
    unsafe {
        store.SetValue(&RATING, &rating)?;
        store.SetValue(&KEYWORDS, &keywords)?;
        store.Commit()
    }
}

/// Windows stores 1, 25, 50, 75 and 99 for its five stars.
fn to_windows_rating(stars: u8) -> u32 {
    [0, 1, 25, 50, 75, 99][usize::from(stars.min(5))]
}

fn from_windows_rating(rating: u32) -> u8 {
    match rating {
        0 => 0,
        1..=12 => 1,
        13..=37 => 2,
        38..=62 => 3,
        63..=87 => 4,
        _ => 5,
    }
}

fn load_sidecar(path: &Path) -> Option<String> {
    (fs::metadata(path).ok()?.len() <= MAX_SIDECAR_BYTES)
        .then(|| fs::read_to_string(path).ok())
        .flatten()
}

fn read_sidecar(path: &Path) -> Option<Tags> {
    parse_sidecar(&load_sidecar(path)?)
}

fn parse_sidecar(text: &str) -> Option<Tags> {
    let document = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let rating = document.descendants().find_map(|node| {
        node.attribute((XMP, "Rating")).or_else(|| {
            node.has_tag_name((XMP, "Rating"))
                .then(|| node.text())
                .flatten()
        })
    });
    let keywords = document
        .descendants()
        .find(|node| node.has_tag_name((DC, "subject")))
        .into_iter()
        .flat_map(|subject| subject.descendants())
        .filter(|node| node.has_tag_name((RDF, "li")))
        .filter_map(|node| node.text())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect();
    Some(Tags {
        // Rejected photos have -1, which is not a rating.
        stars: rating
            .and_then(|value| value.trim().parse::<f32>().ok())
            .map_or(0, |value| value.clamp(0.0, 5.0).round() as u8),
        keywords,
    })
}

/// Only files from KGen View are rewritten: others can hold edits that would be
/// lost.
pub fn owns_sidecar(path: &Path) -> bool {
    load_sidecar(path).is_some_and(|text| {
        roxmltree::Document::parse(&text).is_ok_and(|document| {
            document
                .root_element()
                .attributes()
                .any(|attribute| attribute.name() == "xmptk" && attribute.value() == TOOLKIT)
        })
    })
}

fn write_sidecar(path: &Path, tags: &Tags) -> Result<(), String> {
    let exists = path.is_file();
    let ours = !exists || owns_sidecar(path);
    if tags.is_empty() && !(exists && ours) {
        return Ok(());
    }
    if !ours {
        return Err(format!(
            "Otro programa ha creado {} y KGen View no lo modifica.",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    let result = if tags.is_empty() {
        fs::remove_file(path)
    } else {
        replace_file(path, &sidecar_text(tags))
    };
    result.map_err(|error| format!("No se pudo guardar la valoración: {error}"))
}

fn replace_file(path: &Path, text: &str) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(name);
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })
}

fn sidecar_text(tags: &Tags) -> String {
    let items: String = tags
        .keywords
        .iter()
        .map(|keyword| format!("     <rdf:li>{}</rdf:li>\n", escape(keyword)))
        .collect();
    let subject = if items.is_empty() {
        String::new()
    } else {
        format!("   <dc:subject>\n    <rdf:Bag>\n{items}    </rdf:Bag>\n   </dc:subject>\n")
    };
    format!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"{TOOLKIT}\">\n <rdf:RDF xmlns:rdf=\"{RDF}\">\n  <rdf:Description rdf:about=\"\" xmlns:xmp=\"{XMP}\" xmlns:dc=\"{DC}\" xmp:Rating=\"{}\">\n{subject}  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n",
        tags.stars
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    fn sample() -> Tags {
        Tags {
            stars: 4,
            keywords: vec!["playa".into(), "sol & <mar>".into()],
        }
    }

    #[test]
    fn stars_use_the_windows_scale() {
        for stars in 0..=5 {
            assert_eq!(from_windows_rating(to_windows_rating(stars)), stars);
        }
        assert_eq!(stars_text(3), "★★★☆☆");
    }

    #[test]
    fn keywords_are_trimmed_and_unique() {
        assert_eq!(
            parse_keywords(" playa, Sol;playa ,, SOL"),
            ["playa", "Sol"].map(String::from)
        );
        assert!(sample().has_keyword("PLAYA"));
        assert!(!sample().has_keyword("play"));
    }

    #[test]
    fn sidecars_survive_a_round_trip_and_other_writers() {
        assert_eq!(parse_sidecar(&sidecar_text(&sample())), Some(sample()));
        let foreign = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"><xmp:Rating>2</xmp:Rating></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        assert_eq!(parse_sidecar(foreign).unwrap().stars, 2);
        let path = std::env::temp_dir().join(format!("kgen-tags-{}.xmp", std::process::id()));
        fs::write(&path, foreign).unwrap();
        assert!(write_sidecar(&path, &sample()).is_err());
        assert!(write_sidecar(&path, &Tags::default()).is_ok());
        assert_eq!(fs::read_to_string(&path).unwrap(), foreign);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn images_keep_their_pixels_when_they_are_tagged() {
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        for extension in ["jpg", "png"] {
            let path =
                std::env::temp_dir().join(format!("kgen-tags-{}.{extension}", std::process::id()));
            image::RgbImage::from_fn(40, 30, |x, y| image::Rgb([x as u8 * 6, y as u8 * 8, 90]))
                .save(&path)
                .unwrap();
            let pixels = image::open(&path).unwrap().to_rgb8();
            write(&path, &sample()).unwrap();
            assert_eq!(read(&path), sample(), "{extension}");
            assert_eq!(image::open(&path).unwrap().to_rgb8(), pixels);
            write(&path, &Tags::default()).unwrap();
            assert_eq!(read(&path), Tags::default(), "{extension}");
            assert!(!sidecar(&path).exists());
            fs::remove_file(path).unwrap();
        }
        if initialized {
            unsafe { CoUninitialize() };
        }
    }
}
