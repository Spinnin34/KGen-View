//! Where a video comes from: a file of this computer or a link.
use std::path::Path;

/// The address when the path is a link to the internet.
pub fn link(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    let scheme = |name: &str| {
        text.get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name))
    };
    (scheme("https://") || scheme("http://")).then_some(text)
}

/// A link that the player can open, without spaces around it.
pub fn checked_link(text: &str) -> Option<&str> {
    let text = text.trim();
    let host = link(Path::new(text))?.split_once("://")?.1;
    let host = &host[..host.find(['/', '?', '#']).unwrap_or(host.len())];
    (text.len() <= 4096
        && !host.is_empty()
        && !host.contains(['@', '\\'])
        && !text
            .chars()
            .any(|value| value.is_control() || value.is_whitespace()))
    .then_some(text)
}

/// The name that a link shows, without the server and the parameters.
pub fn link_name(link: &str) -> &str {
    let clean = &link[..link.find(['?', '#']).unwrap_or(link.len())];
    let rest = clean.split_once("://").map_or(clean, |(_, rest)| rest);
    rest.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(rest)
}

/// Whether the link names a video or a list of a broadcast.
pub fn is_video_link(text: &str) -> bool {
    checked_link(text).is_some_and(|link| {
        let name = Path::new(link_name(link));
        crate::catalog::is_video(name)
            || name.extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("m3u8") || extension.eq_ignore_ascii_case("mpd")
            })
    })
}

/// The address of a file, as LibVLC asks for the subtitles.
pub(super) fn file_uri(path: &str) -> String {
    let (prefix, rest) = match path.strip_prefix(r"\\") {
        Some(share) => ("file://", share),
        None => ("file:///", path),
    };
    let mut uri = prefix.to_owned();
    for byte in rest.bytes() {
        match byte {
            b'\\' => uri.push('/'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(char::from(byte));
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_links_are_links() {
        assert!(link(Path::new("HTTPS://a.org/x")).is_some());
        for path in [r"C:\https\a.mp4", "ftp://a.org/x", "file:///c:/a.mp4", "ñ"] {
            assert_eq!(link(Path::new(path)), None);
        }
        assert_eq!(
            checked_link(" http://a.org/v.mp4\n"),
            Some("http://a.org/v.mp4")
        );
        for text in [
            "https://",
            "https://u@a.org/",
            "https://a.org/a b",
            "https:///x",
        ] {
            assert_eq!(checked_link(text), None);
        }
    }

    #[test]
    fn links_have_a_short_name() {
        assert_eq!(link_name("https://a.org/dir/film.mp4?key=1/2"), "film.mp4");
        assert_eq!(link_name("https://a.org/"), "a.org");
        assert!(is_video_link("https://a.org/live.m3u8?x=1"));
        assert!(is_video_link("https://a.org/film.MP4"));
        assert!(!is_video_link("https://a.org/photo.png"));
    }

    #[test]
    fn subtitle_addresses_escape_the_path() {
        assert_eq!(
            file_uri(r"C:\Años 100%\a#1.srt"),
            "file:///C:/A%C3%B1os%20100%25/a%231.srt"
        );
        assert_eq!(file_uri(r"\\nas\tv\a.srt"), "file://nas/tv/a.srt");
    }
}
