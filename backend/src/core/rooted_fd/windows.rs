//! Windows run folders (KT-2652). Only the volume root is opened by path.
//! Every subsequent open takes one child name relative to a held directory.
//! FILE_OPEN_REPARSE_POINT opens the entry itself, including for deletion.
//! No directory in the chain shares delete access while we use it.
//! https://learn.microsoft.com/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntcreatefile

use super::*;
use std::fs::File;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Prefix};
use std::ptr;
use std::sync::Arc;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem as nt;
use windows_sys::Win32::Foundation::{
    RtlNtStatusToDosError, ERROR_DIRECTORY, ERROR_NO_MORE_FILES, ERROR_REPARSE_POINT_ENCOUNTERED,
    OBJ_CASE_INSENSITIVE, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

const SHARING: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
const DIRECTORY: u32 = FILE_LIST_DIRECTORY | FILE_TRAVERSE;
type Id = (u64, u64);

pub struct Dir {
    file: File,
    id: Id,
    parent: Option<Arc<Dir>>,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

// Exclude alternate streams, path syntax and Win32 aliases, even though
// NT would accept some of them as literal names.
fn component(name: &OsStr) -> io::Result<Vec<u16>> {
    let text = name.to_string_lossy();
    let stem = text
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n));
    if device
        || text.is_empty()
        || text.ends_with(['.', ' '])
        || text.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || text.chars().any(|c| c < ' ')
    {
        return Err(invalid());
    }
    let wide: Vec<_> = name.encode_wide().collect();
    if wide.len() > 255 {
        return Err(invalid());
    }
    Ok(wide)
}

fn status(result: i32) -> io::Result<()> {
    if result == 0 {
        return Ok(());
    }
    // SAFETY: converts an NTSTATUS value, no pointer arguments.
    Err(io::Error::from_raw_os_error(
        unsafe { RtlNtStatusToDosError(result) } as i32,
    ))
}

fn info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut value = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: live handle and a writable structure of the specified type.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut value) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value)
}

fn linked(value: &BY_HANDLE_FILE_INFORMATION) -> bool {
    value.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn check_entry(value: &BY_HANDLE_FILE_INFORMATION) -> io::Result<()> {
    if linked(value) {
        return Err(io::Error::from_raw_os_error(
            ERROR_REPARSE_POINT_ENCOUNTERED as i32,
        ));
    }
    if value.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 && value.nNumberOfLinks != 1 {
        return Err(invalid());
    }
    Ok(())
}

impl Dir {
    fn new(file: File, parent: Option<Arc<Dir>>) -> io::Result<Self> {
        let value = info(&file)?;
        check_entry(&value)?;
        if value.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            return Err(io::Error::from_raw_os_error(ERROR_DIRECTORY as i32));
        }
        let id = (
            value.dwVolumeSerialNumber as u64,
            ((value.nFileIndexHigh as u64) << 32) | value.nFileIndexLow as u64,
        );
        Ok(Self { file, id, parent })
    }

    fn pin(&self) -> io::Result<Arc<Self>> {
        Ok(Arc::new(Self {
            file: self.file.try_clone()?,
            id: self.id,
            parent: self.parent.clone(),
        }))
    }

    // Only the removal code can consume a reparse point as an entry.
    fn entry(&self, name: &OsStr, access: u32, disposition: u32, kind: u32) -> io::Result<File> {
        let mut wide = component(name)?;
        let bytes = (wide.len() * 2) as u16;
        let child = UNICODE_STRING {
            Length: bytes,
            MaximumLength: bytes,
            Buffer: wide.as_mut_ptr(),
        };
        let attrs = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: self.file.as_raw_handle(),
            ObjectName: &child,
            Attributes: OBJ_CASE_INSENSITIVE,
            ..Default::default()
        };
        let mut handle = ptr::null_mut();
        let mut iosb = IO_STATUS_BLOCK::default();
        // SAFETY: all buffers and the parent live through this synchronous
        // call. No EA, allocation size or security descriptor is supplied.
        status(unsafe {
            nt::NtCreateFile(
                &mut handle,
                access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                &attrs,
                &mut iosb,
                ptr::null(),
                FILE_ATTRIBUTE_NORMAL,
                if disposition == nt::FILE_CREATE && kind == nt::FILE_NON_DIRECTORY_FILE {
                    0
                } else {
                    SHARING
                },
                disposition,
                kind | nt::FILE_OPEN_REPARSE_POINT | nt::FILE_SYNCHRONOUS_IO_NONALERT,
                ptr::null(),
                0,
            )
        })?;
        // SAFETY: NtCreateFile returned a new, owned handle on success.
        Ok(unsafe { File::from_raw_handle(handle) })
    }

    pub fn open_under(base: &Path, parts: &[&str], create: bool) -> io::Result<Option<Self>> {
        let mut path = base.components();
        let Some(Component::Prefix(prefix)) = path.next() else {
            return Err(invalid());
        };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        if path.next() != Some(Component::RootDir) {
            return Err(invalid());
        }
        let volume = [drive as u16, b':' as u16, b'\\' as u16, 0];
        // SAFETY: volume is a NUL-terminated drive root. A mapped drive
        // is not a local volume even though it has a drive letter.
        if !matches!(
            unsafe { GetDriveTypeW(volume.as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK
        ) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let file = File::options()
            .read(true)
            .access_mode(DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
            .share_mode(SHARING)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(format!(r"\\?\{}:\", drive as char))?;
        let mut dir = Self::new(file, None)?;
        for part in path.chain(parts.iter().map(|p| Component::Normal(OsStr::new(p)))) {
            let Component::Normal(name) = part else {
                return Err(invalid());
            };
            dir = if create {
                dir.create_child(name)?
            } else if let Some(child) = dir.open_child(name)? {
                child
            } else {
                return Ok(None);
            };
        }
        Ok(Some(dir))
    }

    fn child(&self, name: &OsStr, how: u32) -> io::Result<Self> {
        let file = self.entry(name, DIRECTORY, how, nt::FILE_DIRECTORY_FILE)?;
        Self::new(file, Some(self.pin()?))
    }

    pub fn open_child(&self, name: impl AsRef<OsStr>) -> io::Result<Option<Self>> {
        missing(self.child(name.as_ref(), nt::FILE_OPEN))
    }

    pub fn create_child(&self, name: impl AsRef<OsStr>) -> io::Result<Self> {
        self.child(name.as_ref(), nt::FILE_OPEN_IF)
    }

    pub fn create_new_child(&self, name: impl AsRef<OsStr>) -> io::Result<Self> {
        self.child(name.as_ref(), nt::FILE_CREATE)
    }

    pub fn is_link_refusal(error: &io::Error) -> bool {
        error.raw_os_error() == Some(ERROR_REPARSE_POINT_ENCOUNTERED as i32)
    }

    pub fn is_not_a_directory(error: &io::Error) -> bool {
        error.raw_os_error() == Some(ERROR_DIRECTORY as i32)
    }

    pub fn device(&self) -> io::Result<u64> {
        Ok(self.id.0)
    }

    pub fn dev_ino(&self) -> io::Result<Id> {
        Ok(self.id)
    }

    fn contains_id(&self, id: Id) -> bool {
        std::iter::successors(Some(self), |dir| dir.parent.as_deref()).any(|dir| dir.id == id)
    }

    pub fn check_outside(&self, protected: &[PathBuf]) -> io::Result<()> {
        for path in protected {
            if let Some(closed) = Self::open_under(path, &[], false)? {
                if self.contains_id(closed.id) || closed.contains_id(self.id) {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("overlaps {}, which agents cannot read", path.display()),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn path(&self) -> io::Result<PathBuf> {
        let mut buf = vec![0u16; 32768];
        // SAFETY: size is the number of writable UTF-16 units.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                self.file.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        if len >= buf.len() {
            return Err(invalid());
        }
        Ok(OsString::from_wide(&buf[..len]).into())
    }
}

fn missing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

impl Dir {
    pub fn exists(&self, name: &OsStr) -> io::Result<bool> {
        Ok(missing(self.entry(name, 0, nt::FILE_OPEN, 0))?.is_some())
    }

    fn regular(&self, name: &OsStr, access: u32) -> io::Result<Option<File>> {
        let Some(file) = missing(self.entry(name, access, nt::FILE_OPEN, 0))? else {
            return Ok(None);
        };
        let value = info(&file)?;
        check_entry(&value)?;
        if value.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            return Err(invalid());
        }
        Ok(Some(file))
    }

    pub fn open_regular(&self, name: impl AsRef<OsStr>) -> io::Result<Option<File>> {
        self.regular(name.as_ref(), FILE_GENERIC_READ)
    }

    pub fn open_regular_rw(&self, name: impl AsRef<OsStr>) -> io::Result<Option<File>> {
        self.regular(name.as_ref(), FILE_GENERIC_READ | FILE_GENERIC_WRITE)
    }

    pub fn create_excl(&self, name: &OsStr, _mode: u32) -> io::Result<File> {
        self.entry(
            name,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
            nt::FILE_CREATE,
            nt::FILE_NON_DIRECTORY_FILE,
        )
    }

    pub fn create_temp(&self, mode: u32) -> io::Result<(File, OsString)> {
        let name = OsString::from(format!(".kronn-{}.tmp", uuid::Uuid::new_v4()));
        Ok((self.create_excl(&name, mode)?, name))
    }

    pub fn write_file(&self, name: impl AsRef<OsStr>, bytes: &[u8]) -> io::Result<()> {
        self.write_from(name, &mut &*bytes)
    }

    pub fn write_from(&self, name: impl AsRef<OsStr>, source: &mut dyn io::Read) -> io::Result<()> {
        let dest = component(name.as_ref())?;
        let (mut file, _) = self.create_temp(0o600)?;
        let result = io::copy(source, &mut file).and_then(|_| self.rename(&file, &dest, true));
        if result.is_err() {
            let _ = dispose(&file);
        }
        result
    }

    // FILE_RENAME_INFORMATION takes a counted name, relative to the target
    // directory. The source is still the exclusive handle we wrote.
    fn rename(&self, source: &File, name: &[u16], replace: bool) -> io::Result<()> {
        use nt::FILE_RENAME_INFORMATION as Rename;
        let bytes = std::mem::size_of_val(name);
        let len = size_of::<Rename>() + bytes;
        let mut buf = vec![0u64; len.div_ceil(8)];
        let header = buf.as_mut_ptr().cast::<Rename>();
        let mut iosb = IO_STATUS_BLOCK::default();
        // SAFETY: the aligned allocation includes the header, name and
        // padding. Write the flexible array via the allocation's pointer.
        unsafe {
            (*header).Anonymous.ReplaceIfExists = u8::from(replace);
            (*header).RootDirectory = self.file.as_raw_handle();
            (*header).FileNameLength = bytes as u32;
            let out = buf
                .as_mut_ptr()
                .cast::<u8>()
                .add(offset_of!(Rename, FileName));
            ptr::copy_nonoverlapping(name.as_ptr().cast::<u8>(), out, bytes);
            status(nt::NtSetInformationFile(
                source.as_raw_handle(),
                &mut iosb,
                buf.as_ptr().cast(),
                len as u32,
                nt::FileRenameInformation,
            ))
        }
    }

    pub fn rename_from(
        &self,
        from: &Dir,
        name: impl AsRef<OsStr>,
        to: impl AsRef<OsStr>,
    ) -> io::Result<()> {
        let source = from.entry(name.as_ref(), DELETE, nt::FILE_OPEN, 0)?;
        check_entry(&info(&source)?)?;
        self.rename(&source, &component(to.as_ref())?, false)
    }

    pub fn names(&self) -> io::Result<Vec<OsString>> {
        self.names_up_to(usize::MAX)
    }

    pub fn names_up_to(&self, max: usize) -> io::Result<Vec<OsString>> {
        use FILE_ID_BOTH_DIR_INFO as Record;
        let mut names = Vec::new();
        let mut class = FileIdBothDirectoryRestartInfo;
        let mut buf = vec![0u64; 8192];
        let size = std::mem::size_of_val(buf.as_slice());
        while names.len() < max {
            // SAFETY: the aligned buffer holds size bytes and the handle
            // stays open. Each record and name is bounds checked below.
            if unsafe {
                GetFileInformationByHandleEx(
                    self.file.as_raw_handle(),
                    class,
                    buf.as_mut_ptr().cast(),
                    size as u32,
                )
            } == 0
            {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    break;
                }
                return Err(error);
            }
            class = FileIdBothDirectoryInfo;
            let mut start = 0;
            loop {
                // Read fields from bytes, without assuming the last record
                // has trailing padding or a NUL after its name.
                let field = |offset: usize| -> io::Result<usize> {
                    if start + offset + 4 > size {
                        return Err(invalid());
                    }
                    // SAFETY: four initialized bytes in the allocation.
                    Ok(unsafe {
                        buf.as_ptr()
                            .cast::<u8>()
                            .add(start + offset)
                            .cast::<u32>()
                            .read_unaligned()
                    } as usize)
                };
                let next = field(offset_of!(Record, NextEntryOffset))?;
                let len = field(offset_of!(Record, FileNameLength))?;
                let name = start + offset_of!(Record, FileName);
                if len == 0
                    || !len.is_multiple_of(2)
                    || len > size.saturating_sub(name)
                    || next != 0
                        && (next < name - start + len
                            || next > size - start
                            || !next.is_multiple_of(8))
                {
                    return Err(invalid());
                }
                // SAFETY: the name is 2-byte aligned and wholly in buf.
                let wide = unsafe {
                    std::slice::from_raw_parts(
                        buf.as_ptr().cast::<u8>().add(name).cast::<u16>(),
                        len / 2,
                    )
                };
                let entry = OsString::from_wide(wide);
                if entry != "." && entry != ".." {
                    names.push(entry);
                }
                if next == 0 || names.len() == max {
                    break;
                }
                start += next;
            }
        }
        Ok(names)
    }
}

fn dispose(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    // SAFETY: a live DELETE handle and an initialized disposition structure.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Dir {
    pub fn unlink_file(&self, name: &OsStr) -> io::Result<()> {
        if let Some(file) =
            missing(self.entry(name, DELETE, nt::FILE_OPEN, nt::FILE_NON_DIRECTORY_FILE))?
        {
            dispose(&file)?;
        }
        Ok(())
    }

    pub fn remove_child(&self, name: impl AsRef<OsStr>) -> io::Result<()> {
        self.remove_child_bounded(name, &mut |_| Ok(()))
    }

    // Return a directory to traverse, or unlink a leaf (including a
    // junction) using the very handle that was inspected.
    fn remove_or_enter(&self, name: &OsStr) -> io::Result<Option<Dir>> {
        let Some(file) = missing(self.entry(name, DELETE | FILE_LIST_DIRECTORY, nt::FILE_OPEN, 0))?
        else {
            return Ok(None);
        };
        let value = info(&file)?;
        if linked(&value) || value.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            dispose(&file)?;
            return Ok(None);
        }
        Self::new(file, Some(self.pin()?)).map(Some)
    }

    pub fn remove_child_bounded(
        &self,
        name: impl AsRef<OsStr>,
        charge: &mut dyn FnMut(usize) -> io::Result<()>,
    ) -> io::Result<()> {
        charge(1)?;
        let Some(top) = self.remove_or_enter(name.as_ref())? else {
            return Ok(());
        };
        let mut stack = vec![(top, Vec::<OsString>::new())];
        while !stack.is_empty() {
            let depth = stack.len();
            let Some((dir, pending)) = stack.last_mut() else {
                break;
            };
            if pending.is_empty() {
                *pending = dir.names_up_to(REMOVAL_BATCH)?;
                if pending.is_empty() {
                    dispose(&dir.file)?;
                    stack.pop();
                    continue;
                }
                charge(pending.len())?;
            }
            if let Some(entry) = pending.pop() {
                if let Some(child) = dir.remove_or_enter(&entry)? {
                    if depth >= MAX_DEPTH {
                        return Err(too_deep());
                    }
                    stack.push((child, Vec::new()));
                }
            }
        }
        Ok(())
    }

    pub fn copy_from(
        &self,
        from: &Dir,
        name: impl AsRef<OsStr>,
        to: impl AsRef<OsStr>,
    ) -> io::Result<()> {
        let source = from.open_child(name)?.ok_or(io::ErrorKind::NotFound)?;
        let dest = self.create_new_child(to)?;
        let mut stack = vec![(source.names()?, source, dest)];
        while !stack.is_empty() {
            let depth = stack.len();
            let Some((pending, source, dest)) = stack.last_mut() else {
                break;
            };
            let Some(name) = pending.pop() else {
                stack.pop();
                continue;
            };
            match source.open_child(&name) {
                Ok(Some(child)) => {
                    if depth >= MAX_DEPTH {
                        return Err(too_deep());
                    }
                    let target = dest.create_new_child(&name)?;
                    stack.push((child.names()?, child, target));
                }
                Err(err) if Self::is_not_a_directory(&err) => {
                    let mut file = source.open_regular(&name)?.ok_or(io::ErrorKind::NotFound)?;
                    dest.write_from(&name, &mut file)?;
                }
                Ok(None) => return Err(io::ErrorKind::NotFound.into()),
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use std::fs;

    fn open(path: &Path) -> Dir {
        Dir::open_under(path, &[], false).unwrap().unwrap()
    }

    #[test]
    fn a_junction_is_never_a_run_folder_or_a_subtree_to_remove() {
        let base = tempfile::tempdir().unwrap();
        let outside = base.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"secret").unwrap();
        let root = open(base.path());
        let run = root.create_new_child("run").unwrap();
        // A junction works without Developer Mode or symlink privileges.
        let made = std::process::Command::new("cmd.exe")
            .current_dir(base.path())
            .args(["/d", "/c", "mklink", "/J", r"run\junction", "outside"])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert_eq!(
            fs::read(base.path().join(r"run\junction\keep")).unwrap(),
            b"secret"
        );
        assert!(run.open_child("junction").is_err());
        assert!(run.create_child("junction").is_err());
        assert!(run.open_regular("junction").is_err());
        assert!(Dir::open_under(&base.path().join(r"run\junction"), &["new"], true).is_err());
        assert!(!outside.join("new").exists());
        assert!(root.copy_from(&root, "run", "copy").is_err());
        drop(run);
        root.remove_child("run").unwrap();
        assert!(!base.path().join("run").exists());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"secret");
    }

    #[test]
    fn a_child_is_one_component_and_cannot_address_a_stream_or_a_device() {
        let base = tempfile::tempdir().unwrap();
        let root = open(base.path());
        for name in [
            "",
            ".",
            "..",
            r"..\escape",
            "a/b",
            r"C:\other",
            "x:y",
            "NUL",
            "COM1.txt",
            "a\0b",
            "trailing ",
            "dot.",
        ] {
            assert!(root.write_file(name, b"x").is_err(), "{name:?}");
            assert!(root.open_child(name).is_err(), "{name:?}");
            assert!(root.remove_child(name).is_err(), "{name:?}");
        }
        assert!(root.names().unwrap().is_empty());
        assert!(Dir::open_under(Path::new(r"\\server\share"), &[], false).is_err());
        assert!(Dir::open_under(Path::new(r"C:relative"), &[], false).is_err());
    }

    #[test]
    fn replacing_an_output_does_not_write_through_a_hard_link() {
        let base = tempfile::tempdir().unwrap();
        let root = open(base.path());
        root.write_file("keep", b"secret").unwrap();
        fs::hard_link(base.path().join("keep"), base.path().join("out")).unwrap();
        assert!(root.open_regular("out").is_err());
        assert!(root.open_regular_rw("out").is_err());
        root.write_file("out", b"ok").unwrap();
        assert_eq!(fs::read(base.path().join("keep")).unwrap(), b"secret");
        assert_eq!(fs::read(base.path().join("out")).unwrap(), b"ok");
        let mut broken = std::io::repeat(0).take(7).chain(Broken);
        assert!(root.write_from("out", &mut broken).is_err());
        assert_eq!(fs::read(base.path().join("out")).unwrap(), b"ok");
        assert_eq!(root.names().unwrap().len(), 2);
    }

    use std::io::Read;
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("stream cut"))
        }
    }

    #[test]
    fn nested_runs_are_pinned_compared_by_id_and_copied_by_handle() {
        let base = tempfile::tempdir().unwrap();
        let root = open(base.path());
        let run = root.create_child("Été").unwrap();
        let nested = run.create_child("资料").unwrap();
        nested.write_file("a", b"one").unwrap();
        nested.write_file("b", b"two").unwrap();
        assert_eq!(nested.names_up_to(1).unwrap().len(), 1);
        assert_eq!(nested.names().unwrap().len(), 2);
        let path = nested.path().unwrap();
        assert_eq!(open(&path).dev_ino().unwrap(), nested.dev_ino().unwrap());
        assert!(nested.check_outside(&[base.path().to_path_buf()]).is_err());
        assert!(root.check_outside(&[path]).is_err());
        drop(run);
        assert!(fs::rename(base.path().join("Été"), base.path().join("moved")).is_err());
        root.copy_from(&root, "Été", "copy").unwrap();
        root.rename_from(&root, "copy", "live").unwrap();
        assert_eq!(fs::read(base.path().join(r"live\资料\a")).unwrap(), b"one");
        assert!(root
            .remove_child_bounded("live", &mut |_| Err(io::Error::other("limit")))
            .is_err());
        assert_eq!(fs::read(base.path().join(r"live\资料\b")).unwrap(), b"two");
        root.remove_child("live").unwrap();
        drop(nested);
        root.remove_child("Été").unwrap();
        assert!(root.names().unwrap().is_empty());
    }
}
