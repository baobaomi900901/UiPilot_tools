//! Only a URL selected by the native picker reaches this function. Handle-relative
//! traversal pins the directory chain and reads the selected regular file once.
use super::{read_bounded, FileOpenError as Error, OpenedText, MAX_TEXT_BYTES};
use std::{
    ffi::{CStr, CString},
    fs::File,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path},
};

fn local(file: &File) -> Result<(), Error> {
    let mut stat = MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::fstatfs(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(Error::FileOpenFailedError);
    }
    if unsafe { stat.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(Error::FileOpenUnsupportedError);
    }
    Ok(())
}
fn open_at(parent: &File, name: &CStr, directory: bool) -> Result<File, Error> {
    let mut stat = MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        return Err(Error::FileOpenFailedError);
    }
    let expected = unsafe { stat.assume_init() };
    if expected.st_mode & libc::S_IFMT
        != if directory {
            libc::S_IFDIR
        } else {
            libc::S_IFREG
        }
    {
        return Err(Error::FileOpenUnsupportedError);
    }
    let flags = libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_RDONLY
        | libc::O_NONBLOCK
        | if directory { libc::O_DIRECTORY } else { 0 };
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(Error::FileOpenFailedError);
    }
    let handle = unsafe { File::from_raw_fd(fd) };
    let actual = handle.metadata().map_err(|_| Error::FileOpenFailedError)?;
    if actual.dev() != expected.st_dev as u64
        || actual.ino() != expected.st_ino
        || (directory && !actual.is_dir())
        || (!directory && !actual.is_file())
    {
        return Err(Error::FileOpenUnsupportedError);
    }
    local(&handle)?;
    Ok(handle)
}
pub(crate) fn read_selected(path: &Path) -> Result<OpenedText, Error> {
    let mut parts = path.components().peekable();
    if parts.next() != Some(Component::RootDir) {
        return Err(Error::FileOpenUnsupportedError);
    }
    let mut directory = File::open("/").map_err(|_| Error::FileOpenFailedError)?;
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return Err(Error::FileOpenUnsupportedError);
        };
        let name = CString::new(name.as_bytes()).map_err(|_| Error::FileOpenUnsupportedError)?;
        let last = parts.peek().is_none();
        let handle = open_at(&directory, &name, !last)?;
        if last {
            if handle
                .metadata()
                .map_err(|_| Error::FileOpenFailedError)?
                .len()
                > MAX_TEXT_BYTES as u64
            {
                return Err(Error::FileOpenTooLargeError);
            }
            return read_bounded(
                name.to_str()
                    .map_err(|_| Error::FileOpenUnsupportedError)?
                    .to_owned(),
                handle,
            );
        }
        directory = handle;
    }
    Err(Error::FileOpenUnsupportedError)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_plugins::lifecycle_macos::tests::Temp;
    #[test]
    fn selected_local_file_preserves_bytes_and_refuses_links_and_non_files() {
        let temp = Temp::new();
        let root = temp.root();
        let file = root.join("synthetic.txt");
        std::fs::write(&file, b"\xef\xbb\xbf  a\r\n").unwrap();
        assert_eq!(
            read_selected(&file).unwrap(),
            OpenedText {
                name: "synthetic.txt".into(),
                text: "  a\r\n".into(),
                byte_length: 8
            }
        );
        let alias = root.join("alias.txt");
        std::os::unix::fs::symlink(&file, &alias).unwrap();
        assert_eq!(read_selected(&alias), Err(Error::FileOpenUnsupportedError));
        let alias_dir = root.join("alias-dir");
        std::os::unix::fs::symlink(root, &alias_dir).unwrap();
        assert_eq!(
            read_selected(&alias_dir.join("synthetic.txt")),
            Err(Error::FileOpenUnsupportedError)
        );
        assert_eq!(read_selected(root), Err(Error::FileOpenUnsupportedError));
        std::fs::write(&file, vec![b'x'; 8193]).unwrap();
        assert_eq!(read_selected(&file), Err(Error::FileOpenTooLargeError));
    }
}
