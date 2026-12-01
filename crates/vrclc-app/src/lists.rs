//! The picture lists (Search, Favorites, Avatars, Groups): one model per list, what each
//! row opens, and which rows wait for which picture.

use std::collections::HashMap;
use std::rc::Rc;

use slint::{Model, ModelRc, VecModel};
use vrclc_core::images::PictureRequest;

use crate::RichRow;

/// Picture sizes: round icons for people and groups, wide thumbnails, big pictures.
pub const ICON_PX: u32 = 96;
pub const THUMB_PX: u32 = 256;
pub const PICTURE_PX: u32 = 640;

pub fn picture_key(url: &str, size: u32) -> String {
    format!("{size}:{url}")
}

/// What a row stands for.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A header or nothing to open.
    None,
    Person { id: String, name: String },
    World(String),
    Avatar(String),
    /// One of your groups, by its place in the groups list.
    Group(usize),
}

pub struct Item {
    pub row: RichRow,
    pub target: Target,
    /// The row's picture (`round` rows get an icon, others a thumbnail).
    pub picture_url: String,
}

impl Item {
    pub fn header(key: &str, title: &str, count: usize, collapsed: bool) -> Item {
        Item {
            row: RichRow { header: true, key: key.into(), title: title.into(), count: count.to_string().into(), collapsed, ..Default::default() },
            target: Target::None,
            picture_url: String::new(),
        }
    }
}

#[derive(Default)]
struct List {
    model: Rc<VecModel<RichRow>>,
    targets: Vec<Target>,
    /// Picture key to the rows showing it.
    waiting: HashMap<String, Vec<usize>>,
}

#[derive(Default)]
pub struct Lists {
    lists: HashMap<&'static str, List>,
}

impl Lists {
    /// Replaces a list's rows. Returns its model and the pictures it still needs.
    pub fn set(&mut self, name: &'static str, items: Vec<Item>, pictures: &HashMap<String, slint::Image>) -> (ModelRc<RichRow>, Vec<PictureRequest>) {
        let list = self.lists.entry(name).or_default();
        list.waiting.clear();
        list.targets.clear();
        let mut rows = Vec::with_capacity(items.len());
        let mut wanted = Vec::new();
        for (i, mut item) in items.into_iter().enumerate() {
            if !item.picture_url.is_empty() {
                let size = if item.row.round { ICON_PX } else { THUMB_PX };
                let key = picture_key(&item.picture_url, size);
                match pictures.get(&key) {
                    Some(img) => {
                        item.row.picture = img.clone();
                        item.row.has_picture = true;
                    }
                    None => {
                        if !list.waiting.contains_key(&key) {
                            wanted.push(PictureRequest { url: item.picture_url.clone(), size });
                        }
                        list.waiting.entry(key).or_default().push(i);
                    }
                }
            }
            rows.push(item.row);
            list.targets.push(item.target);
        }
        list.model.set_vec(rows);
        (ModelRc::from(list.model.clone()), wanted)
    }

    pub fn target(&self, name: &str, row: usize) -> Option<Target> {
        self.lists.get(name)?.targets.get(row).cloned()
    }

    /// Puts an arrived picture on every row waiting for it.
    pub fn picture_arrived(&mut self, key: &str, image: &slint::Image) {
        for list in self.lists.values_mut() {
            for i in list.waiting.remove(key).unwrap_or_default() {
                if let Some(mut row) = list.model.row_data(i) {
                    row.picture = image.clone();
                    row.has_picture = true;
                    list.model.set_row_data(i, row);
                }
            }
        }
    }
}

/// The first letter of a name, for a picture that hasn't arrived.
pub fn initial(name: &str) -> slint::SharedString {
    name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into()
}
