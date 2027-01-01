//! What the bookmarks bar shows, and the menus of its folders. Nothing is kept: a menu is made when it opens.

use crate::storage::{Bookmark, BookmarkFolder};

pub enum Entry<'a> {
    Folder(&'a BookmarkFolder),
    Page(&'a Bookmark),
}

/// What is right inside `folder`, or on the bar (`None`): folders first, each kind in the person's order.
/// The bar of another browser came as a folder: what is in it is on the bar, and not the folder.
pub fn entries<'a>(
    folders: &'a [BookmarkFolder],
    bookmarks: &'a [Bookmark],
    folder: Option<i64>,
) -> impl Iterator<Item = Entry<'a>> {
    let mut inside = vec![folder];
    if folder.is_none() {
        inside.extend(folders.iter().filter(|f| is_bar(f)).map(|f| Some(f.id)));
    }
    let of_bookmarks = inside.clone();
    let folders = folders.iter().filter(move |f| inside.contains(&f.parent_id) && !is_bar(f));
    let pages = bookmarks.iter().filter(move |b| of_bookmarks.contains(&b.folder_id));
    folders.map(Entry::Folder).chain(pages.map(Entry::Page))
}

pub fn is_bar(folder: &BookmarkFolder) -> bool {
    folder.is_toolbar && folder.parent_id.is_none()
}

/// Every folder with its depth, each one after the folder that it is in.
pub fn tree(folders: &[BookmarkFolder]) -> Vec<(usize, &BookmarkFolder)> {
    fn add<'a>(folders: &'a [BookmarkFolder], parent: Option<i64>, depth: usize, out: &mut Vec<(usize, &'a BookmarkFolder)>) {
        for f in folders.iter().filter(|f| f.parent_id == parent) {
            out.push((depth, f));
            add(folders, Some(f.id), depth + 1, out);
        }
    }
    let mut out = Vec::with_capacity(folders.len());
    add(folders, None, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: i64, name: &str, parent_id: Option<i64>, is_toolbar: bool) -> BookmarkFolder {
        BookmarkFolder { id, name: name.into(), parent_id, position: id, is_toolbar }
    }

    fn page(title: &str, folder_id: Option<i64>) -> Bookmark {
        Bookmark { url: format!("https://{title}.test/"), title: title.into(), added_at: 0, favicon: None, folder_id }
    }

    fn names(folders: &[BookmarkFolder], bookmarks: &[Bookmark], folder: Option<i64>) -> Vec<String> {
        entries(folders, bookmarks, folder)
            .map(|entry| match entry {
                Entry::Folder(f) => f.name.clone(),
                Entry::Page(b) => b.title.clone(),
            })
            .collect()
    }

    /// Asked for in issue #35: the bar left out the folders, and with them what they hold.
    #[test]
    fn every_bookmark_is_on_the_bar_or_in_a_folder_that_starts_there() {
        let folders = [
            folder(1, "Bookmarks bar", None, true),
            folder(2, "Work", None, false),
            folder(3, "News", Some(1), false),
            folder(4, "Rust", Some(2), false),
            folder(5, "Empty", None, false),
        ];
        let bookmarks = [page("a", Some(1)), page("b", Some(4)), page("c", None), page("d", Some(2)), page("e", Some(3))];
        assert_eq!(names(&folders, &bookmarks, None), ["Work", "News", "Empty", "a", "c"]);
        assert_eq!(names(&folders, &bookmarks, Some(2)), ["Rust", "d"]);
        assert_eq!(names(&folders, &bookmarks, Some(5)), [""; 0]);

        let mut seen = names(&folders, &bookmarks, None);
        for f in &folders[1..] {
            seen.extend(names(&folders, &bookmarks, Some(f.id)));
        }
        for b in &bookmarks {
            assert_eq!(seen.iter().filter(|name| **name == b.title).count(), 1, "{} is there once", b.title);
        }
        let tree: Vec<_> = tree(&folders).into_iter().map(|(depth, f)| (depth, f.name.as_str())).collect();
        assert_eq!(tree, [(0, "Bookmarks bar"), (1, "News"), (0, "Work"), (1, "Rust"), (0, "Empty")]);
    }
}
