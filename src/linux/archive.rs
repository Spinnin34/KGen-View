use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

use crate::catalog::natural_cmp;

const MAX_ARCHIVE_ENTRIES: usize = 100_000;
const MAX_ARCHIVE_IMAGES: usize = 20_000;
const MAX_ARCHIVE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const MAX_MEMBER_BYTES: u64 = 512 * 1024 * 1024;
const COPY_BUFFER_SIZE: usize = 128 * 1024;

static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
struct Member {
    index: usize,
    name: String,
    size: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct ArchiveCatalog {
    path: PathBuf,
    source_stamp: (u64, Option<SystemTime>),
    members: Vec<Member>,
}

#[derive(Debug)]
pub(crate) struct ExtractedMember {
    pub(crate) path: PathBuf,
    pub(crate) archive_path: PathBuf,
    pub(crate) name: String,
}

impl ArchiveCatalog {
    pub(crate) fn is_archive_path(path: &Path) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("zip") || extension.eq_ignore_ascii_case("cbz")
            })
    }

    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
        if metadata.len() > MAX_ARCHIVE_BYTES {
            return Err("El archivo comprimido supera el límite de 4 GiB.".into());
        }
        let source_stamp = (metadata.len(), metadata.modified().ok());
        let file = File::open(path).map_err(|error| error.to_string())?;
        let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err("El archivo comprimido contiene demasiados elementos.".into());
        }

        let mut members = Vec::new();
        for index in 0..archive.len() {
            let Ok(file) = archive.by_index_raw(index) else {
                continue;
            };
            if file.is_dir() {
                continue;
            }
            let Ok(raw_name) = file.name() else {
                continue;
            };
            let member_path = Path::new(raw_name.as_ref());
            if !crate::linux::image::is_supported(member_path)
                || member_path.enclosed_name().is_none()
                || file.size() > MAX_MEMBER_BYTES
            {
                continue;
            }
            members.push(Member {
                index,
                name: member_path.to_string_lossy().replace('\\', "/"),
                size: file.size(),
            });
            if members.len() > MAX_ARCHIVE_IMAGES {
                return Err("El archivo comprimido contiene demasiadas imágenes.".into());
            }
        }
        members.sort_unstable_by(|left, right| {
            natural_cmp(&left.name, &right.name).then_with(|| left.index.cmp(&right.index))
        });
        if members.is_empty() {
            return Err("El archivo comprimido no contiene imágenes compatibles.".into());
        }
        if archive_stamp(path)? != source_stamp {
            return Err("El archivo comprimido cambió mientras se abría.".into());
        }
        Ok(Self {
            path: path.to_path_buf(),
            source_stamp,
            members,
        })
    }

    pub(crate) fn adjacent_index(&self, current: usize, offset: isize) -> Option<usize> {
        if self.members.len() < 2 || current >= self.members.len() {
            return None;
        }
        Some((current as isize + offset).rem_euclid(self.members.len() as isize) as usize)
    }

    pub(crate) fn member_count(&self) -> usize {
        self.members.len()
    }

    pub(crate) fn member_name(&self, index: usize) -> Option<&str> {
        self.members.get(index).map(|member| member.name.as_str())
    }

    pub(crate) fn extract(&self, index: usize) -> Result<ExtractedMember, String> {
        if archive_stamp(&self.path)? != self.source_stamp {
            return Err("El archivo comprimido cambió. Vuelve a abrirlo.".into());
        }
        let member = self
            .members
            .get(index)
            .ok_or_else(|| "La imagen seleccionada ya no está disponible.".to_owned())?;
        let file = File::open(&self.path).map_err(|error| error.to_string())?;
        let mut archive = zip::ZipArchive::new(file).map_err(|error| error.to_string())?;
        let mut entry = archive
            .by_index(member.index)
            .map_err(|error| error.to_string())?;
        if entry.size() != member.size || entry.size() > MAX_MEMBER_BYTES {
            return Err("El tamaño de la imagen comprimida no coincide con su índice.".into());
        }

        let extension = Path::new(&member.name)
            .extension()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "La imagen comprimida no tiene una extensión válida.".to_owned())?;
        let mut temporary = None;
        for _ in 0..8 {
            let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "kgen-view-{}-{sequence}.{extension}",
                std::process::id()
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    temporary = Some((path, file));
                    break;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("No se pudo crear el archivo temporal: {error}")),
            }
        }
        let (temporary_path, mut output) =
            temporary.ok_or_else(|| "No se pudo reservar un archivo temporal único.".to_owned())?;
        let result = (|| {
            copy_member(&mut entry, &mut output, member.size)?;
            output.sync_all().map_err(|error| error.to_string())?;
            if archive_stamp(&self.path)? != self.source_stamp {
                return Err("El archivo comprimido cambió durante la extracción.".into());
            }
            Ok(())
        })();
        drop(output);
        if let Err(error) = result {
            let _ = fs::remove_file(&temporary_path);
            return Err(error);
        }
        Ok(ExtractedMember {
            path: temporary_path,
            archive_path: self.path.clone(),
            name: member.name.clone(),
        })
    }
}

impl Drop for ExtractedMember {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn archive_stamp(path: &Path) -> Result<(u64, Option<SystemTime>), String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    Ok((metadata.len(), metadata.modified().ok()))
}

fn copy_member(
    reader: &mut impl Read,
    writer: &mut impl Write,
    expected: u64,
) -> Result<(), String> {
    let mut buffer = [0; COPY_BUFFER_SIZE];
    let mut copied = 0u64;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        copied = copied
            .checked_add(read as u64)
            .filter(|copied| *copied <= MAX_MEMBER_BYTES)
            .ok_or_else(|| "La imagen descomprimida supera el límite de 512 MiB.".to_owned())?;
        writer
            .write_all(&buffer[..read])
            .map_err(|error| error.to_string())?;
    }
    if copied != expected {
        return Err("La imagen descomprimida no coincide con el tamaño indicado.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::Write,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::*;

    fn test_directory() -> PathBuf {
        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "kgen-linux-archive-{}-{sequence}",
            std::process::id()
        ))
    }

    #[test]
    fn members_use_natural_order_and_extract_without_using_archive_paths() {
        let directory = test_directory();
        fs::create_dir(&directory).expect("create temporary archive directory");
        let path = directory.join("pages.cbz");
        let file = File::create(&path).expect("create test archive");
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer
            .start_file("folder/page10.png", options)
            .expect("add page 10");
        writer.write_all(b"ten").expect("write page 10");
        writer
            .start_file("folder/page2.png", options)
            .expect("add page 2");
        writer.write_all(b"two").expect("write page 2");
        writer
            .start_file("../escape.png", options)
            .expect("add traversal entry");
        writer.write_all(b"bad").expect("write traversal entry");
        writer.finish().expect("finish test archive");

        let catalog = ArchiveCatalog::open(&path).expect("open archive catalog");
        assert_eq!(catalog.member_count(), 2);
        assert_eq!(catalog.member_name(0), Some("folder/page2.png"));
        assert_eq!(catalog.member_name(1), Some("folder/page10.png"));

        let extracted = catalog.extract(0).expect("extract first page");
        assert_eq!(
            fs::read(&extracted.path).expect("read extracted page"),
            b"two"
        );
        let extracted_path = extracted.path.clone();
        drop(extracted);
        assert!(!extracted_path.exists());

        fs::remove_dir_all(directory).expect("remove temporary archive directory");
    }
}
