//! Where things are in another region's version of the game.
//!
//! Everything written by hand (`game/sb4.cfg`, the hooks in `game/app`) speaks of the American
//! version's addresses. Another version's program is nearly the same one with its parts moved, and
//! a file made once by `tools/region-map.py` says which part by how much:
//!
//! ```text
//! game SB4P01
//! sha256 0123…                       # its main.dol
//! range 80006ea0 80643d20 0          # these addresses are the same
//! range 806542a0 807e3184 5700       # these are 0x5700 further on
//! ```
//!
//! An address in none of the ranges has no counterpart.

/// How the American version's addresses are moved in a version of the game.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegionMap {
    /// The version's game ID.
    pub game: String,
    /// The SHA-256 of its `main.dol`.
    pub sha256: String,
    /// From, up to, and how much further on (wrapping), in order.
    ranges: Vec<(u32, u32, u32)>,
}

impl RegionMap {
    pub fn parse(text: &str) -> Result<RegionMap, String> {
        let mut map = RegionMap::default();
        for (number, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap().trim();
            if line.is_empty() {
                continue;
            }
            let err = || format!("line {}: not understood: `{}`", number + 1, raw.trim());
            let words: Vec<&str> = line.split_whitespace().collect();
            let hex = |text: &str| u32::from_str_radix(text, 16).map_err(|_| err());
            match words[..] {
                ["game", id] => map.game = id.to_string(),
                ["sha256", sum] => map.sha256 = sum.to_ascii_lowercase(),
                ["range", low, high, moved] => {
                    let moved = match moved.strip_prefix('-') {
                        Some(back) => hex(back)?.wrapping_neg(),
                        None => hex(moved)?,
                    };
                    map.ranges.push((hex(low)?, hex(high)?, moved));
                }
                _ => return Err(err()),
            }
        }
        if map.game.is_empty() || map.ranges.is_empty() {
            return Err("no game or no ranges in it".into());
        }
        // Each address has one counterpart, and each counterpart one address.
        let apart = |ranges: &[(u32, u32)]| ranges.iter().all(|r| r.0 < r.1) && ranges.windows(2).all(|w| w[0].1 <= w[1].0);
        let here: Vec<(u32, u32)> = map.ranges.iter().map(|r| (r.0, r.1)).collect();
        let mut there: Vec<(u32, u32)> = map.ranges.iter().map(|r| (r.0.wrapping_add(r.2), r.1.wrapping_add(r.2))).collect();
        there.sort_unstable();
        if !apart(&here) || !apart(&there) {
            return Err("its ranges are out of order or overlap".into());
        }
        Ok(map)
    }

    /// Where what is at `address` of the American version is in this one.
    pub fn to(&self, address: u32) -> Option<u32> {
        let range = self.ranges.iter().find(|r| (r.0..r.1).contains(&address))?;
        Some(address.wrapping_add(range.2))
    }

    /// Where what is at `address` of this version is in the American one.
    pub fn from(&self, address: u32) -> Option<u32> {
        self.ranges.iter().map(|r| address.wrapping_sub(r.2)).zip(&self.ranges).find(|(at, r)| (r.0..r.1).contains(at)).map(|(at, _)| at)
    }

    /// The name of the generated function at `address` of this version: by its address in the
    /// American one, so that code written by hand calls it by one name in every version. What only
    /// this version has is named apart.
    pub fn function_name(&self, address: u32) -> String {
        match self.from(address) {
            Some(address) => crate::codegen::fn_name(address),
            None => format!("fn_own_{address:08x}"),
        }
    }

    /// The ranges as the generated code's `at` looks them up.
    pub fn ranges(&self) -> &[(u32, u32, u32)] {
        &self.ranges
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = "# made by hand\ngame SB4W01\nsha256 AB12\nrange 80001000 80002000 0\nrange 80002000 80003000 10 # longer before\nrange 80005000 80006000 -1000\n";

    #[test]
    fn addresses_go_there_and_back() {
        let map = RegionMap::parse(MAP).unwrap();
        assert_eq!((map.game.as_str(), map.sha256.as_str()), ("SB4W01", "ab12"));
        for (here, there) in [(0x8000_1ffc, 0x8000_1ffc), (0x8000_2000, 0x8000_2010), (0x8000_5004, 0x8000_4004)] {
            assert_eq!(map.to(here), Some(there));
            assert_eq!(map.from(there), Some(here));
        }
        assert_eq!((map.to(0x8000_3000), map.from(0x8000_2004), map.from(0x8000_5004)), (None, None, None));
        assert_eq!(map.function_name(0x8000_2010), "fn_80002000");
        assert_eq!(map.function_name(0x8000_2004), "fn_own_80002004");
    }

    #[test]
    fn a_map_that_is_wrong_is_refused() {
        for text in [
            "",
            "game SB4P01\n",
            "range 80001000 80002000 0\n",
            "game SB4P01\nrange 80002000 80001000 0\n",
            "game SB4P01\nrange 80001000 80002000 0\nrange 80001800 80003000 0\n",
            // Two addresses with one counterpart.
            "game SB4P01\nrange 80001000 80002000 1000\nrange 80002000 80003000 0\n",
            "game SB4P01\nrange 80001000 80002000 x\n",
            "game SB4P01\nmoved 80001000 80002000 0\n",
        ] {
            assert!(RegionMap::parse(text).is_err(), "{text}");
        }
    }

    /// The maps of the repository, which the versions are built with: whole, and every address that
    /// the recompiler's configuration names has its counterpart in each.
    #[test]
    fn the_repositorys_maps_cover_the_configuration() {
        let game = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../game");
        let config = crate::Config::parse(&std::fs::read_to_string(game.join("sb4.cfg")).unwrap()).unwrap();
        for id in ["SB4E01", "SB4P01", "SB4J01", "SB4W01"] {
            let text = std::fs::read_to_string(game.join("regions").join(format!("{id}.map"))).unwrap();
            let map = RegionMap::parse(&text).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(map.game, id);
            assert_eq!(map.sha256.len(), 64, "{id}");
            let moved = config.moved(&map).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(moved.hooks.len(), config.hooks.len());
            if id == "SB4E01" {
                assert_eq!((moved.hooks, moved.entries), (config.hooks.clone(), config.entries.clone()));
            }
        }
    }
}
