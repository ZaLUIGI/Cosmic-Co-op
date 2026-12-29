//! GameBanana, where the game's mods are shared: its list of them, a mod's page (its pictures,
//! words, files and credits), its pictures, and downloading a file. Through GameBanana's public
//! API (`apiv11`, no key), after twoxy's `tools/mod/gamebanana.py` (github.com/adriadam10/twoxy,
//! GPL-3.0).
//!
//! What is trusted: only files GameBanana's own scan calls `clean`, only from GameBanana's
//! hosts (also after a redirect), and only when their MD5 is the one GameBanana gives. The
//! reading of the answers is apart from the network ([`parse_list`], [`parse_profile`]) and
//! tested without it; it takes what it finds and leaves out what it does not (GameBanana
//! leaves keys out that have nothing in them, and some numbers come as text).

use crate::mod_install::Format;
use md5::{Digest, Md5};
use serde_json::Value;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use ureq::ResponseExt;

/// Super Mario Galaxy 2 on GameBanana.
pub const GAME: u64 = 6867;
const API: &str = "https://gamebanana.com/apiv11";
const USER_AGENT: &str = "Cosmic Co-op launcher (+https://github.com/ZaLUIGI/Cosmic-Co-op)";
pub const PER_PAGE: u32 = 20;
/// The fewest letters GameBanana's search answers to.
pub const SEARCH_LEAST: usize = 3;
/// The longest search sent.
pub const SEARCH_MOST: usize = 64;
/// The largest mod downloaded: GameBanana's own limit for a file is lower.
const MAX_DOWNLOAD: u64 = 2 << 30;
/// The largest picture fetched: GameBanana's are a few hundred kB.
const MAX_PICTURE: u64 = 8 << 20;
/// The most of a mod's text kept.
const MAX_TEXT: usize = 8000;

/// One mod in GameBanana's list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listed {
    pub id: u64,
    pub name: String,
    pub author: String,
    pub category: String,
    pub version: String,
    pub likes: u64,
    pub views: u64,
    /// When it was put up, and when an update of it was last (seconds since 1970).
    pub added: u64,
    pub updated: Option<u64>,
    /// A small picture of it, on GameBanana's image host.
    pub thumbnail: Option<String>,
}

/// A picture of a mod: a small copy for a strip of them, a large one to look at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub small: String,
    pub large: String,
    pub caption: String,
}

/// One downloadable file of a mod.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub md5: String,
    /// GameBanana's own scan of the file: only `clean` ones are taken.
    pub scan: String,
    pub url: String,
    pub added: u64,
    pub downloads: u64,
    /// What the mod's author says it is ("Full Build", "Demo"), if anything.
    pub description: String,
    /// False for a placeholder whose real download is elsewhere.
    pub has_contents: bool,
    pub archived: bool,
}

impl File {
    /// Why this file cannot be installed from here, if it cannot.
    pub fn refusal(&self) -> Option<String> {
        if !self.has_contents {
            Some("it holds nothing: the mod's page says where it is".into())
        } else if self.archived {
            Some("GameBanana keeps it archived".into())
        } else if self.scan != "clean" {
            Some(format!("GameBanana's scan of it says \"{}\", not clean", self.scan))
        } else if self.md5.is_empty() {
            Some("GameBanana gives no MD5 to check it by".into())
        } else if Format::named(&self.name).is_none() {
            Some("it is not a zip, 7z or rar archive".into())
        } else {
            None
        }
    }
}

/// The file of `files` to install when none is chosen: the first (GameBanana gives the newest
/// first) that can be.
pub fn recommended(files: &[File]) -> Option<&File> {
    files.iter().find(|f| f.refusal().is_none())
}

/// A mod's page on GameBanana.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub id: u64,
    pub name: String,
    pub author: String,
    pub category: String,
    pub version: String,
    /// Its one-line summary, if it has one that says something.
    pub description: String,
    /// Its text, as plain text: paragraphs apart by an empty line, list items by "· ".
    pub text: String,
    pub downloads: u64,
    pub likes: u64,
    pub views: u64,
    pub added: u64,
    pub updated: Option<u64>,
    pub pictures: Vec<Picture>,
    pub files: Vec<File>,
    /// The sites it can also be had from (mega.nz, mediafire.com...): not downloaded from here.
    pub elsewhere: Vec<String>,
    /// Its credits: each group's name and the names in it.
    pub credits: Vec<(String, Vec<String>)>,
}

impl Details {
    /// Its entry in the list, from its page.
    pub fn listed(&self) -> Listed {
        Listed {
            id: self.id,
            name: self.name.clone(),
            author: self.author.clone(),
            category: self.category.clone(),
            version: self.version.clone(),
            likes: self.likes,
            views: self.views,
            added: self.added,
            updated: self.updated,
            thumbnail: self.pictures.first().map(|p| p.small.clone()),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Reading the answers
// ---------------------------------------------------------------------------------------------

fn text_of(v: &Value, key: &str) -> String {
    match &v[key] {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn number_of(v: &Value, key: &str) -> Option<u64> {
    match &v[key] {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn list_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// A picture's copies, from an entry of `_aPreviewMedia._aImages`; None without a file.
fn picture_of(image: &Value) -> Option<Picture> {
    let base = text_of(image, "_sBaseUrl");
    let file = text_of(image, "_sFile");
    if base.is_empty() || file.is_empty() {
        return None;
    }
    // The sizes GameBanana made of it, where it made them (the first picture has them all,
    // the others often only the 100 wide one): the original where none is.
    let first = |keys: &[&str]| keys.iter().map(|k| text_of(image, k)).find(|f| !f.is_empty()).unwrap_or_else(|| file.clone());
    let url = |f: String| format!("{}/{}", base.trim_end_matches('/'), f);
    Some(Picture {
        small: url(first(&["_sFile220", "_sFile530", "_sFile100"])),
        large: url(first(&["_sFile800", "_sFile530"])),
        caption: text_of(image, "_sCaption"),
    })
}

fn pictures_of(record: &Value) -> Vec<Picture> {
    list_of(&record["_aPreviewMedia"], "_aImages").iter().filter_map(picture_of).collect()
}

fn listed_of(r: &Value) -> Listed {
    Listed {
        id: number_of(r, "_idRow").unwrap_or(0),
        name: text_of(r, "_sName"),
        author: text_of(&r["_aSubmitter"], "_sName"),
        category: text_of(&r["_aRootCategory"], "_sName"),
        version: text_of(r, "_sVersion"),
        likes: number_of(r, "_nLikeCount").unwrap_or(0),
        views: number_of(r, "_nViewCount").unwrap_or(0),
        added: number_of(r, "_tsDateAdded").unwrap_or(0),
        updated: number_of(r, "_tsDateUpdated"),
        thumbnail: pictures_of(r).into_iter().next().map(|p| p.small),
    }
}

/// A page of the list, and how many mods there are in all.
/// A page of a list of GameBanana's: the game's mods, or what a search found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub listed: Vec<Listed>,
    /// How many the list has in all.
    pub total: u64,
    /// Whether this was the list's last page.
    pub complete: bool,
}

/// A page of a list (`Mod/Index`, or a search's `Util/Search/Results`): the game's mods on it.
pub fn parse_list(json: &str) -> Result<Page, String> {
    let page: Value = serde_json::from_str(json).map_err(|e| format!("GameBanana's list could not be read: {e}"))?;
    if let Some(error) = page["_sErrorCode"].as_str() {
        return Err(format!("GameBanana's list could not be had ({error})"));
    }
    let listed: Vec<Listed> = list_of(&page, "_aRecords")
        .iter()
        .filter(|r| r["_sModelName"].as_str().is_none_or(|m| m == "Mod"))
        // A search may find another game's (its own game is asked for, but it says each one's).
        .filter(|r| number_of(&r["_aGame"], "_idRow").is_none_or(|game| game == GAME))
        .map(listed_of)
        .filter(|l| l.id != 0)
        .collect();
    let complete = page["_aMetadata"]["_bIsComplete"].as_bool().unwrap_or(listed.is_empty());
    Ok(Page { listed, total: number_of(&page["_aMetadata"], "_nRecordCount").unwrap_or(0), complete })
}

/// `text` as it goes in a URL's query.
fn url_encoded(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Summaries that say nothing of the mod: left out.
fn says_something(description: &str) -> bool {
    let plain: String = description.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    !plain.is_empty() && plain != "amodforsupermariogalaxy2" && plain != "asupermariogalaxy2mod"
}

/// The host of `url`: `mega.nz` of `https://mega.nz/file/...`.
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()?;
    let host = host.strip_prefix("www.").unwrap_or(host).to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// A mod's page, from its profile; an error for a mod of another game.
pub fn parse_profile(json: &str) -> Result<Details, String> {
    let p: Value = serde_json::from_str(json).map_err(|e| format!("GameBanana's page of the mod could not be read: {e}"))?;
    if let Some(error) = p["_sErrorCode"].as_str() {
        return Err(format!("GameBanana's page of the mod could not be had ({error})"));
    }
    if number_of(&p["_aGame"], "_idRow") != Some(GAME) {
        return Err("this is not a Super Mario Galaxy 2 mod".into());
    }
    let files = list_of(&p, "_aFiles")
        .iter()
        .map(|f| File {
            id: number_of(f, "_idRow").unwrap_or(0),
            name: text_of(f, "_sFile"),
            size: number_of(f, "_nFilesize").unwrap_or(0),
            md5: text_of(f, "_sMd5Checksum").to_ascii_lowercase(),
            scan: text_of(f, "_sAvResult"),
            url: text_of(f, "_sDownloadUrl"),
            added: number_of(f, "_tsDateAdded").unwrap_or(0),
            downloads: number_of(f, "_nDownloadCount").unwrap_or(0),
            description: text_of(f, "_sDescription"),
            has_contents: f["_bHasContents"].as_bool().unwrap_or(true),
            archived: f["_bIsArchived"].as_bool().unwrap_or(false),
        })
        .filter(|f| f.id != 0)
        .collect();
    let mut elsewhere: Vec<String> = list_of(&p, "_aAlternateFileSources").iter().filter_map(|s| host_of(&text_of(s, "url"))).collect();
    elsewhere.dedup();
    let credits = list_of(&p, "_aCredits")
        .iter()
        .map(|group| {
            let names = list_of(group, "_aAuthors").iter().map(|a| text_of(a, "_sName")).filter(|n| !n.is_empty()).collect::<Vec<_>>();
            (text_of(group, "_sGroupName"), names)
        })
        .filter(|(_, names)| !names.is_empty())
        .collect();
    let description = text_of(&p, "_sDescription");
    // The category it is filed under, as the list says it (its root), else its own.
    let category = [text_of(&p["_aRootCategory"], "_sName"), text_of(&p["_aSuperCategory"], "_sName"), text_of(&p["_aCategory"], "_sName")]
        .into_iter()
        .find(|c| !c.is_empty())
        .unwrap_or_default();
    Ok(Details {
        id: number_of(&p, "_idRow").unwrap_or(0),
        name: text_of(&p, "_sName"),
        author: text_of(&p["_aSubmitter"], "_sName"),
        category,
        version: text_of(&p, "_sVersion"),
        description: if says_something(&description) { plain_text(&description) } else { String::new() },
        text: plain_text(p["_sText"].as_str().unwrap_or("")),
        downloads: number_of(&p, "_nDownloadCount").unwrap_or(0),
        likes: number_of(&p, "_nLikeCount").unwrap_or(0),
        views: number_of(&p, "_nViewCount").unwrap_or(0),
        added: number_of(&p, "_tsDateAdded").unwrap_or(0),
        updated: number_of(&p, "_tsDateUpdated"),
        pictures: pictures_of(&p),
        files,
        elsewhere,
        credits,
    })
}

/// `&amp;`, `&#39;`, `&#x2019;` and the like as the characters they stand for.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map(|i| i + 1);
        let named = end.filter(|&e| rest[e..].starts_with(';')).map(|e| &rest[1..e]);
        let decoded = named.and_then(|name| match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ndash" => Some('-'),
            "mdash" => Some('-'),
            "lsquo" | "rsquo" => Some('\''),
            "ldquo" | "rdquo" => Some('"'),
            _ => {
                let number = name.strip_prefix('#')?;
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                // A control character, or one that turns the text's direction, is a space.
                char::from_u32(code).map(|c| if c == '\u{a0}' || c.is_control() || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}') { ' ' } else { c })
            }
        });
        match (decoded, named) {
            (Some(c), Some(name)) => {
                out.push(c);
                rest = &rest[name.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text of a mod's page (GameBanana's HTML: `<br>`, `<b>`, lists, links, headings, pictures
/// and videos) as plain text: a line for each line, an empty line between paragraphs, "· "
/// before each list item; pictures, videos and scripts left out, links as their words.
pub fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    // Inside an element whose content is not text.
    let mut skipping: Option<String> = None;
    while !rest.is_empty() {
        let Some(open) = rest.find('<') else {
            if skipping.is_none() {
                out.push_str(rest);
            }
            break;
        };
        if skipping.is_none() {
            out.push_str(&rest[..open]);
        }
        rest = &rest[open..];
        let Some(close) = rest.find('>') else {
            // A lone "<": text.
            if skipping.is_none() {
                out.push_str(rest);
            }
            break;
        };
        let tag = &rest[1..close];
        rest = &rest[close + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if let Some(inside) = &skipping {
            if closing && *inside == name {
                skipping = None;
            }
            continue;
        }
        match name.as_str() {
            "script" | "style" | "iframe" | "object" | "video" | "audio" | "svg" if !closing && !tag.ends_with('/') => skipping = Some(name),
            "br" | "hr" | "tr" => out.push('\n'),
            "p" | "div" | "ul" | "ol" | "table" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => out.push_str("\n\n"),
            "li" if !closing => out.push_str("\n· "),
            "td" | "th" if closing => out.push(' '),
            _ => {}
        }
    }
    let text = decode_entities(&out).replace('\r', "");
    // Each line's spaces as one, empty lines at most one in a row, none at either end.
    let mut lines: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() && lines.last().is_none_or(String::is_empty) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let mut text = lines.join("\n");
    if text.chars().count() > MAX_TEXT {
        text = text.chars().take(MAX_TEXT).collect::<String>() + "...";
    }
    text
}

// ---------------------------------------------------------------------------------------------
// The network
// ---------------------------------------------------------------------------------------------

/// Whether `url` is on one of GameBanana's own hosts, over HTTPS.
fn on_gamebanana(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    // A name before the host is refused: `https://gamebanana.com:x@elsewhere/` is elsewhere.
    if authority.contains('@') {
        return false;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return false,
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    let plain = host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    plain && (host == "gamebanana.com" || host.ends_with(".gamebanana.com"))
}

/// A file name of GameBanana's, safe to write: letters, digits, `.`, `-`, `_` and spaces.
fn safe_name(name: &str, id: u64) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_alphanumeric() || ".-_ ".contains(c) { c } else { '_' }).collect();
    let cleaned = cleaned.trim_start_matches('.').trim().to_string();
    if cleaned.is_empty() { format!("{id}.zip") } else { cleaned }
}

/// An agent for GameBanana: an answer of the API or a picture comes whole within two minutes;
/// a download may take as long as it takes, but not a minute without a byte.
fn agent(download: bool) -> ureq::Agent {
    let minute = Some(Duration::from_secs(60));
    let config = ureq::Agent::config_builder()
        .user_agent(USER_AGENT)
        .timeout_resolve(Some(Duration::from_secs(20)))
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_send_request(minute)
        .timeout_recv_response(minute);
    let config = if download { config.timeout_per_read(minute) } else { config.timeout_global(Some(Duration::from_secs(120))) };
    config.build().into()
}

fn get_text(url: &str) -> Result<String, String> {
    agent(false).get(url).call().map_err(|e| format!("GameBanana: {e}"))?.body_mut().read_to_string().map_err(|e| format!("GameBanana: {e}"))
}

/// A page of the game's mods, most downloaded first.
pub fn list(page: u32) -> Result<Page, String> {
    let url = format!("{API}/Mod/Index?_aFilters%5BGeneric_Game%5D={GAME}&_sSort=Generic_MostDownloaded&_nPage={page}&_nPerpage={PER_PAGE}");
    parse_list(&get_text(&url)?)
}

/// A page of the game's mods that GameBanana's search finds for `query` (at least
/// [`SEARCH_LEAST`] letters), the best match first. GameBanana gives 15 to a page.
pub fn search(query: &str, page: u32) -> Result<Page, String> {
    let query: String = query.trim().chars().take(SEARCH_MOST).collect();
    let url = format!(
        "{API}/Util/Search/Results?_sModelName=Mod&_sOrder=best_match&_idGameRow={GAME}&_sSearchString={}&_nPage={page}&_nPerpage={PER_PAGE}",
        url_encoded(&query)
    );
    parse_list(&get_text(&url)?)
}

/// A mod's page.
pub fn profile(mod_id: u64) -> Result<Details, String> {
    parse_profile(&get_text(&format!("{API}/Mod/{mod_id}/ProfilePage"))?)
}

/// The mod's page on GameBanana's site, for a browser.
pub fn page_url(mod_id: u64) -> String {
    format!("https://gamebanana.com/mods/{mod_id}")
}

/// A picture's bytes, from GameBanana's image host only.
pub fn picture(url: &str) -> Result<Vec<u8>, String> {
    if !on_gamebanana(url) {
        return Err(format!("{url} is not on GameBanana"));
    }
    let mut response = agent(false).get(url).call().map_err(|e| format!("GameBanana: {e}"))?;
    if !on_gamebanana(&response.get_uri().to_string()) {
        return Err("the picture went on elsewhere than GameBanana".into());
    }
    response.body_mut().with_config().limit(MAX_PICTURE).read_to_vec().map_err(|e| format!("GameBanana: {e}"))
}

/// Downloads `file` into `folder`, checked; the path of the file written. A download that
/// breaks off is taken up again where it stopped, [`RESUMES`] times at the most. `progress` is
/// told the bytes had so far; it says whether to go on (no: the install was cancelled, and what
/// was had of the file goes).
pub fn download(file: &File, folder: &Path, progress: &dyn Fn(u64) -> bool) -> Result<PathBuf, String> {
    if let Some(why) = file.refusal() {
        return Err(format!("{} is not downloaded: {why}", file.name));
    }
    let url = if file.url.is_empty() { format!("https://gamebanana.com/dl/{}", file.id) } else { file.url.clone() };
    if !on_gamebanana(&url) {
        return Err(format!("{url} is not on GameBanana: it is not downloaded"));
    }
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let out = folder.join(safe_name(&file.name, file.id));
    let part = out.with_extension("part");
    let agent = agent(true);
    if file.size > MAX_DOWNLOAD {
        return Err(format!("{} is too large to download", file.name));
    }
    let result = (|| {
        let mut writer = std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut md5 = Md5::new();
        let mut done = 0u64;
        for attempt in 0..=RESUMES {
            // Check cancellation during backoff too. Each attempt gets a fresh
            // response, even when opening the previous connection failed.
            for _ in 0..attempt * 8 {
                if !progress(done) {
                    return Err(crate::mod_install::STOPPED.into());
                }
                std::thread::sleep(Duration::from_millis(125));
            }
            let mut request = agent.get(&url);
            if done > 0 {
                request = request.header("Range", format!("bytes={done}-"));
            }
            let mut response = match request.call() {
                Ok(response) => response,
                Err(ureq::Error::StatusCode(code)) if code < 500 && code != 408 && code != 429 => {
                    return Err(format!("GameBanana: HTTP {code}"));
                }
                Err(e) if attempt < RESUMES => {
                    eprintln!("[mods] {}: {e}", file.name);
                    continue;
                }
                Err(e) => return Err(format!("GameBanana: {e}")),
            };
            if !on_gamebanana(&response.get_uri().to_string()) {
                return Err("the download went on elsewhere than GameBanana: it is not kept".into());
            }
            match response.status().as_u16() {
                206 if resumes_at(&response) == Some(done) => {}
                // A server ignoring Range is sending a complete file again.
                200 => {
                    if done > 0 {
                        writer.set_len(0).and_then(|()| writer.rewind()).map_err(|e| format!("{}: {e}", part.display()))?;
                        md5 = Md5::new();
                        done = 0;
                    }
                }
                _ => return Err(format!("GameBanana: wrong download range at byte {done}")),
            }
            match read_into(&mut response, &mut writer, &mut md5, &mut done, progress) {
                Ok(()) if file.size == 0 || done == file.size => break,
                Ok(()) if done < file.size && attempt < RESUMES => continue,
                Ok(()) => return Err(format!("{}: expected {} bytes, received {done}", file.name, file.size)),
                Err(Broke::Off(e)) if attempt < RESUMES => {
                    eprintln!("[mods] {} stopped at {done} bytes ({e}), retrying", file.name);
                }
                Err(Broke::Off(e)) => return Err(format!("GameBanana: {e}")),
                Err(Broke::Here(e)) => return Err(e),
            }
        }
        let got = format!("{:x}", md5.finalize());
        if !got.eq_ignore_ascii_case(&file.md5) {
            return Err(format!("{} came in damaged (its MD5 is {got}, GameBanana's {}): try again", file.name, file.md5));
        }
        writer.flush().map_err(|e| format!("{}: {e}", part.display()))?;
        drop(writer);
        std::fs::rename(&part, &out).map_err(|e| format!("{}: {e}", out.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result.map(|()| out)
}

/// How many times a download that broke off is taken up again.
const RESUMES: u64 = 8;

/// Why a download stopped before its end.
enum Broke {
    /// The network: it may be taken up again.
    Off(String),
    /// Here (the file could not be written, too much came, the install was cancelled).
    Here(String),
}

/// Where the part `response` brings starts, as its `Content-Range` says (`bytes 1000-1999/5000`):
/// none for a whole file.
fn resumes_at(response: &ureq::http::Response<ureq::Body>) -> Option<u64> {
    if response.status() != 206 {
        return None;
    }
    let range = response.headers().get("content-range")?.to_str().ok()?;
    let (bytes, total) = range.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (from, to) = bytes.split_once('-')?;
    let (from, to) = (from.parse::<u64>().ok()?, to.parse::<u64>().ok()?);
    let total = total.parse::<u64>().ok()?;
    (from <= to && to < total && total <= MAX_DOWNLOAD).then_some(from)
}

/// Writes what `response` brings to `writer`, and into `md5`, `done` being the bytes had before
/// it; `progress` is told the bytes had, and says whether to go on.
fn read_into(response: &mut ureq::http::Response<ureq::Body>, writer: &mut std::fs::File, md5: &mut Md5, done: &mut u64, progress: &dyn Fn(u64) -> bool) -> Result<(), Broke> {
    let mut reader = response.body_mut().with_config().limit(MAX_DOWNLOAD.saturating_sub(*done)).reader();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // (More than the most a mod is: not taken up again.)
            Err(e) if e.get_ref().and_then(|inner| inner.downcast_ref::<ureq::Error>()).is_some_and(|e| matches!(e, ureq::Error::BodyExceedsLimit(_))) => {
                return Err(Broke::Here(format!("GameBanana: {e}")));
            }
            Err(e) => return Err(Broke::Off(e.to_string())),
        };
        writer.write_all(&buffer[..n]).map_err(|e| Broke::Here(e.to_string()))?;
        md5.update(&buffer[..n]);
        *done += n as u64;
        if !progress(*done) {
            return Err(Broke::Here(crate::mod_install::STOPPED.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_page_is_read() {
        let json = r#"{"_aMetadata":{"_nRecordCount":49,"_nPerpage":20,"_bIsComplete":false},"_aRecords":[
            {"_idRow":1,"_sModelName":"Mod","_sName":"Luigi","_aSubmitter":{"_sName":"someone"},"_aRootCategory":{"_sName":"Skins"},
             "_sVersion":"1.1a","_tsDateAdded":1656961982,"_tsDateUpdated":1768821062,
             "_nLikeCount":5,"_nViewCount":900,"_aPreviewMedia":{"_aImages":[{"_sBaseUrl":"https://images.gamebanana.com/img/ss/mods","_sFile":"a.jpg","_sFile220":"220-90_a.jpg"}]}},
            {"_idRow":"3","_sModelName":"Mod","_sName":"No likes yet","_nViewCount":"12","_aPreviewMedia":{"_aImages":[{"_sBaseUrl":"https://images.gamebanana.com/img/ss/mods","_sFile":"b.jpg","_sFile100":"100-90_b.jpg"}]}},
            {"_idRow":2,"_sModelName":"Wip","_sName":"not a mod"}]}"#;
        let Page { listed, total, complete } = parse_list(json).unwrap();
        assert_eq!((total, complete), (49, false));
        assert_eq!(
            listed[0],
            Listed {
                id: 1,
                name: "Luigi".into(),
                author: "someone".into(),
                category: "Skins".into(),
                version: "1.1a".into(),
                likes: 5,
                views: 900,
                added: 1656961982,
                updated: Some(1768821062),
                thumbnail: Some("https://images.gamebanana.com/img/ss/mods/220-90_a.jpg".into()),
            }
        );
        // Keys left out, and numbers as text.
        assert_eq!((listed[1].id, listed[1].likes, listed[1].views, listed[1].updated), (3, 0, 12, None));
        assert_eq!(listed[1].thumbnail.as_deref(), Some("https://images.gamebanana.com/img/ss/mods/100-90_b.jpg"));
        assert_eq!(listed.len(), 2);
        assert!(parse_list(r#"{"_sErrorCode":"INPUT_ERRORS"}"#).is_err());
    }

    #[test]
    fn a_search_is_read_and_another_games_mods_left_out() {
        let json = r#"{"_aMetadata":{"_nRecordCount":2,"_nPerpage":15,"_bIsComplete":true},"_aRecords":[
            {"_idRow":439733,"_sModelName":"Mod","_sName":"Kaizo Mario Galaxy 2","_aGame":{"_idRow":6867}},
            {"_idRow":5,"_sModelName":"Mod","_sName":"Elsewhere","_aGame":{"_idRow":"6878"}}]}"#;
        let page = parse_list(json).unwrap();
        assert_eq!(page.listed.iter().map(|l| l.id).collect::<Vec<_>>(), [439733]);
        assert!(page.complete);
        // Nothing found: the last page.
        assert!(parse_list(r#"{"_aMetadata":{"_nRecordCount":0},"_aRecords":[]}"#).unwrap().complete);
        assert_eq!(url_encoded("mario galaxy & 2/é"), "mario%20galaxy%20%26%202%2F%C3%A9");
    }

    #[test]
    fn a_mods_page_is_read_and_another_games_refused() {
        let json = r#"{"_idRow":388863,"_sName":"Starshine","_aGame":{"_idRow":6867},"_aSubmitter":{"_sName":"SPG64"},
            "_aRootCategory":{"_sName":"Maps"},"_sVersion":"Demo v1.4","_nDownloadCount":3816,"_nLikeCount":"7",
            "_sDescription":"A Mod for Super Mario Galaxy 2","_sText":"Hello&nbsp;there<br><br><b>Features</b><ul><li>Isle&amp;more</li><li>Shines</li></ul>",
            "_aPreviewMedia":{"_aImages":[{"_sBaseUrl":"https://images.gamebanana.com/img/ss/mods","_sFile":"x.jpg","_sFile220":"220-90_x.jpg","_sFile530":"530-90_x.jpg"},
                {"_sBaseUrl":"https://images.gamebanana.com/img/ss/mods","_sFile":"y.jpg","_sFile100":"100-90_y.jpg","_sCaption":"The isle"}]},
            "_aFiles":[{"_idRow":7,"_sFile":"starshine.rar","_nFilesize":100,"_sMd5Checksum":"ABC","_sAvResult":"clean","_sDownloadUrl":"https://gamebanana.com/dl/7","_tsDateAdded":5,"_nDownloadCount":9},
                {"_idRow":8,"_sFile":"use_link_below.zip","_nFilesize":106,"_sMd5Checksum":"d","_sAvResult":"unknown","_bHasContents":false}],
            "_aAlternateFileSources":[{"url":"https://www.mediafire.com/file/abc","description":"Mediafire"}],
            "_aCredits":[{"_sGroupName":"Key Authors","_aAuthors":[{"_idRow":"1","_sName":"SPG64","_sRole":"Levels"}]},{"_sGroupName":"Empty","_aAuthors":[]}]}"#;
        let d = parse_profile(json).unwrap();
        assert_eq!((d.id, d.name.as_str(), d.author.as_str(), d.category.as_str()), (388863, "Starshine", "SPG64", "Maps"));
        assert_eq!((d.downloads, d.likes), (3816, 7));
        // The summary every mod has by default says nothing: left out.
        assert_eq!(d.description, "");
        assert_eq!(d.text, "Hello there\n\nFeatures\n\n· Isle&more\n· Shines");
        assert_eq!(d.pictures.len(), 2);
        assert_eq!(d.pictures[0].small, "https://images.gamebanana.com/img/ss/mods/220-90_x.jpg");
        assert_eq!(d.pictures[0].large, "https://images.gamebanana.com/img/ss/mods/530-90_x.jpg");
        // Only the 100 wide copy and the original: the original to look at.
        assert_eq!(d.pictures[1].small, "https://images.gamebanana.com/img/ss/mods/100-90_y.jpg");
        assert_eq!(d.pictures[1].large, "https://images.gamebanana.com/img/ss/mods/y.jpg");
        assert_eq!(d.pictures[1].caption, "The isle");
        assert_eq!(d.files[0].md5, "abc");
        assert_eq!(d.files[0].refusal(), None);
        assert!(d.files[1].refusal().is_some());
        assert_eq!(recommended(&d.files).map(|f| f.id), Some(7));
        assert_eq!(d.elsewhere, ["mediafire.com"]);
        assert_eq!(d.credits, [("Key Authors".to_string(), vec!["SPG64".to_string()])]);
        assert_eq!(d.listed().thumbnail.as_deref(), Some("https://images.gamebanana.com/img/ss/mods/220-90_x.jpg"));
        assert!(parse_profile(&json.replace("6867", "297")).is_err());
    }

    #[test]
    fn only_archives_scanned_clean_with_an_md5_are_installed() {
        let good = File { name: "a.7z".into(), md5: "x".into(), scan: "clean".into(), has_contents: true, ..File::default() };
        assert_eq!(good.refusal(), None);
        assert!(File { scan: "infected".into(), ..good.clone() }.refusal().is_some());
        assert!(File { md5: String::new(), ..good.clone() }.refusal().is_some());
        assert!(File { name: "a.exe".into(), ..good.clone() }.refusal().is_some());
        assert!(File { archived: true, ..good.clone() }.refusal().is_some());
        assert_eq!(recommended(&[File { name: "a.exe".into(), ..good.clone() }, good.clone()]), Some(&good));
    }

    #[test]
    fn html_is_read_as_text() {
        assert_eq!(plain_text("a<br>b<br><br><br>c"), "a\nb\n\nc");
        assert_eq!(plain_text("<p>One  two</p><p>Three</p>"), "One two\n\nThree");
        assert_eq!(plain_text("<a href=\"https://x\" target=\"_blank\">link</a> &amp; &#39;q&#x27; &lt;3"), "link & 'q' <3");
        assert_eq!(plain_text("x<iframe src=\"https://youtube.com/embed/a\"></iframe>y<img src=\"a.png\"/>z"), "xyz");
        assert_eq!(plain_text("<script>alert(1)</script>ok"), "ok");
        // Control characters and the ones that turn the text's direction are left out.
        assert_eq!(plain_text("a&#0;b&#x202E;c&#27;d&#x200F;e"), "a b c d e");
        assert_eq!(plain_text("a & b < c &unknown; &#999999999;"), "a & b < c &unknown; &#999999999;");
        assert_eq!(plain_text("<h2>Title</h2>Body"), "Title\n\nBody");
        assert_eq!(plain_text("plain text\r\nsecond line"), "plain text\nsecond line");
    }

    #[test]
    fn hosts_and_summaries() {
        assert_eq!(host_of("https://mega.nz/file/abc#key").as_deref(), Some("mega.nz"));
        assert_eq!(host_of("https://www.mediafire.com:443/x").as_deref(), Some("mediafire.com"));
        assert_eq!(host_of("drive.google.com/x").as_deref(), Some("drive.google.com"));
        assert!(!says_something("- a Mod for Super Mario Galaxy 2"));
        assert!(says_something("Return to Isle Delfino!"));
    }

    /// A body that brings `bytes` and then breaks off, as a dropped connection does.
    struct BreaksOff(std::io::Cursor<Vec<u8>>);

    impl Read for BreaksOff {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.read(buf)? {
                0 => Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "Peer disconnected")),
                n => Ok(n),
            }
        }
    }

    fn response(status: u16, range: Option<&str>, body: ureq::Body) -> ureq::http::Response<ureq::Body> {
        let mut builder = ureq::http::Response::builder().status(status);
        if let Some(range) = range {
            builder = builder.header("content-range", range);
        }
        builder.body(body).unwrap()
    }

    #[test]
    fn a_partial_response_must_have_a_complete_bounded_range() {
        for header in ["bytes 100", "bytes 0-10/10", "bytes 9-8/10", "bytes 0-9/999999999999", "bytes 0-9/*", "bytes1-9/10"] {
            assert_eq!(resumes_at(&response(206, Some(header), ureq::Body::builder().data(vec![0; 10]))), None, "{header}");
        }
    }

    #[test]
    fn a_download_that_breaks_off_is_taken_up_where_it_stopped() {
        let whole: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let dir = std::env::temp_dir().join(format!("sb4-gamebanana-resume-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut writer = std::fs::File::create(dir.join("mod.part")).unwrap();
        let (mut md5, mut done) = (Md5::new(), 0u64);
        // The first 70,000 bytes, then the connection drops: what came is kept.
        let mut first = response(200, None, ureq::Body::builder().reader(BreaksOff(std::io::Cursor::new(whole[..70_000].to_vec()))));
        assert!(matches!(read_into(&mut first, &mut writer, &mut md5, &mut done, &|_| true), Err(Broke::Off(_))));
        assert_eq!(done, 70_000);
        // The rest, asked for from there.
        let mut rest = response(206, Some("bytes 70000-199999/200000"), ureq::Body::builder().data(whole[70_000..].to_vec()));
        assert_eq!(resumes_at(&rest), Some(70_000));
        assert!(read_into(&mut rest, &mut writer, &mut md5, &mut done, &|_| true).is_ok());
        drop(writer);
        assert_eq!(std::fs::read(dir.join("mod.part")).unwrap(), whole);
        assert_eq!(format!("{:x}", md5.finalize()), format!("{:x}", Md5::digest(&whole)));
        // A whole file sent again is no part; cancelled, it stops.
        assert_eq!(resumes_at(&response(200, Some("bytes 0-9/10"), ureq::Body::builder().data(vec![0u8; 10]))), None);
        let mut writer = std::fs::File::create(dir.join("other.part")).unwrap();
        let mut again = response(200, None, ureq::Body::builder().data(whole.clone()));
        assert!(matches!(read_into(&mut again, &mut writer, &mut Md5::new(), &mut 0, &|_| false), Err(Broke::Here(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_gamebanana_and_safe_names() {
        assert!(on_gamebanana("https://gamebanana.com/dl/7"));
        assert!(on_gamebanana("https://files.gamebanana.com/mods/a.zip"));
        assert!(on_gamebanana("https://images.gamebanana.com/img/ss/mods/a.jpg"));
        assert!(!on_gamebanana("http://gamebanana.com/dl/7"));
        assert!(!on_gamebanana("https://gamebanana.com.evil.example/a"));
        assert!(!on_gamebanana("https://evil.example/?gamebanana.com"));
        // A name and password before the host, which is elsewhere.
        assert!(!on_gamebanana("https://gamebanana.com:x@evil.example/a.zip"));
        assert!(!on_gamebanana("https://gamebanana.com@evil.example/a.zip"));
        assert!(!on_gamebanana("https://evil.example\\@gamebanana.com/a.zip"));
        assert!(!on_gamebanana("https://gamebanana.com:x/a.zip"));
        assert!(!on_gamebanana("https://evil%2f.gamebanana.com/a.zip"));
        assert!(on_gamebanana("https://GameBanana.com/dl/7"));
        assert!(on_gamebanana("https://files.gamebanana.com:443/mods/a.zip"));
        assert_eq!(safe_name("../../a b.zip", 7), "_.._a b.zip");
        assert_eq!(safe_name("", 7), "7.zip");
    }
}
