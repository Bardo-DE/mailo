//! A settings file's text, as pure functions: what it reads as, and what a save writes over it.
//!
//! Reading takes each key on its own. A value its setting does not take costs that one key and is
//! named; a key nothing reads is named too, and a save leaves it where it is. A save lays the
//! settings over the text already there, so comments, order and spacing stay the person's.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeSet;
use toml::Table as Keys;
use toml_edit::{DocumentMut, Item, Table, Value};

/// What a text held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found<D> {
    /// Every key that could be read, over the type's defaults.
    pub value: D,
    /// The keys the type does not read, dotted. The path stops at the first table the type has no
    /// key for, so a whole unknown table is one entry.
    pub unknown: BTreeSet<String>,
    /// The keys whose value the setting does not take: the default stands in for each.
    pub invalid: Vec<Invalid>,
}

/// A key whose value its setting does not take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    /// Dotted: `reading.brand_logos`.
    pub key: String,
    pub reason: String,
}

impl<D: Default> Default for Found<D> {
    fn default() -> Self {
        Found {
            value: D::default(),
            unknown: BTreeSet::new(),
            invalid: Vec::new(),
        }
    }
}

/// `text` as a `D`, key by key.
///
/// The keys the text sets are laid over the defaults one at a time, and each stays only if a `D`
/// still reads with it.
///
/// # Errors
/// Why the text is not TOML at all, so that nothing in it could be read.
pub fn read<D>(text: &str) -> Result<Found<D>, String>
where
    D: Serialize + DeserializeOwned + Default,
{
    let given: Keys = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let mut found = Found::<D>::default();
    let mut tree = Keys::try_from(&found.value).map_err(|e| e.to_string())?;
    for (path, value) in leaves(&given, &[]) {
        let mut candidate = tree.clone();
        set(&mut candidate, &path, value);
        let read = candidate.clone().try_into::<D>();
        let value = match read {
            Ok(value) => value,
            Err(why) => {
                found.invalid.push(Invalid {
                    key: path.join("."),
                    reason: why.message().to_owned(),
                });
                continue;
            }
        };
        let kept = Keys::try_from(&value).map_err(|e| e.to_string())?;
        match unread(&kept, &path) {
            Some(key) => {
                found.unknown.insert(key);
            }
            None => {
                tree = candidate;
                found.value = value;
            }
        }
    }
    Ok(found)
}

/// Every value in `table` that is not a table with keys in it, with its path.
fn leaves(table: &Keys, under: &[String]) -> Vec<(Vec<String>, toml::Value)> {
    table
        .iter()
        .flat_map(|(key, value)| {
            let path = [under, std::slice::from_ref(key)].concat();
            match value {
                toml::Value::Table(inner) if !inner.is_empty() => leaves(inner, &path),
                other => vec![(path, other.clone())],
            }
        })
        .collect()
}

/// Put `value` at `path`, a table taking the place of anything else on the way.
fn set(table: &mut Keys, path: &[String], value: toml::Value) {
    match path {
        [] => {}
        [last] => {
            table.insert(last.clone(), value);
        }
        [first, rest @ ..] => {
            let inner = table
                .entry(first.clone())
                .or_insert_with(|| toml::Value::Table(Keys::new()));
            if !inner.is_table() {
                *inner = toml::Value::Table(Keys::new());
            }
            if let Some(inner) = inner.as_table_mut() {
                set(inner, rest, value);
            }
        }
    }
}

/// The shortest part of `path` that `kept` has no key for, dotted; `None` when it has them all.
fn unread(kept: &Keys, path: &[String]) -> Option<String> {
    let mut table = Some(kept);
    for (at, key) in path.iter().enumerate() {
        match table.and_then(|table| table.get(key)) {
            Some(value) => table = value.as_table(),
            None => return Some(path[..=at].join(".")),
        }
    }
    None
}

/// `value` laid over `text`, the file already there.
///
/// A value that means the same is left as it was typed, a changed one keeps its spacing and
/// trailing comment, a new one is added, and a key the type owns and no longer writes is taken
/// out. The keys nothing reads stay.
///
/// # Errors
/// Why `text` is not a settings file, or `value` cannot be written as one.
pub fn laid_over<D>(text: &str, value: &D) -> Result<String, String>
where
    D: Serialize + DeserializeOwned + Default,
{
    let unknown = read::<D>(text)?.unknown;
    let mut document: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    let fresh: DocumentMut = toml::to_string(value)
        .map_err(|e| e.to_string())?
        .parse()
        .map_err(|e: toml_edit::TomlError| e.to_string())?;
    lay(document.as_table_mut(), fresh.as_table(), &unknown, "");
    Ok(document.to_string())
}

fn dotted(under: &str, key: &str) -> String {
    match under {
        "" => key.to_owned(),
        under => format!("{under}.{key}"),
    }
}

/// `fresh`'s keys laid over `table`, which is at `under`.
fn lay(table: &mut Table, fresh: &Table, unknown: &BTreeSet<String>, under: &str) {
    take_out_absent(table, fresh, unknown, under);
    for (key, item) in fresh {
        let Some(old) = table.get_mut(key) else {
            table.insert(key, unplaced(item.clone()));
            continue;
        };
        let opened = old.is_inline_table() && item.is_table();
        settle(old, item, unknown, &dotted(under, key));
        // `window = { .. }` keeps the space before its `=`; a `[window]` header must not.
        if opened && let Some(mut header) = table.key_mut(key) {
            header.leaf_decor_mut().clear();
        }
    }
}

/// Take out of `table` every key `fresh` does not write, but for the ones nothing reads.
fn take_out_absent(table: &mut Table, fresh: &Table, unknown: &BTreeSet<String>, under: &str) {
    let absent: Vec<String> = table
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| !fresh.contains_key(key) && !unknown.contains(&dotted(under, key)))
        .collect();
    for key in absent {
        let emptied = match table.get_mut(&key).and_then(Item::as_table_mut) {
            Some(inner) => {
                take_out_absent(inner, &Table::new(), unknown, &dotted(under, &key));
                inner.is_empty()
            }
            None => true,
        };
        if emptied {
            table.remove(&key);
        }
    }
}

/// Make `old` say what `new` says, changing as little of the text as it can.
fn settle(old: &mut Item, new: &Item, unknown: &BTreeSet<String>, under: &str) {
    if let Some(fresh) = new.as_table() {
        if old.is_inline_table()
            && let Ok(table) = old.clone().into_table()
        {
            *old = Item::Table(table);
        }
        if let Some(table) = old.as_table_mut() {
            lay(table, fresh, unknown, under);
            return;
        }
    }
    if same(old, new) {
        return;
    }
    let mut item = unplaced(new.clone());
    if let (Some(was), Some(is)) = (old.as_value(), item.as_value_mut()) {
        *is.decor_mut() = was.decor().clone();
    }
    *old = item;
}

/// Whether two items hold the same value, whatever their spacing and comments.
fn same(old: &Item, new: &Item) -> bool {
    match (old.as_value(), new.as_value()) {
        (Some(old), Some(new)) => meaning(old).is_some_and(|old| Some(old) == meaning(new)),
        (None, None) => old.to_string() == new.to_string(),
        _ => false,
    }
}

/// `value` without its spacing and comments.
fn meaning(value: &Value) -> Option<toml::Value> {
    let mut bare = value.clone();
    bare.decor_mut().clear();
    // What does not read back is not the same as anything, and is written afresh.
    bare.to_string().parse().ok()
}

/// `item` with its tables' places cleared, so one new to the file goes after the last.
fn unplaced(mut item: Item) -> Item {
    match &mut item {
        Item::Table(table) => clear_places(table),
        Item::ArrayOfTables(tables) => tables.iter_mut().for_each(clear_places),
        _ => {}
    }
    item
}

fn clear_places(table: &mut Table) {
    table.set_position(None);
    for (_, child) in table.iter_mut() {
        *child = unplaced(std::mem::take(child));
    }
}

#[cfg(test)]
mod tests {
    use super::{Invalid, laid_over, read};
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
    #[serde(default)]
    struct Doc {
        list: List,
        name: Option<String>,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct List {
        lines: u8,
        dense: bool,
        sorts: BTreeMap<String, String>,
    }

    impl Default for List {
        fn default() -> Self {
            List {
                lines: 2,
                dense: false,
                sorts: BTreeMap::new(),
            }
        }
    }

    #[test]
    fn a_bad_value_costs_its_own_key_and_is_named() {
        let found = read::<Doc>("[list]\nlines = \"many\"\ndense = true\n").unwrap();
        assert_eq!(found.value.list.lines, 2, "the setting's own default");
        assert!(found.value.list.dense);
        let [Invalid { key, reason }] = found.invalid.as_slice() else {
            panic!("{:?}", found.invalid);
        };
        assert_eq!(key, "list.lines");
        assert!(!reason.is_empty());
    }

    #[test]
    fn a_table_in_a_values_place_and_a_value_in_a_tables_are_bad_values() {
        for (text, key) in [
            ("[list.lines]\nmany = 1\n", "list.lines.many"),
            ("list = 3\n", "list"),
        ] {
            let found = read::<Doc>(text).unwrap();
            assert_eq!(found.value, Doc::default(), "{text}");
            assert_eq!(found.invalid[0].key, key, "{text}");
        }
    }

    #[test]
    fn a_key_nothing_reads_is_named_once_by_the_table_it_starts_in() {
        let found =
            read::<Doc>("later = 1\n[list]\nnew = 1\n[ahead]\na = 1\nb = { c = 2 }\n").unwrap();
        let unknown: Vec<&str> = found.unknown.iter().map(String::as_str).collect();
        assert_eq!(unknown, ["ahead", "later", "list.new"]);
        assert_eq!(found.value, Doc::default());
    }

    #[test]
    fn text_that_is_not_toml_is_an_error_and_not_the_defaults() {
        assert!(read::<Doc>("[list\nlines = 1").is_err());
        assert!(laid_over("[list\nlines = 1", &Doc::default()).is_err());
    }

    #[test]
    fn a_save_changes_what_changed_and_leaves_the_rest_as_it_was_typed() {
        let text = "# mine\n[list]\nlines   = 3 # not two\ndense = false\nnew = 'kept'\n\n[ahead]\na = 1\n";
        let mut value = read::<Doc>(text).unwrap().value;
        value.list.dense = true;
        assert_eq!(
            laid_over(text, &value).unwrap(),
            text.replace("dense = false", "dense = true")
                .replace("new = 'kept'\n", "new = 'kept'\n\n[list.sorts]\n"),
        );
        value.list.lines = 4;
        assert!(
            laid_over(text, &value)
                .unwrap()
                .contains("lines   = 4 # not two\n")
        );
    }

    #[test]
    fn a_key_no_longer_set_is_taken_out_and_one_nothing_reads_is_not() {
        let text = "name = \"ada\"\nlater = 1\n[list.sorts]\ninbox = \"size\"\nsent = \"date\"\n";
        let mut value = read::<Doc>(text).unwrap().value;
        value.name = None;
        value.list.sorts.remove("inbox");
        let after = laid_over(text, &value).unwrap();
        assert!(
            !after.contains("name") && !after.contains("inbox"),
            "{after}"
        );
        assert!(
            after.contains("later = 1") && after.contains("sent"),
            "{after}"
        );
        assert_eq!(read::<Doc>(&after).unwrap().value, value);
    }

    #[test]
    fn an_inline_table_is_opened_when_a_key_inside_it_changes() {
        let mut value = Doc::default();
        value.list.lines = 5;
        let after = laid_over("list = { lines = 3, new = 1 }\n", &value).unwrap();
        assert!(after.contains("new = 1"), "{after}");
        assert_eq!(read::<Doc>(&after).unwrap().value, value, "{after}");
    }
}
