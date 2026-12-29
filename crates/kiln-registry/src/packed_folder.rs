//! An app's folder as one `.tar.zst` file (or `.tar`, see [`Compression`]): what the folder holds, not the
//! folder's own name, so it can be installed under any.
//!
//! Only folders, files and symbolic links are kept, and of their modes only
//! whether a file can be run. Nothing in a packed folder can land, or lead,
//! outside the folder it is unpacked into.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Compression {
    #[default]
    Zstd,
    /// For what has to be unpacked by a Mac that has nothing of Kiln yet: its
    /// `tar` can't read zstd
    None,
}

/// Every zstd file starts with these
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xb5, 0x2f, 0xfd];

/// Pack what `folder` holds. The same content always gives the same bytes.
pub fn pack(folder: &Path, compression: Compression, mut out: impl Write) -> io::Result<()> {
    let folder = folder.canonicalize()?;
    match compression {
        Compression::Zstd => {
            let level = 0; // zstd's own default
            let mut tar = tar::Builder::new(zstd::Encoder::new(&mut out, level)?);
            pack_entries(&mut tar, &folder, Path::new(""))?;
            tar.into_inner()?.finish()?;
        }
        Compression::None => {
            let mut tar = tar::Builder::new(&mut out);
            pack_entries(&mut tar, &folder, Path::new(""))?;
            tar.into_inner()?;
        }
    }
    out.flush()
}

fn pack_entries<W: Write>(tar: &mut tar::Builder<W>, root: &Path, inside: &Path) -> io::Result<()> {
    // Sorted, so the bytes don't depend on the disk's order
    let mut names = BTreeMap::<OsString, fs::FileType>::new();
    for entry in fs::read_dir(root.join(inside))? {
        let entry = entry?;
        names.insert(entry.file_name(), entry.file_type()?);
    }
    for (name, kind) in names {
        let inside = inside.join(name);
        let path = root.join(&inside);
        let mut header = tar::Header::new_gnu();
        header.set_mtime(0);
        header.set_size(0);
        if kind.is_dir() {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            tar.append_data(&mut header, &inside, io::empty())?;
            pack_entries(tar, root, &inside)?;
        } else if kind.is_symlink() {
            check_link(root, &path)?;
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_mode(0o777);
            tar.append_link(&mut header, &inside, fs::read_link(&path)?)?;
        } else if kind.is_file() {
            let file = File::open(&path)?;
            let about = file.metadata()?;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(if about.permissions().mode() & 0o111 != 0 { 0o755 } else { 0o644 });
            header.set_size(about.len());
            tar.append_data(&mut header, &inside, file)?;
        } else {
            return Err(refused(&path, "is not a file, folder or link"));
        }
    }
    Ok(())
}

/// Unpack into `folder`, which is created and must not exist. Everything is
/// on the disk when this returns; when it fails, part of `folder` may be left.
pub fn unpack(packed: impl Read, folder: &Path) -> io::Result<()> {
    let mut packed = BufReader::new(packed);
    let mut start = Vec::new();
    packed.by_ref().take(ZSTD_MAGIC.len() as u64).read_to_end(&mut start)?;
    if start.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let packed = start.as_slice().chain(packed);
    if start == ZSTD_MAGIC {
        unpack_tar(zstd::Decoder::new(packed)?, folder)
    } else {
        unpack_tar(packed, folder)
    }
}

fn unpack_tar(tar: impl Read, folder: &Path) -> io::Result<()> {
    fs::create_dir(folder)?;
    let root = folder.canonicalize()?;
    let mut links = Vec::new();
    let mut folders = vec![root.clone()];
    let mut tar = tar::Archive::new(tar);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let inside = entry.path()?.into_owned();
        let path = path_within(&root, &inside)?;
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                fs::create_dir(&path)?;
                folders.push(path);
            }
            tar::EntryType::Regular => {
                let mode = if entry.header().mode()? & 0o111 != 0 { 0o755 } else { 0o644 };
                // `create_new` never writes through a link
                let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&path)?;
                io::copy(&mut entry, &mut file)?;
                file.sync_all()?;
            }
            tar::EntryType::Symlink => {
                let target = entry.link_name()?.ok_or_else(|| refused(&inside, "is a link to nothing"))?;
                std::os::unix::fs::symlink(target, &path)?;
                links.push(path);
            }
            _ => return Err(refused(&inside, "is not a file, folder or link")),
        }
    }
    // Once everything is there: a link may lead through others
    for link in &links {
        check_link(&root, link)?;
    }
    for folder in &folders {
        File::open(folder)?.sync_all()?;
    }
    Ok(())
}

/// Where an entry goes: `root` joined to a path of plain names whose folders
/// are real folders already unpacked, not links
fn path_within(root: &Path, inside: &Path) -> io::Result<PathBuf> {
    let mut path = root.to_path_buf();
    let mut parts = inside.components().peekable();
    if parts.peek().is_none() {
        return Err(refused(inside, "has no name"));
    }
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(refused(inside, "leads out of the folder"));
        };
        path.push(name);
        if parts.peek().is_some() && !fs::symlink_metadata(&path).is_ok_and(|about| about.is_dir()) {
            return Err(refused(inside, "is not in a folder of the packed ones"));
        }
    }
    Ok(path)
}

/// A link must be relative (it has to work wherever the folder is) and lead
/// to something within `root`
fn check_link(root: &Path, link: &Path) -> io::Result<()> {
    if fs::read_link(link)?.is_absolute() || !link.canonicalize().is_ok_and(|target| target.starts_with(root)) {
        return Err(refused(link, "is a link that leads out of the folder, or to nothing"));
    }
    Ok(())
}

fn refused(path: &Path, why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{} {why}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// Kind, path, and content (or what a link leads to)
    type Entry<'a> = (tar::EntryType, &'a str, &'a str);

    /// A `.tar.zst` of these entries, with paths no honest packer would write
    fn packed(entries: &[Entry]) -> Vec<u8> {
        let mut tar = tar::Builder::new(zstd::Encoder::new(Vec::new(), 0).unwrap());
        for (kind, path, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(*kind);
            header.set_mode(0o6755);
            // Past the checks of `set_path` and `set_link_name`
            header.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
            let mut body = content.as_bytes();
            if *kind != tar::EntryType::Regular {
                header.as_gnu_mut().unwrap().linkname[..content.len()].copy_from_slice(body);
                body = b"";
            }
            header.set_size(body.len() as u64);
            header.set_cksum();
            tar.append(&header, body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn a_folder_comes_back_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("App.app");
        fs::create_dir_all(app.join("Contents/Frameworks/K/Versions/A")).unwrap();
        fs::create_dir(app.join("empty")).unwrap();
        fs::write(app.join("Contents/program"), b"run me").unwrap();
        fs::set_permissions(app.join("Contents/program"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(app.join("Contents/Frameworks/K/Versions/A/K"), vec![7; 300_000]).unwrap();
        symlink("A", app.join("Contents/Frameworks/K/Versions/Current")).unwrap();
        symlink("Versions/Current/K", app.join("Contents/Frameworks/K/K")).unwrap();
        let long = format!("{}/{}", "d".repeat(120), "f".repeat(120));
        fs::create_dir(app.join("d".repeat(120))).unwrap();
        fs::write(app.join(&long), b"long").unwrap();

        for compression in [Compression::Zstd, Compression::None] {
            let mut bytes = Vec::new();
            pack(&app, compression, &mut bytes).unwrap();
            let mut again = Vec::new();
            pack(&app, compression, &mut again).unwrap();
            assert_eq!(bytes, again);
            let out = dir.path().join(format!("{compression:?}"));
            unpack(bytes.as_slice(), &out).unwrap();
            assert!(unpack(bytes.as_slice(), &out).is_err(), "never over a folder that is there");
            comes_back(&out, &long);
        }
    }

    fn comes_back(out: &Path, long: &str) {
        assert_eq!(fs::read(out.join("Contents/program")).unwrap(), b"run me");
        assert_eq!(fs::metadata(out.join("Contents/program")).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read(out.join("Contents/Frameworks/K/K")).unwrap(), vec![7; 300_000]);
        assert_eq!(fs::read_link(out.join("Contents/Frameworks/K/Versions/Current")).unwrap(), Path::new("A"));
        assert_eq!(fs::read(out.join(long)).unwrap(), b"long");
        assert!(out.join("empty").is_dir());
    }

    #[test]
    fn nothing_lands_or_leads_outside() {
        use tar::EntryType::{Block, Directory, Link, Regular, Symlink};
        let cases: &[(&str, &[Entry])] = &[
            ("up", &[(Regular, "../stolen", "x")]),
            ("up from within", &[(Directory, "a", ""), (Regular, "a/../../stolen", "x")]),
            ("absolute", &[(Regular, "/tmp/kiln-registry-stolen", "x")]),
            ("the folder itself", &[(Regular, ".", "x")]),
            ("through a link", &[(Symlink, "a", ".."), (Regular, "a/stolen", "x")]),
            ("over a link", &[(Symlink, "a", "../stolen"), (Regular, "a", "x")]),
            ("link up", &[(Symlink, "a", "../secret")]),
            ("absolute link", &[(Symlink, "a", "/etc/passwd")]),
            ("link to nothing", &[(Symlink, "a", "nothing")]),
            (
                "links that go up together",
                &[
                    (Directory, "x", ""),
                    (Directory, "x/y", ""),
                    (Symlink, "x/y/up", "../.."),
                    (Symlink, "x/y/out", "up/../secret"),
                ],
            ),
            ("hard link", &[(Link, "a", "../secret")]),
            ("device", &[(Block, "a", "")]),
            ("twice", &[(Regular, "a", "x"), (Regular, "a", "y")]),
        ];
        for (name, entries) in cases {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("secret"), b"s").unwrap();
            let err = unpack(packed(entries).as_slice(), &dir.path().join("out")).expect_err(name);
            assert!(!dir.path().join("stolen").exists(), "{name}: {err}");
            assert!(!Path::new("/tmp/kiln-registry-stolen").exists(), "{name}: {err}");
        }
        // The same maker, with nothing wrong: no set-user-id bit survives
        let dir = tempfile::tempdir().unwrap();
        let fine = packed(&[(Directory, "x", ""), (Regular, "x/a", "1"), (Symlink, "b", "x/a")]);
        unpack(fine.as_slice(), &dir.path().join("out")).unwrap();
        let mode = fs::metadata(dir.path().join("out/x/a")).unwrap().permissions().mode();
        assert_eq!(mode & 0o7000, 0);
    }

    #[test]
    fn packing_refuses_what_unpacking_would() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("app")).unwrap();
        fs::write(dir.path().join("secret"), b"s").unwrap();
        symlink("../secret", dir.path().join("app/link")).unwrap();
        assert!(pack(&dir.path().join("app"), Compression::Zstd, io::sink()).is_err());
    }

    #[test]
    fn a_file_cut_short_is_an_error() {
        let whole = packed(&[(tar::EntryType::Regular, "a", &"abc".repeat(500))]);
        let dir = tempfile::tempdir().unwrap();
        for cut in [0, 3, whole.len() / 2, whole.len() - 1] {
            assert!(unpack(&whole[..cut], &dir.path().join(format!("{cut}"))).is_err(), "cut at {cut}");
        }
    }
}
