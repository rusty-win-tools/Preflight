use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE, Graphics::Gdi::*, Storage::FileSystem::*,
};

const NO_FOLLOW: u32 = FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_OPEN_REPARSE_POINT;
const RECALL: u32 =
    FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Resident,
    Placeholder,
    Reparse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub bytes: u64,
    ticks: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Metadata {
    pub state: State,
    pub dir: bool,
    pub hidden: bool,
    pub stamp: Stamp,
    pub attributes: u32,
    pub tag: u32,
}

fn classify(attrs: u32, tag: u32) -> State {
    let cloud = tag & 0xffff_0fff == 0x9000_001a || matches!(tag, 0x8000_0015 | 0x8000_0021);
    if attrs & (RECALL | FILE_ATTRIBUTE_UNPINNED) != 0 || cloud {
        State::Placeholder
    } else if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        State::Reparse
    } else {
        State::Resident
    }
}

pub fn component(s: &str) -> bool {
    let stem = s
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_uppercase();
    !s.is_empty()
        && s.len() <= 768
        && !s.ends_with(['.', ' '])
        && !s.contains(['/', '\\', '?', '*', '<', '>', '|', ':', '"'])
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        && !matches!(
            stem.as_str(),
            "NUL" | "AUX" | "PRN" | "CON" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
        })
}

pub fn relative(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 8192 && path.split('\\').count() <= 100 && path.split('\\').all(component),
        "Unsupported relative path: {path:?}"
    );
    Ok(())
}

pub fn local(path: &Path) -> Result<()> {
    let raw = path.to_str().context("Use a Unicode path")?;
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        bail!("Select an absolute local path")
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        bail!("Network shares and device paths are not accessed")
    };
    ensure!(
        parts.next() == Some(Component::RootDir) && raw.as_bytes().get(2) == Some(&b'\\'),
        "Use a local Windows path"
    );
    if raw.len() > 3 {
        relative(&raw[3..])?;
    }
    let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
    ensure!(
        matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 5 | 6),
        "Not a local drive. Copy the project to a local drive before scanning"
    );
    Ok(())
}

pub fn key(path: &Path) -> String {
    path.to_string_lossy().to_uppercase()
}

pub fn inside(path: &Path, root: &Path) -> bool {
    Path::new(&key(path)).starts_with(key(root))
}

// Read directory-entry attributes, including the reparse tag, before opening anything.
pub fn probe(path: &Path) -> Result<Option<Metadata>> {
    local(path)?;
    if path.parent().is_none() {
        return Ok(Some(Metadata {
            state: State::Resident,
            dir: true,
            hidden: false,
            stamp: Stamp { bytes: 0, ticks: 0 },
            attributes: 0,
            tag: 0,
        }));
    }
    let wide: Vec<_> = r"\\?\"
        .encode_utf16()
        .chain(path.as_os_str().encode_wide())
        .chain([0])
        .collect();
    let mut entry = WIN32_FIND_DATAW::default();
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut entry) };
    if handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        if err.kind() == ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(err.into());
    }
    unsafe {
        FindClose(handle);
    }
    let attrs = entry.dwFileAttributes;
    let time = entry.ftLastWriteTime;
    Ok(Some(Metadata {
        state: classify(attrs, entry.dwReserved0),
        dir: attrs & FILE_ATTRIBUTE_DIRECTORY != 0,
        hidden: attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0,
        stamp: Stamp {
            bytes: (entry.nFileSizeHigh as u64) << 32 | entry.nFileSizeLow as u64,
            ticks: (time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64,
        },
        attributes: attrs,
        tag: entry.dwReserved0,
    }))
}

pub fn pin(dir: &Path) -> Result<File> {
    let metadata = probe(dir)?.with_context(|| format!("Folder not found: {}", dir.display()))?;
    ensure!(
        metadata.state == State::Resident && metadata.dir,
        "Folder is a placeholder, link or not local: {}",
        dir.display()
    );
    let handle = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(NO_FOLLOW | FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)?;
    let checked = handle.metadata()?;
    ensure!(
        checked.is_dir() && classify(checked.file_attributes(), 0) == State::Resident,
        "Folder changed during preflight"
    );
    Ok(handle)
}

pub fn tree(dir: &Path) -> Result<Vec<File>> {
    local(dir)?;
    let mut folders: Vec<_> = dir.ancestors().collect();
    folders.reverse();
    folders.into_iter().map(pin).collect()
}

pub fn parents(path: &Path) -> Result<Vec<File>> {
    tree(
        path.parent()
            .context("Select a file or project folder, not the entire drive")?,
    )
}

pub fn open(path: &Path, expected: Stamp) -> Result<File> {
    let m = probe(path)?.context("File no longer exists. Scan again")?;
    ensure!(
        m.state == State::Resident && !m.dir && m.stamp == expected,
        "File changed or became unavailable. Scan again"
    );
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(NO_FOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file()
            && classify(metadata.file_attributes(), 0) == State::Resident
            && metadata.file_size() == expected.bytes
            && metadata.last_write_time() == expected.ticks,
        "File changed between inspection and opening"
    );
    Ok(file)
}

pub fn destination(root: &Path, relative_path: &str) -> Result<(PathBuf, Vec<File>)> {
    relative(relative_path)?;
    let mut guards = vec![];
    let mut path = root.to_owned();
    let mut parts = relative_path.split('\\').peekable();
    while let Some(next) = parts.next() {
        path.push(next);
        if parts.peek().is_some() {
            if probe(&path)?.is_none() {
                fs::create_dir(&path)?;
            }
            guards.push(pin(&path)?);
        }
    }
    ensure!(
        probe(&path)?.is_none(),
        "Collection would overwrite another file: {relative_path}"
    );
    Ok((path, guards))
}

#[derive(Default)]
pub struct Fonts(pub HashSet<String>);

impl Fonts {
    pub fn installed() -> Self {
        unsafe extern "system" fn add(
            font: *const LOGFONTW,
            _: *const TEXTMETRICW,
            _: u32,
            data: isize,
        ) -> i32 {
            // GDI supplies the descriptor and this callback is synchronous with enumeration.
            let face = unsafe { &(*font).lfFaceName };
            let n = face.iter().position(|&ch| ch == 0).unwrap_or(face.len());
            let name = String::from_utf16_lossy(&face[..n]);
            if !name.is_empty() {
                unsafe { &mut *(data as *mut Fonts) }
                    .0
                    .insert(name.trim_start_matches('@').to_lowercase());
            }
            1
        }
        let mut fonts = Self::default();
        let params = LOGFONTW {
            lfCharSet: DEFAULT_CHARSET,
            ..Default::default()
        };
        unsafe {
            let dc = GetDC(std::ptr::null_mut());
            if !dc.is_null() {
                EnumFontFamiliesExW(dc, &params, Some(add), (&raw mut fonts) as isize, 0);
                ReleaseDC(std::ptr::null_mut(), dc);
            }
        }
        fonts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_attribute_combinations_without_opening_content() {
        for attr in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_UNPINNED,
        ] {
            assert_eq!(
                classify(attr | FILE_ATTRIBUTE_READONLY, 0),
                State::Placeholder
            );
        }
        assert_eq!(
            classify(FILE_ATTRIBUTE_REPARSE_POINT, 0x9000_501a),
            State::Placeholder
        );
        assert_eq!(
            classify(FILE_ATTRIBUTE_REPARSE_POINT, 0xa000_000c),
            State::Reparse
        );
        assert_eq!(classify(FILE_ATTRIBUTE_ARCHIVE, 0), State::Resident);
        for unsafe_name in [
            "..\\file",
            "NUL.mp4",
            "a:stream",
            "file. ",
            "C:\\root",
            "\\\\host\\name",
        ] {
            assert!(relative(unsafe_name).is_err());
        }
    }
}
