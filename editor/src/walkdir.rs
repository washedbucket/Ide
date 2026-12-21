//! Walking a directory tree, depth first, with a depth limit and a filter that can skip whole subtrees. It keeps the
//! shape of the `walkdir` crate the IDE was written against (WalkDir::new(..).max_depth(..).into_iter().filter_entry(..))
//! so callers stay as they were, without the outside crate. Symbolic links are not followed.

use std::fs;
use std::path::{Path, PathBuf};

pub struct WalkDir {
    root: PathBuf,
    min_depth: usize,
    max_depth: usize,
}

impl WalkDir {
    pub fn new(root: impl AsRef<Path>) -> Self {
        WalkDir { root: root.as_ref().to_path_buf(), min_depth: 0, max_depth: usize::MAX }
    }
    pub fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }
    pub fn min_depth(mut self, depth: usize) -> Self {
        self.min_depth = depth;
        self
    }
}

#[derive(Debug, Clone)]
pub struct DirEntry {
    path: PathBuf,
    depth: usize,
    file_type: fs::FileType,
}

impl DirEntry {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn into_path(self) -> PathBuf {
        self.path
    }
    pub fn depth(&self) -> usize {
        self.depth
    }
    pub fn file_type(&self) -> fs::FileType {
        self.file_type
    }
    pub fn file_name(&self) -> &std::ffi::OsStr {
        self.path.file_name().unwrap_or(self.path.as_os_str())
    }
    pub fn metadata(&self) -> std::io::Result<fs::Metadata> {
        fs::symlink_metadata(&self.path)
    }
}

pub type Error = std::io::Error;

pub struct IntoIter {
    min_depth: usize,
    max_depth: usize,
    /// Directories still to read, each with the entries left in it.
    stack: Vec<(usize, std::vec::IntoIter<std::io::Result<fs::DirEntry>>)>,
    root: Option<PathBuf>,
}

impl IntoIterator for WalkDir {
    type Item = Result<DirEntry, Error>;
    type IntoIter = IntoIter;
    fn into_iter(self) -> IntoIter {
        IntoIter { min_depth: self.min_depth, max_depth: self.max_depth, stack: Vec::new(), root: Some(self.root) }
    }
}

impl IntoIter {
    /// Yields only entries the predicate accepts; a rejected directory is not entered.
    pub fn filter_entry<P: FnMut(&DirEntry) -> bool>(self, predicate: P) -> FilterEntry<P> {
        FilterEntry { inner: self, predicate }
    }

    fn push_dir(&mut self, path: &Path, depth: usize) -> Option<Error> {
        if depth >= self.max_depth {
            return None;
        }
        match fs::read_dir(path) {
            Ok(read) => {
                // Sorted by name, so walks are repeatable.
                let mut entries: Vec<_> = read.collect();
                entries.sort_by_key(|e| e.as_ref().map(|e| e.file_name()).ok());
                self.stack.push((depth + 1, entries.into_iter()));
                None
            }
            Err(e) => Some(e),
        }
    }

    fn next_entry(&mut self, skip_dir: &mut dyn FnMut(&DirEntry) -> bool) -> Option<Result<DirEntry, Error>> {
        if let Some(root) = self.root.take() {
            let meta = match fs::symlink_metadata(&root) {
                Ok(m) => m,
                Err(e) => return Some(Err(e)),
            };
            let entry = DirEntry { path: root.clone(), depth: 0, file_type: meta.file_type() };
            if !skip_dir(&entry) {
                return self.next_entry(skip_dir);
            }
            if meta.is_dir()
                && let Some(e) = self.push_dir(&root, 0)
            {
                return Some(Err(e));
            }
            if self.min_depth == 0 {
                return Some(Ok(entry));
            }
        }
        loop {
            let (depth, iter) = self.stack.last_mut()?;
            let depth = *depth;
            let Some(next) = iter.next() else {
                self.stack.pop();
                continue;
            };
            let entry = match next.and_then(|e| Ok(DirEntry { file_type: e.file_type()?, path: e.path(), depth })) {
                Ok(e) => e,
                Err(e) => return Some(Err(e)),
            };
            if !skip_dir(&entry) {
                continue;
            }
            if entry.file_type.is_dir()
                && let Some(e) = self.push_dir(&entry.path, depth)
            {
                return Some(Err(e));
            }
            if depth >= self.min_depth {
                return Some(Ok(entry));
            }
        }
    }
}

impl Iterator for IntoIter {
    type Item = Result<DirEntry, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        self.next_entry(&mut |_| true)
    }
}

pub struct FilterEntry<P> {
    inner: IntoIter,
    predicate: P,
}

impl<P: FnMut(&DirEntry) -> bool> Iterator for FilterEntry<P> {
    type Item = Result<DirEntry, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        let predicate = &mut self.predicate;
        self.inner.next_entry(predicate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_depth_first_with_limits_and_skips_filtered_directories() {
        let dir = std::env::temp_dir().join(format!("cascade-ide-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("a/b/c")).unwrap();
        fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        fs::write(dir.join("a/one.txt"), "1").unwrap();
        fs::write(dir.join("a/b/c/deep.txt"), "2").unwrap();
        fs::write(dir.join("node_modules/x/skip.txt"), "3").unwrap();
        let names = |it: Vec<DirEntry>| {
            it.iter()
                .map(|e| e.path().strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/"))
                .collect::<Vec<_>>()
        };
        let all: Vec<DirEntry> = WalkDir::new(&dir).into_iter().flatten().collect();
        assert!(names(all.clone()).contains(&"a/b/c/deep.txt".to_string()));
        let shallow: Vec<DirEntry> = WalkDir::new(&dir).max_depth(2).into_iter().flatten().collect();
        assert!(!names(shallow).iter().any(|n| n.contains("deep")));
        let filtered: Vec<DirEntry> = WalkDir::new(&dir)
            .min_depth(1)
            .into_iter()
            .filter_entry(|e| e.file_name() != "node_modules")
            .flatten()
            .collect();
        let f = names(filtered);
        assert!(
            !f.iter().any(|n| n.contains("skip"))
                && f.contains(&"a/one.txt".to_string())
                && !f.contains(&String::new())
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
