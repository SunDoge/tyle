use super::*;
use cap_std::fs::Dir;

/// A directory capability opened once by the host. Reject observed symlinks.
pub struct OsFs(Dir);
impl OsFs {
    pub fn new(root: impl AsRef<std::path::Path>) -> io::Result<Self> {
        Dir::open_ambient_dir(root, cap_std::ambient_authority()).map(Self)
    }
    fn lookup(&self, path: &str) -> io::Result<Metadata> {
        let mut kind = Metadata::Directory;
        let mut prefix = String::new();
        if path.is_empty() {
            return Ok(kind);
        }
        for part in path.split('/') {
            if kind != Metadata::Directory {
                return Err(ErrorKind::NotADirectory.into());
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            let m = self.0.symlink_metadata(&prefix)?;
            kind = if m.is_dir() {
                Metadata::Directory
            } else if m.is_file() {
                Metadata::File
            } else {
                return Err(ErrorKind::PermissionDenied.into());
            };
        }
        Ok(kind)
    }
}
impl Vfs for OsFs {
    fn metadata(&self, path: &str) -> io::Result<Metadata> {
        self.lookup(checked(path)?)
    }
    fn open(&self, path: &str) -> io::Result<Box<dyn Read + '_>> {
        if self.metadata(path)? != Metadata::File {
            return Err(ErrorKind::IsADirectory.into());
        }
        Ok(Box::new(self.0.open(path)?))
    }
    fn read_dir(&self, path: &str) -> io::Result<Vec<Entry>> {
        let path = checked(path)?;
        if self.lookup(path)? != Metadata::Directory {
            return Err(ErrorKind::NotADirectory.into());
        }
        let mut result = vec![];
        let entries = if path.is_empty() {
            self.0.entries()?
        } else {
            self.0.read_dir(path)?
        };
        for e in entries {
            let e = e?;
            let name = e
                .file_name()
                .into_string()
                .map_err(|_| ErrorKind::InvalidData)?;
            if !component(&name) {
                return Err(ErrorKind::InvalidData.into());
            }
            let ty = e.file_type()?;
            let kind = if ty.is_file() {
                Metadata::File
            } else if ty.is_dir() {
                Metadata::Directory
            } else {
                continue;
            };
            if result.len() >= 16384 {
                return Err(io::Error::other("VFS directory entry limit exceeded"));
            }
            result.push(Entry { name, kind });
        }
        result.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(result)
    }
}
