//! The words of the status line, in the languages the game is played in.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    English,
    French,
    Spanish,
    German,
    Italian,
    Japanese,
    Chinese,
}

impl Lang {
    /// The language of a folder of the disc's `LocalizeData` (`UsFrench`, `EuFrench`, `JpJapanese`).
    pub fn of_folder(folder: &str) -> Lang {
        use Lang::*;
        let all = [("French", French), ("Spanish", Spanish), ("German", German), ("Italian", Italian), ("Japanese", Japanese), ("Chinese", Chinese)];
        all.into_iter().find(|(name, _)| folder.ends_with(name)).map_or(English, |(_, lang)| lang)
    }

    /// What the game's own text calls the hub in this language (every version's: Europe's
    /// French has "vaisseau" in lower case inside a sentence, which a name begins with a capital).
    /// The game's files have it only in sentences ("To Starship Mario"); see [`Lang::ship_in`].
    pub fn ship(self) -> &'static str {
        match self {
            Lang::English => "Starship Mario",
            Lang::French => "Vaisseau Mario",
            Lang::Spanish => "Astronave Mario",
            Lang::German => "Raumschiff Mario",
            Lang::Italian => "Astronave Mario",
            Lang::Japanese => "星船マリオ",
            Lang::Chinese => "瑪利歐星艦",
        }
    }

    /// The hub's name as it stands at the end of the game's sentence that says where the
    /// ship's button on the map goes ("To Starship Mario", "Vai all'Astronave Mario", "星船マリオへ"):
    /// the last two words, the article's apostrophe and the language's particles taken off.
    pub fn ship_in(self, sentence: &str) -> Option<String> {
        let sentence = sentence.trim();
        let name = match self {
            Lang::Japanese => sentence.strip_suffix('へ')?.to_string(),
            Lang::Chinese => sentence.strip_prefix("前往")?.to_string(),
            _ => {
                let words: Vec<&str> = sentence.split_whitespace().collect();
                let [.., noun, mario] = words[..] else { return None };
                let noun = noun.rsplit('\'').next().unwrap_or(noun);
                let mut letters = noun.chars();
                let first = letters.next()?;
                format!("{}{} {mario}", first.to_uppercase(), letters.as_str())
            }
        };
        (!name.trim().is_empty()).then_some(name.trim().to_string())
    }

    /// The name put where a mission's name holds the player's.
    pub fn player(self) -> &'static str {
        match self {
            Lang::Japanese => "マリオ",
            Lang::Chinese => "瑪利歐",
            _ => "Mario",
        }
    }

    /// What stands for the title screen and the file select.
    pub fn in_the_menus(self) -> &'static str {
        match self {
            Lang::English => "In the menus",
            Lang::French => "Dans les menus",
            Lang::Spanish => "En los menús",
            Lang::German => "In den Menüs",
            Lang::Italian => "Nei menu",
            Lang::Japanese => "メニュー画面",
            Lang::Chinese => "選單畫面",
        }
    }
}

/// "242 stars, 4 lives": with one star or one life, the singular. (French counts zero as singular too.)
pub fn counts(lang: Lang, stars: u32, lives: u32) -> String {
    let one = |n: u32| if lang == Lang::French { n <= 1 } else { n == 1 };
    let (star, life) = match lang {
        Lang::English => (["stars", "star"], ["lives", "life"]),
        Lang::French => (["étoiles", "étoile"], ["vies", "vie"]),
        Lang::Spanish => (["estrellas", "estrella"], ["vidas", "vida"]),
        Lang::German => (["Sterne", "Stern"], ["Leben", "Leben"]),
        Lang::Italian => (["stelle", "stella"], ["vite", "vita"]),
        // Lives are "残機" and "殘機" in these (the game's own "ライフ" and "生命" are the hearts).
        Lang::Japanese => return format!("スター {stars}、残機 {lives}"),
        Lang::Chinese => return format!("星星 {stars}，殘機 {lives}"),
    };
    format!("{stars} {}, {lives} {}", star[one(stars) as usize], life[one(lives) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_said_in_each_language_with_the_singular_for_one() {
        assert_eq!(counts(Lang::English, 242, 4), "242 stars, 4 lives");
        assert_eq!(counts(Lang::English, 1, 1), "1 star, 1 life");
        assert_eq!(counts(Lang::English, 0, 5), "0 stars, 5 lives");
        assert_eq!(counts(Lang::French, 242, 4), "242 étoiles, 4 vies");
        assert_eq!(counts(Lang::French, 1, 1), "1 étoile, 1 vie");
        assert_eq!(counts(Lang::French, 0, 2), "0 étoile, 2 vies");
        assert_eq!(counts(Lang::Spanish, 242, 4), "242 estrellas, 4 vidas");
        assert_eq!(counts(Lang::Spanish, 1, 1), "1 estrella, 1 vida");
        assert_eq!(counts(Lang::German, 1, 1), "1 Stern, 1 Leben");
        assert_eq!(counts(Lang::Italian, 242, 1), "242 stelle, 1 vita");
        assert_eq!(counts(Lang::Japanese, 1, 4), "スター 1、残機 4");
        assert_eq!(counts(Lang::Chinese, 12, 3), "星星 12，殘機 3");
    }

    #[test]
    fn the_hubs_name_is_taken_from_the_games_sentence_that_ends_in_it() {
        let name = |lang: Lang, sentence: &str| lang.ship_in(sentence);
        assert_eq!(name(Lang::English, "To Starship Mario").as_deref(), Some("Starship Mario"));
        assert_eq!(name(Lang::French, "Vers le Vaisseau Mario").as_deref(), Some("Vaisseau Mario"));
        // Europe's has the noun in lower case inside the sentence.
        assert_eq!(name(Lang::French, "Vers le vaisseau Mario").as_deref(), Some("Vaisseau Mario"));
        assert_eq!(name(Lang::Spanish, "Ir a la Astronave Mario").as_deref(), Some("Astronave Mario"));
        assert_eq!(name(Lang::German, "Zum Raumschiff Mario").as_deref(), Some("Raumschiff Mario"));
        assert_eq!(name(Lang::Italian, "Vai all'Astronave Mario").as_deref(), Some("Astronave Mario"));
        assert_eq!(name(Lang::Japanese, "星船マリオへ").as_deref(), Some("星船マリオ"));
        assert_eq!(name(Lang::Chinese, "前往瑪利歐星艦").as_deref(), Some("瑪利歐星艦"));
        // Not a sentence that ends in it: none.
        assert_eq!(name(Lang::English, "Mario"), None);
        assert_eq!(name(Lang::Japanese, "星船マリオ"), None);
        assert_eq!(name(Lang::Chinese, ""), None);
        // And what is in the table is what the sentences give.
        for lang in [Lang::English, Lang::French, Lang::Spanish, Lang::German, Lang::Italian] {
            assert_eq!(lang.ship_in(&format!("To the {}", lang.ship())).as_deref(), Some(lang.ship()));
        }
    }

    #[test]
    fn a_folder_says_its_language() {
        let folders = ["UsEnglish", "EuFrench", "UsSpanish", "EuGerman", "EuItalian", "JpJapanese", "AsTradChinese"];
        use Lang::*;
        assert_eq!(folders.map(Lang::of_folder), [English, French, Spanish, German, Italian, Japanese, Chinese]);
    }
}
