use std::collections::BTreeMap;

use lopdf::{Document, Object, ObjectId, dictionary};
use serde::{Deserialize, Serialize};

use crate::{Error, Result, load_document, save_document, validate_input_size};

const MAX_BOOKMARKS: usize = 1024;
const MAX_DEPTH: u8 = 8;
const MAX_TITLE_CHARS: usize = 512;

/// A local page destination in a preorder outline. Depth zero is top-level.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct BookmarkEntry {
    pub title: String,
    pub page: u32,
    #[serde(default)]
    pub depth: u8,
}

/// Replace the PDF outline with Unicode bookmarks pointing at local pages.
/// An empty list removes the existing outline.
///
/// # Errors
///
/// Returns an error for invalid titles, hierarchy or page destinations,
/// malformed/encrypted PDF, oversized input or serialization failure.
pub fn set_bookmarks(document: &[u8], entries: &[BookmarkEntry]) -> Result<Vec<u8>> {
    validate_input_size([document])?;
    let mut output = load_document(document, 0)?;
    let pages = output.get_pages();
    validate_entries(entries, &pages)?;
    if entries.is_empty() {
        let catalog = output
            .catalog_mut()
            .map_err(|error| invalid(error.to_string()))?;
        catalog.remove(b"Outlines");
        if catalog.get(b"PageMode").and_then(Object::as_name).ok() == Some(b"UseOutlines") {
            catalog.remove(b"PageMode");
        }
    } else {
        let root = build_outline(&mut output, entries, &pages)?;
        let catalog = output
            .catalog_mut()
            .map_err(|error| invalid(error.to_string()))?;
        catalog.set("Outlines", root);
        catalog.set("PageMode", "UseOutlines");
    }
    output.prune_objects();
    save_document(&mut output)
}

fn validate_entries(entries: &[BookmarkEntry], pages: &BTreeMap<u32, ObjectId>) -> Result<()> {
    if entries.len() > MAX_BOOKMARKS {
        return Err(invalid(format!(
            "at most {MAX_BOOKMARKS} bookmarks are supported"
        )));
    }
    let mut previous_depth = 0;
    for (index, entry) in entries.iter().enumerate() {
        if entry.title.trim().is_empty()
            || entry.title.chars().count() > MAX_TITLE_CHARS
            || entry.title.contains('\0')
        {
            return Err(invalid(format!(
                "bookmark {} has an invalid title",
                index + 1
            )));
        }
        if !pages.contains_key(&entry.page) {
            return Err(invalid(format!(
                "bookmark {} points to a missing page",
                index + 1
            )));
        }
        if entry.depth > MAX_DEPTH
            || (index == 0 && entry.depth != 0)
            || entry.depth > previous_depth + 1
        {
            return Err(invalid(format!(
                "bookmark {} has an invalid hierarchy depth",
                index + 1
            )));
        }
        previous_depth = entry.depth;
    }
    Ok(())
}

fn build_outline(
    output: &mut Document,
    entries: &[BookmarkEntry],
    pages: &BTreeMap<u32, ObjectId>,
) -> Result<ObjectId> {
    let root = output.new_object_id();
    let ids = (0..entries.len())
        .map(|_| output.new_object_id())
        .collect::<Vec<_>>();
    let mut path = vec![root];
    let mut siblings = BTreeMap::<ObjectId, Vec<usize>>::new();
    let mut parents = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        path.truncate(usize::from(entry.depth) + 1);
        let parent = path[usize::from(entry.depth)];
        parents.push(parent);
        siblings.entry(parent).or_default().push(index);
        path.push(ids[index]);
    }
    let mut descendants = BTreeMap::<ObjectId, i64>::new();
    for index in (0..entries.len()).rev() {
        let count = descendants.get(&ids[index]).copied().unwrap_or_default() + 1;
        *descendants.entry(parents[index]).or_default() += count;
    }
    for (parent, children) in &siblings {
        for (position, &index) in children.iter().enumerate() {
            let entry = &entries[index];
            let id = ids[index];
            let page_id = pages
                .get(&entry.page)
                .ok_or_else(|| invalid("missing page"))?;
            // A direct destination array avoids external actions and named
            // destination collisions.
            let mut item = dictionary! {
                "Title" => lopdf::text_string(entry.title.trim()),
                "Parent" => *parent,
                "Dest" => vec![Object::Reference(*page_id), Object::Name(b"Fit".to_vec())],
            };
            if position > 0 {
                item.set("Prev", ids[children[position - 1]]);
            }
            if let Some(&next) = children.get(position + 1) {
                item.set("Next", ids[next]);
            }
            if let Some(nested) = siblings.get(&id) {
                item.set("First", ids[nested[0]]);
                item.set("Last", ids[nested[nested.len() - 1]]);
                item.set("Count", descendants[&id]);
            }
            output.objects.insert(id, Object::Dictionary(item));
        }
    }
    let top = &siblings[&root];
    output.objects.insert(
        root,
        Object::Dictionary(dictionary! {
            "Type" => "Outlines",
            "First" => ids[top[0]],
            "Last" => ids[top[top.len() - 1]],
            "Count" => descendants[&root],
        }),
    );
    Ok(root)
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidBookmark {
        reason: reason.into(),
    }
}
