//! Folders are derived from VM names: a VM called `Lab/Web/Frontend` lives in
//! folder `Lab/Web` and is displayed as `Frontend`. Nothing is stored outside
//! Hyper-V, so folders survive reinstalls and are visible (as prefixes) in
//! every other Hyper-V tool. Moving a VM between folders is a rename.

use std::collections::BTreeMap;

pub const SEPARATOR: char = '/';

/// Splits a full VM name into `(folder_path, leaf_name)`.
///
/// Empty segments are ignored, so `"/a//b/"` is folder `a`, leaf `b`.
/// A name without any usable segment keeps its raw text as the leaf.
pub fn split(full_name: &str) -> (String, String) {
    let mut parts = segments(full_name);
    match parts.pop() {
        Some(leaf) => (parts.join("/"), leaf.to_owned()),
        None => (String::new(), full_name.to_owned()),
    }
}

pub fn leaf(full_name: &str) -> String {
    split(full_name).1
}

pub fn folder_of(full_name: &str) -> String {
    split(full_name).0
}

/// Joins a folder path and a leaf name into a full VM name.
pub fn join(folder: &str, leaf: &str) -> String {
    let folder = normalize(folder);
    let leaf = leaf.trim();
    if folder.is_empty() {
        leaf.to_owned()
    } else {
        format!("{folder}/{leaf}")
    }
}

/// Normalizes user input into a canonical folder path (`a/b/c`, no leading,
/// trailing or doubled separators, segments trimmed). Backslashes are
/// accepted as separators since that is what Windows users tend to type.
pub fn normalize(folder: &str) -> String {
    folder
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

pub fn parent(folder: &str) -> String {
    match folder.rfind(SEPARATOR) {
        Some(i) => folder[..i].to_owned(),
        None => String::new(),
    }
}

pub fn folder_leaf(folder: &str) -> &str {
    folder.rsplit(SEPARATOR).next().unwrap_or(folder)
}

/// `true` when `folder` is `ancestor` or nested somewhere below it.
pub fn is_within(folder: &str, ancestor: &str) -> bool {
    ancestor.is_empty()
        || folder == ancestor
        || (folder.len() > ancestor.len()
            && folder.starts_with(ancestor)
            && folder.as_bytes()[ancestor.len()] == SEPARATOR as u8)
}

/// Computes the name a VM gets when the folder `from` is renamed or moved to
/// `to`. Returns `None` if the VM is not inside `from`.
pub fn rebase(full_name: &str, from: &str, to: &str) -> Option<String> {
    let (folder, leaf) = split(full_name);
    if from.is_empty() || !is_within(&folder, from) {
        return None;
    }
    let rest = folder[from.len()..].trim_start_matches(SEPARATOR);
    let new_folder = match (to.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_owned(),
        (false, true) => to.to_owned(),
        (false, false) => format!("{to}/{rest}"),
    };
    Some(join(&new_folder, &leaf))
}

fn segments(full_name: &str) -> Vec<&str> {
    full_name
        .split(SEPARATOR)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

/// A node of the folder tree. `vms` holds indexes into the slice the tree
/// was built from.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Folder {
    /// Full path of this folder (`""` for the root).
    pub path: String,
    pub children: BTreeMap<String, Folder>,
    pub vms: Vec<usize>,
}

impl Folder {
    /// Builds the tree from full VM names. `extra_folders` lists folders that
    /// should exist even when empty (folders the user just created).
    pub fn build<'a>(
        names: impl IntoIterator<Item = &'a str>,
        extra_folders: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut root = Self::default();
        for (index, name) in names.into_iter().enumerate() {
            let (folder, _) = split(name);
            root.ensure(&folder).vms.push(index);
        }
        for folder in extra_folders {
            root.ensure(&normalize(folder));
        }
        root
    }

    fn ensure(&mut self, path: &str) -> &mut Self {
        let mut node = self;
        for segment in path.split(SEPARATOR).filter(|s| !s.is_empty()) {
            let child_path = if node.path.is_empty() {
                segment.to_owned()
            } else {
                format!("{}/{segment}", node.path)
            };
            node = node
                .children
                .entry(segment.to_owned())
                .or_insert_with(|| Self {
                    path: child_path,
                    ..Self::default()
                });
        }
        node
    }

    pub fn find(&self, path: &str) -> Option<&Self> {
        let mut node = self;
        for segment in path.split(SEPARATOR).filter(|s| !s.is_empty()) {
            node = node.children.get(segment)?;
        }
        Some(node)
    }

    pub fn total_vms(&self) -> usize {
        self.vms.len() + self.children.values().map(Self::total_vms).sum::<usize>()
    }

    /// Every folder path in the tree, depth first, excluding the root.
    pub fn all_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for child in self.children.values() {
            out.push(child.path.clone());
            out.extend(child.all_paths());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_handles_nesting_and_noise() {
        assert_eq!(split("Test"), ("".into(), "Test".into()));
        assert_eq!(split("TestOne/Test"), ("TestOne".into(), "Test".into()));
        assert_eq!(split("a/b/c"), ("a/b".into(), "c".into()));
        assert_eq!(split("/a//b/"), ("a".into(), "b".into()));
        assert_eq!(split(" a / b "), ("a".into(), "b".into()));
        assert_eq!(split("///"), ("".into(), "///".into()));
    }

    #[test]
    fn join_and_normalize_round_trip() {
        assert_eq!(join("", "vm"), "vm");
        assert_eq!(join("a/b", "vm"), "a/b/vm");
        assert_eq!(join(" a \\ b/ ", " vm "), "a/b/vm");
        assert_eq!(normalize("\\a\\\\b/"), "a/b");
        assert_eq!(split(&join("x/y", "z")), ("x/y".into(), "z".into()));
    }

    #[test]
    fn the_example_from_the_brief() {
        let names = ["TestOne/Test", "TestOne/TestTwo", "Standalone"];
        let tree = Folder::build(names, []);
        assert_eq!(tree.vms, vec![2]);
        let folder = tree.find("TestOne").expect("folder exists");
        assert_eq!(folder.vms, vec![0, 1]);
        assert_eq!(tree.total_vms(), 3);
    }

    #[test]
    fn nested_folders_and_empty_extras() {
        let names = ["Lab/Web/Front", "Lab/Db", "Lab/Web/Back"];
        let tree = Folder::build(names, ["Lab/Empty", "Other"]);
        assert_eq!(
            tree.all_paths(),
            vec!["Lab", "Lab/Empty", "Lab/Web", "Other"]
        );
        assert_eq!(tree.find("Lab").unwrap().vms, vec![1]);
        assert_eq!(tree.find("Lab").unwrap().total_vms(), 3);
        assert_eq!(tree.find("Lab/Web").unwrap().vms, vec![0, 2]);
        assert!(tree.find("Lab/Empty").unwrap().vms.is_empty());
        assert!(tree.find("Nope").is_none());
    }

    #[test]
    fn within_does_not_match_prefixes_of_other_names() {
        assert!(is_within("Lab/Web", "Lab"));
        assert!(is_within("Lab", "Lab"));
        assert!(is_within("anything", ""));
        assert!(!is_within("Laboratory", "Lab"));
        assert!(!is_within("Lab", "Lab/Web"));
    }

    #[test]
    fn rebase_moves_whole_subtrees() {
        assert_eq!(rebase("Lab/Web/Front", "Lab", "Prod"), Some("Prod/Web/Front".into()));
        assert_eq!(rebase("Lab/Db", "Lab", "Archive/Lab"), Some("Archive/Lab/Db".into()));
        assert_eq!(rebase("Lab/Web/Front", "Lab/Web", ""), Some("Front".into()));
        assert_eq!(rebase("Lab/Web/Front", "Lab", ""), Some("Web/Front".into()));
        assert_eq!(rebase("Laboratory/x", "Lab", "Prod"), None);
        assert_eq!(rebase("x", "", "Prod"), None);
    }

    #[test]
    fn parent_and_leaf_of_folders() {
        assert_eq!(parent("a/b/c"), "a/b");
        assert_eq!(parent("a"), "");
        assert_eq!(folder_leaf("a/b/c"), "c");
        assert_eq!(folder_leaf("a"), "a");
    }
}
