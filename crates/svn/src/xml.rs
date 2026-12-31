use crate::{Entry, Error, ErrorKind, LogEntry, LogPath, Result, Status};
use quick_xml::{Reader, events::Event};
use serde::{Deserialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

fn bad_xml() -> Error {
    Error::new(ErrorKind::Svn, "Incomplete or invalid SVN XML response.")
}

pub(crate) fn parse<T: DeserializeOwned>(data: &[u8], expected: &[u8]) -> Result<T> {
    let mut r = Reader::from_reader(data);
    let mut depth = 0;
    let mut root = false;
    loop {
        match r.read_event().map_err(|_| bad_xml())? {
            Event::Start(e) | Event::Empty(e)
                if depth == 0 && (root || e.name().as_ref() != expected) =>
            {
                return Err(bad_xml());
            }
            Event::Start(_) => {
                root = true;
                depth += 1;
                if depth > 32 {
                    return Err(bad_xml());
                }
            }
            Event::Empty(_) => root = true,
            Event::End(_) => {
                depth -= 1;
                if depth < 0 {
                    return Err(bad_xml());
                }
            }
            Event::DocType(_) => return Err(bad_xml()),
            Event::Eof => break,
            _ => (),
        }
    }
    if !root || depth != 0 {
        return Err(bad_xml());
    }
    quick_xml::de::from_reader(data).map_err(|_| bad_xml())
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct Info {
    #[serde(rename = "@path")]
    pub path: PathBuf,
    #[serde(rename = "@kind")]
    pub kind: String,
    #[serde(rename = "@revision")]
    pub revision: String,
    pub url: String,
    pub relative_url: String,
    pub repository: Repository,
    pub wc_info: WcInfo,
    pub conflict: Vec<ConflictData>,
    pub tree_conflict: Option<TreeConflict>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Repository {
    pub root: String,
    pub uuid: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct WcInfo {
    pub wcroot_abspath: PathBuf,
    pub wc_format: Option<u32>,
    pub store_pristine: String,
    pub depth: String,
    pub schedule: String,
    pub copy_from_url: Option<String>,
    pub copy_from_rev: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
pub(crate) struct ConflictData {
    #[serde(rename = "@type")]
    pub kind: String,
    #[serde(rename = "@operation")]
    pub operation: String,
    pub prev_base_file: Option<PathBuf>,
    pub prev_wc_file: Option<PathBuf>,
    pub cur_base_file: Option<PathBuf>,
    pub prop_file: Option<PathBuf>,
    pub version: Vec<Version>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Version {
    #[serde(rename = "@side")]
    pub side: String,
    #[serde(rename = "@revision")]
    pub revision: String,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct TreeConflict {
    pub version: Vec<Version>,
    #[serde(rename = "@operation")]
    pub operation: String,
    #[serde(rename = "@reason")]
    pub reason: String,
    #[serde(rename = "@action")]
    pub action: String,
}
#[derive(Deserialize, Default)]
pub(crate) struct Infos {
    pub entry: Vec<Info>,
}

#[derive(Deserialize)]
struct StatusDoc {
    #[serde(default)]
    target: Vec<StatusGroup>,
    #[serde(default)]
    changelist: Vec<StatusGroup>,
}
#[derive(Deserialize)]
struct StatusGroup {
    #[serde(default)]
    entry: Vec<StatusEntry>,
}
#[derive(Deserialize)]
struct StatusEntry {
    #[serde(rename = "@path")]
    path: PathBuf,
    #[serde(rename = "wc-status")]
    wc: WcStatus,
}

#[derive(Deserialize)]
struct WcStatus {
    #[serde(rename = "@item")]
    item: String,
    #[serde(rename = "@revision", default)]
    revision: String,
    #[serde(rename = "@props")]
    props: String,
    #[serde(rename = "@tree-conflicted", default)]
    tree: bool,
    #[serde(rename = "@moved-from")]
    moved_from: Option<PathBuf>,
    #[serde(rename = "@moved-to")]
    moved_to: Option<PathBuf>,
    #[serde(rename = "@wc-locked", default)]
    wc_locked: bool,
    #[serde(rename = "@copied", default)]
    copied: bool,
    #[serde(rename = "@file-external", default)]
    external: bool,
    #[serde(rename = "@switched", default)]
    switched: bool,
    lock: Option<Lock>,
}
#[derive(Deserialize)]
struct Lock {}

pub(crate) fn entries(bytes: &[u8], root: &Path) -> Result<Vec<Entry>> {
    let doc: StatusDoc = parse(bytes, b"status")?;
    if doc.target.is_empty() {
        return Err(bad_xml());
    }
    let mut result = Vec::new();
    for StatusEntry { path, wc } in doc
        .target
        .into_iter()
        .chain(doc.changelist)
        .flat_map(|g| g.entry)
    {
        crate::process::relative(&path)?;
        let status = match wc.item.as_str() {
            "normal" => Status::Normal,
            "modified" => Status::Modified,
            "added" => Status::Added,
            "deleted" => Status::Deleted,
            "unversioned" => Status::Unversioned,
            "incomplete" => Status::Incomplete,
            "missing" => Status::Missing,
            "conflicted" => Status::Conflicted,
            "replaced" => Status::Replaced,
            "obstructed" => Status::Obstructed,
            "ignored" => Status::Ignored,
            "external" => Status::External,
            _ => Status::Unknown,
        };
        let metadata = root.join(&path).symlink_metadata().ok();
        let is_dir = metadata.as_ref().is_some_and(|m| m.is_dir());
        let boundary = wc.external
            || wc.switched
            || status == Status::External
            || metadata.is_some_and(|m| !m.is_dir() && !m.is_file())
            || is_dir && path != Path::new(".") && root.join(&path).join(".svn").exists()
            || !matches!(
                wc.props.as_str(),
                "none" | "normal" | "modified" | "conflicted"
            );
        result.push(Entry {
            stage: None,
            path,
            is_dir,
            status,
            revision: wc.revision.parse().ok(),
            props_modified: wc.props == "modified",
            props_conflicted: wc.props == "conflicted",
            tree_conflicted: wc.tree,
            moved_from: wc.moved_from,
            moved_to: wc.moved_to,
            copied: wc.copied,
            locked: wc.lock.is_some(),
            wc_locked: wc.wc_locked,
            switched: wc.switched,
            boundary,
        })
    }
    result.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    Ok(result)
}

#[derive(Deserialize)]
struct Log {
    #[serde(default)]
    logentry: Vec<Revision>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Revision {
    #[serde(rename = "@revision")]
    revision: u64,
    author: String,
    date: String,
    msg: String,
    paths: Paths,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Paths {
    path: Vec<Changed>,
}
#[derive(Deserialize)]
struct Changed {
    #[serde(rename = "@action")]
    action: String,
    #[serde(rename = "@kind", default)]
    kind: String,
    #[serde(rename = "@copyfrom-path")]
    copy_from: Option<String>,
    #[serde(rename = "@copyfrom-rev")]
    copy_revision: Option<u64>,
    #[serde(rename = "$text")]
    path: String,
}
pub(crate) fn logs(data: &[u8]) -> Result<Vec<LogEntry>> {
    let log: Log = parse(data, b"log")?;
    Ok(log
        .logentry
        .into_iter()
        .map(|r| LogEntry {
            revision: r.revision,
            author: r.author,
            date: r.date,
            message: r.msg,
            paths: r
                .paths
                .path
                .into_iter()
                .map(|p| LogPath {
                    path: p.path,
                    action: p.action,
                    copy_from: p.copy_from,
                    copy_revision: p.copy_revision,
                    is_dir: p.kind == "dir",
                })
                .collect(),
        })
        .collect())
}

#[derive(Deserialize, Default)]
struct Properties {
    #[serde(default)]
    target: Vec<PropertyTarget>,
}
#[derive(Deserialize, Default)]
struct PropertyTarget {
    #[serde(default)]
    property: Vec<Property>,
}
#[derive(Deserialize, Default)]
struct Property {
    #[serde(rename = "@name")]
    name: String,
    #[serde(rename = "@encoding")]
    encoding: Option<String>,
    #[serde(rename = "$text", default)]
    value: String,
}
pub(crate) fn properties(data: &[u8]) -> Result<std::collections::BTreeMap<String, String>> {
    let doc: Properties = parse(data, b"properties")?;
    let mut values = std::collections::BTreeMap::new();
    for prop in doc.target.into_iter().flat_map(|t| t.property) {
        if prop.encoding.is_some()
            || prop.value.len() > 32 * 1024
            || prop.name.chars().any(char::is_control)
        {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "A property is not a small UTF-8 value.",
            ));
        }
        if values.insert(prop.name, prop.value).is_some() {
            return Err(bad_xml());
        }
    }
    Ok(values)
}

#[derive(Deserialize)]
struct Lists {
    list: Listing,
}
#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    entry: Vec<Child>,
}
#[derive(Deserialize)]
struct Child {
    #[serde(rename = "@kind")]
    kind: String,
    name: PathBuf,
}
pub(crate) fn descendants(bytes: &[u8]) -> Result<std::collections::BTreeSet<(PathBuf, bool)>> {
    let lists: Lists = parse(bytes, b"lists")?;
    lists
        .list
        .entry
        .into_iter()
        .map(|node| {
            crate::process::relative(&node.name)?;
            if node.kind != "file" && node.kind != "dir" {
                return Err(bad_xml());
            }
            Ok((node.name, node.kind == "dir"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_truncation_and_external_entities() {
        for bytes in [
            "<log><logentry revision=\"1\"></logentry>",
            "<!DOCTYPE root SYSTEM \"file:///tmp/test\"><log/>",
            "<status/>",
            "<log/><log/>",
        ] {
            assert!(logs(bytes.as_bytes()).is_err());
        }
        assert!(logs(b"<log/>").unwrap().is_empty());
    }
}
