//! Loadouts: the mods turned on, in their order, saved by name (`[launcher.loadouts]`) to turn
//! on again together. What they are and what they do, without the screen: saving one, saving
//! over one, renaming, removing, and using one. The screen is `loadouts_page.rs`.

use sb4_settings::Loadout;
use std::collections::{BTreeMap, HashSet};

/// The loadouts of the settings, by their ids.
pub type Loadouts = BTreeMap<String, Loadout>;

/// The most loadouts kept.
pub const MOST: usize = 100;

/// The longest name, in letters.
pub const NAME_MOST: usize = 40;

/// What a new loadout is called, with its number after it.
const AUTO_NAME: &str = "Loadout";

/// Why a loadout could not be saved or renamed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// There are [`MOST`] already.
    Full,
    /// Another is called that already (whatever its capitals).
    Taken,
    /// It is not there any more.
    Gone,
}

/// The loadouts in the order they were made: each id is one more than the largest before it.
pub fn in_order(loadouts: &Loadouts) -> Vec<(&String, &Loadout)> {
    let mut all: Vec<(&String, &Loadout)> = loadouts.iter().collect();
    all.sort_by_key(|(id, _)| (id.parse::<u64>().unwrap_or(u64::MAX), id.as_str()));
    all
}

/// An id no loadout has: one more than the largest.
fn new_id(loadouts: &Loadouts) -> String {
    let most = loadouts.keys().filter_map(|id| id.parse::<u64>().ok()).max().unwrap_or(0);
    if let Some(id) = most.checked_add(1) {
        return id.to_string();
    }
    // A hand-edited file can contain u64::MAX. Do not wrap over an existing id.
    (1..=loadouts.len() + 1).map(|id| id.to_string()).find(|id| !loadouts.contains_key(id)).expect("one more id than loadouts")
}

/// Whether a loadout other than `except` is called `name`, whatever its capitals.
fn name_taken(loadouts: &Loadouts, name: &str, except: Option<&str>) -> bool {
    let name = name.to_lowercase();
    loadouts.iter().any(|(id, l)| Some(id.as_str()) != except && l.name.to_lowercase() == name)
}

/// "Loadout N", with the first N no loadout is called.
pub fn auto_name(loadouts: &Loadouts) -> String {
    (1..).map(|n| format!("{AUTO_NAME} {n}")).find(|name| !name_taken(loadouts, name, None)).expect("a free number")
}

/// Saves `mods` as a new loadout with a name of its own. Returns its id.
pub fn save_as_new(loadouts: &mut Loadouts, mods: &[String]) -> Result<String, Refused> {
    if loadouts.len() >= MOST {
        return Err(Refused::Full);
    }
    let id = new_id(loadouts);
    loadouts.insert(id.clone(), Loadout { name: auto_name(loadouts), mods: mods.to_vec() });
    Ok(id)
}

/// Puts `mods` in loadout `id`, in place of what it had.
pub fn save_over(loadouts: &mut Loadouts, id: &str, mods: &[String]) -> Result<(), Refused> {
    let loadout = loadouts.get_mut(id).ok_or(Refused::Gone)?;
    loadout.mods = mods.to_vec();
    Ok(())
}

/// `text` as a name: no letters that are not shown (line ends, tabs), no spaces at its ends,
/// and no more than [`NAME_MOST`] letters.
pub fn clean_name(text: &str) -> String {
    let shown: String = text.chars().filter(|c| !c.is_control()).collect();
    shown.trim().chars().take(NAME_MOST).collect::<String>().trim_end().to_string()
}

/// Renames loadout `id` to `text` (cleaned: [`clean_name`]). A blank name changes nothing:
/// `Ok(false)`.
pub fn rename(loadouts: &mut Loadouts, id: &str, text: &str) -> Result<bool, Refused> {
    let name = clean_name(text);
    if !loadouts.contains_key(id) {
        return Err(Refused::Gone);
    }
    if name.is_empty() {
        return Ok(false);
    }
    if name_taken(loadouts, &name, Some(id)) {
        return Err(Refused::Taken);
    }
    let loadout = loadouts.get_mut(id).ok_or(Refused::Gone)?;
    let changed = loadout.name != name;
    loadout.name = name;
    Ok(changed)
}

/// Removes loadout `id`, returning it.
pub fn remove(loadouts: &mut Loadouts, id: &str) -> Option<Loadout> {
    loadouts.remove(id)
}

/// What using a loadout turns on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switch {
    /// The mods to turn on, in the loadout's order: those still installed, each once.
    pub mods: Vec<String>,
    /// The loadout's mods that are not installed, left out (and kept in the loadout).
    pub missing: Vec<String>,
}

/// What using `loadout` turns on, of the mods `installed`: exactly its mods, in its order.
pub fn switch(loadout: &Loadout, installed: &[String]) -> Switch {
    let mut mods: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    // Short lists are cheaper to scan. Index larger collections once, keeping
    // the output order and cloning only the first occurrence of each name.
    if loadout.mods.len() <= 16 {
        for name in &loadout.mods {
            let list = if installed.contains(name) { &mut mods } else { &mut missing };
            if !list.contains(name) {
                list.push(name.clone());
            }
        }
    } else {
        let installed: HashSet<_> = installed.iter().collect();
        let mut seen = HashSet::with_capacity(loadout.mods.len());
        for name in &loadout.mods {
            if seen.insert(name) {
                let list = if installed.contains(name) { &mut mods } else { &mut missing };
                list.push(name.clone());
            }
        }
    }
    Switch { mods, missing }
}

/// The loadout that the mods turned on (`enabled`) are: one with exactly them in their order,
/// or else one that would turn exactly them on, of the mods `installed` (one with a mod that
/// is not installed any more). The first made, of two alike.
pub fn current<'a>(loadouts: &'a Loadouts, enabled: &[String], installed: &[String]) -> Option<&'a String> {
    // The launcher asks every frame. Do not sort the list and build two owned
    // lists of folder names per candidate just to compare against the current one.
    let rank = |id: &String| id.parse::<u64>().unwrap_or(u64::MAX);
    let first = loadouts.iter().filter(|(_, l)| l.mods == enabled).map(|(id, _)| id).min_by_key(|id| rank(id));
    if first.is_some() || loadouts.is_empty() {
        return first;
    }
    let installed: HashSet<_> = installed.iter().collect();
    let mut seen = HashSet::new();
    loadouts.iter().filter(|(_, loadout)| {
        seen.clear();
        loadout.mods.iter().filter(|name| installed.contains(name) && seen.insert(*name)).eq(enabled)
    }).map(|(id, _)| id).min_by_key(|id| rank(id))
}

/// A mod installed again into new folders (`made`) in place of its `older` ones: each loadout
/// that had one of those has the new ones in its place instead, so that it plays the mod as the
/// install did.
pub fn follow_reinstall(loadouts: &mut Loadouts, older: &[String], made: &[String]) {
    if older.is_empty() || made.is_empty() {
        return;
    }
    for loadout in loadouts.values_mut() {
        let Some(at) = loadout.mods.iter().position(|m| older.contains(m)) else { continue };
        let mut mods: Vec<String> = Vec::new();
        for (i, name) in loadout.mods.iter().enumerate() {
            let put: &[String] = if i == at { made } else if older.contains(name) { &[] } else { std::slice::from_ref(name) };
            for name in put {
                if !mods.contains(name) {
                    mods.push(name.clone());
                }
            }
        }
        loadout.mods = mods;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn with(list: &[(&str, &str, &[&str])]) -> Loadouts {
        list.iter().map(|(id, name, mods)| (id.to_string(), Loadout { name: name.to_string(), mods: names(mods) })).collect()
    }

    #[test]
    fn a_maximum_id_cannot_overwrite_a_saved_loadout() {
        let mut all = with(&[("1", "A", &["A"]), ("18446744073709551615", "B", &["B"])]);
        let new = save_as_new(&mut all, &[]).unwrap();
        assert_eq!(new, "2");
        assert_eq!(all.len(), 3);
    }

    #[test]
    fn a_new_loadout_takes_the_first_free_number_and_an_id_of_its_own() {
        let mut all = Loadouts::new();
        let first = save_as_new(&mut all, &names(&["A", "B"])).unwrap();
        let second = save_as_new(&mut all, &names(&["B"])).unwrap();
        assert_eq!((all[&first].name.as_str(), all[&second].name.as_str()), ("Loadout 1", "Loadout 2"));
        assert_eq!(all[&first].mods, ["A", "B"]);
        remove(&mut all, &first);
        let third = save_as_new(&mut all, &[]).unwrap();
        assert_eq!(all[&third].name, "Loadout 1", "the first free number");
        assert!(third != first && third != second, "a new id, never one used before by the others");
        // A name the player gave that looks like one is not taken again, whatever its capitals.
        rename(&mut all, &third, "loadout 3").unwrap();
        let fourth = save_as_new(&mut all, &[]).unwrap();
        assert_eq!(all[&fourth].name, "Loadout 1");
        let fifth = save_as_new(&mut all, &[]).unwrap();
        assert_eq!(all[&fifth].name, "Loadout 4");
    }

    #[test]
    fn they_are_listed_in_the_order_they_were_made() {
        let all = with(&[("10", "Ten", &[]), ("2", "Two", &[]), ("1", "One", &[])]);
        let order: Vec<&str> = in_order(&all).iter().map(|(_, l)| l.name.as_str()).collect();
        assert_eq!(order, ["One", "Two", "Ten"]);
        let mut all = all;
        assert_eq!(save_as_new(&mut all, &[]).unwrap(), "11");
    }

    #[test]
    fn no_more_than_the_most_are_kept() {
        let mut all = Loadouts::new();
        for _ in 0..MOST {
            save_as_new(&mut all, &[]).unwrap();
        }
        assert_eq!(save_as_new(&mut all, &[]), Err(Refused::Full));
        assert_eq!(all.len(), MOST);
    }

    #[test]
    fn saving_over_one_puts_the_mods_in_it_in_their_order() {
        let mut all = with(&[("1", "Mine", &["A"])]);
        save_over(&mut all, "1", &names(&["C", "A"])).unwrap();
        assert_eq!(all["1"].mods, ["C", "A"]);
        assert_eq!(all["1"].name, "Mine");
        assert_eq!(save_over(&mut all, "9", &[]), Err(Refused::Gone));
    }

    #[test]
    fn a_name_is_cleaned_and_kept_short() {
        assert_eq!(clean_name("  Speed\trun\n "), "Speedrun");
        assert_eq!(clean_name(&"é".repeat(60)).chars().count(), NAME_MOST, "letters, not bytes");
        assert_eq!(clean_name(&format!("{}  x", "a".repeat(NAME_MOST - 1))), "a".repeat(NAME_MOST - 1), "no space left at the end");
        assert_eq!(clean_name("星のかけら"), "星のかけら");
    }

    #[test]
    fn a_rename_refuses_a_name_another_has_and_a_blank_one_changes_nothing() {
        let mut all = with(&[("1", "Story", &[]), ("2", "Speedrun", &[])]);
        assert_eq!(rename(&mut all, "2", " story "), Err(Refused::Taken));
        assert_eq!(rename(&mut all, "2", "   "), Ok(false));
        assert_eq!(all["2"].name, "Speedrun");
        assert_eq!(rename(&mut all, "2", "SPEEDRUN"), Ok(true), "its own name in other capitals");
        assert_eq!(rename(&mut all, "2", "Été 2026"), Ok(true));
        assert_eq!(all["2"].name, "Été 2026");
        assert_eq!(rename(&mut all, "2", "Été 2026"), Ok(false));
        assert_eq!(rename(&mut all, "7", "Gone"), Err(Refused::Gone));
    }

    #[test]
    fn switching_large_loadouts_keeps_first_occurrences_and_both_orders() {
        let all: Vec<_> = (0..1000).rev().map(|i| format!("mod-{i}")).collect();
        let installed: Vec<_> = all.iter().step_by(2).cloned().collect();
        let loadout = Loadout { name: "bulk".into(), mods: all.iter().cycle().take(3000).cloned().collect() };
        let active = switch(&loadout, &installed);
        assert_eq!(active.mods, installed);
        assert_eq!(active.missing, all.into_iter().skip(1).step_by(2).collect::<Vec<_>>());
    }

    #[test]
    fn using_one_turns_on_exactly_its_mods_still_installed_in_its_order() {
        let loadout = Loadout { name: "x".into(), mods: names(&["C", "Gone", "A", "C", "Gone"]) };
        let used = switch(&loadout, &names(&["A", "B", "C"]));
        assert_eq!(used.mods, ["C", "A"]);
        assert_eq!(used.missing, ["Gone"]);
        assert_eq!(switch(&Loadout::default(), &names(&["A"])), Switch { mods: vec![], missing: vec![] });
    }

    #[test]
    fn the_loadout_in_use_is_the_one_that_has_the_mods_turned_on() {
        let all = with(&[("1", "AB", &["A", "B"]), ("2", "BA", &["B", "A"]), ("3", "BA again", &["B", "A"]), ("4", "With a gone one", &["C", "Gone"])]);
        let installed = names(&["A", "B", "C"]);
        assert_eq!(current(&all, &names(&["B", "A"]), &installed).map(String::as_str), Some("2"), "the order counts; the first of two alike");
        assert_eq!(current(&all, &names(&["A"]), &installed), None);
        assert_eq!(current(&all, &names(&["C"]), &installed).map(String::as_str), Some("4"), "as using it left them");
        assert_eq!(current(&Loadouts::new(), &[], &installed), None);
    }

    #[test]
    fn current_prefers_an_exact_match_then_the_first_matching_set_in_numeric_order() {
        let mut all = with(&[("10", "Late", &["X", "A"]), ("2", "Early", &["A", "A", "Y"]), ("11", "Exact", &["A"])]);
        let enabled = names(&["A"]);
        assert_eq!(current(&all, &enabled, &enabled).map(String::as_str), Some("11"));
        all.remove("11");
        assert_eq!(current(&all, &enabled, &enabled).map(String::as_str), Some("2"));
    }

    #[test]
    fn a_mod_installed_again_is_followed_into_its_new_folder() {
        let mut all = with(&[("1", "x", &["A", "Old", "B"]), ("2", "y", &["Old (2)", "Old", "C"]), ("3", "z", &["C"])]);
        follow_reinstall(&mut all, &names(&["Old", "Old (2)"]), &names(&["Old (3)"]));
        assert_eq!(all["1"].mods, ["A", "Old (3)", "B"], "in its place");
        assert_eq!(all["2"].mods, ["Old (3)", "C"], "once, where the first copy was");
        assert_eq!(all["3"].mods, ["C"]);
        follow_reinstall(&mut all, &[], &names(&["New"]));
        assert_eq!(all["3"].mods, ["C"]);
    }
}
