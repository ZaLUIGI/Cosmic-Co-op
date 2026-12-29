//! What the game's messages that speak of the Wii Remote say for the controller in use: the
//! messages (by archive, file and label), and what changes in each, in each language of each
//! version of the game. How the changes are made is in the parent module.
//!
//! Each message's row is written in the order of [`Language`]: English, French, Spanish, German,
//! Italian, Japanese, traditional Chinese. Europe's English, French and Spanish are not
//! America's word for word, so a row has what is different in Europe's (`europe`); Europe's
//! Dutch files are Europe's English text. Every message in every language of every version is
//! either changed or said to be fine as the game has it ([`same`]); the tests check the table
//! against the game's files, which is how a message that is missing, or not as it is listed, is
//! found. Every version has every message listed here.
//!
//! The tone follows the game's own text in each language: French "tu" for the Lumas' and the
//! signs' addresses and "vous" for the pause menu's pages (and America's tutorials); German
//! "du" throughout; Spanish and Italian informal; Japanese plain or polite as the speaker is,
//! with the game's furigana over the kanji; Chinese plain, with full-width marks.

use super::Class;

// ---------------------------------------------------------------------------------------------
// Who the text is for
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Language {
    English,
    French,
    Spanish,
    German,
    Italian,
    Japanese,
    Chinese,
}

impl Language {
    /// Whether its words are set apart by spaces (Japanese and Chinese run on).
    pub(super) fn spaced(self) -> bool {
        !matches!(self, Language::Japanese | Language::Chinese)
    }
}

/// The game's four versions, which have the same messages in different words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Version {
    America,
    Europe,
    Japan,
    Asia,
}

/// A language as one version has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Dialect {
    pub(super) language: Language,
    pub(super) version: Version,
}

impl Dialect {
    pub(super) const ENGLISH: Dialect = Dialect { language: Language::English, version: Version::America };

    /// The dialect of a folder under `LocalizeData` (`UsEnglish`, `EuGerman`, `JpJapanese`,
    /// `AsTradChinese`). Europe's Dutch files hold Europe's English text.
    pub(super) fn of_folder(folder: &str) -> Option<Dialect> {
        let lower = folder.to_ascii_lowercase();
        let version = match lower.get(..2)? {
            "us" => Version::America,
            "eu" => Version::Europe,
            "jp" => Version::Japan,
            "as" => Version::Asia,
            _ => return None,
        };
        let language = [
            ("english", Language::English),
            ("dutch", Language::English),
            ("french", Language::French),
            ("spanish", Language::Spanish),
            ("german", Language::German),
            ("italian", Language::Italian),
            ("japanese", Language::Japanese),
            ("chinese", Language::Chinese),
        ]
        .into_iter()
        .find(|(name, _)| lower.ends_with(name))
        .map(|(_, language)| language)?;
        Some(Dialect { language, version })
    }

    /// What moves the pointer, with its article where the language has one, as it follows
    /// "with" (Japanese and Chinese: the noun alone): the right stick, the mouse, a headset's
    /// controller (pointed at the screen as the remote was).
    pub(super) fn pointer(self, class: Class) -> &'static str {
        match (self.language, self.version, class) {
            (Language::English, _, Class::Pad) => "the right stick",
            (Language::English, _, Class::Keys) => "the mouse",
            (Language::English, _, Class::Vr) => "the controller",
            (Language::French, _, Class::Pad) => "le stick droit",
            (Language::French, _, Class::Keys) => "la souris",
            (Language::French, _, Class::Vr) => "la manette",
            (Language::Spanish, _, Class::Pad) => "la palanca derecha",
            (Language::Spanish, Version::Europe, Class::Keys) => "el ratón",
            (Language::Spanish, Version::Europe, Class::Vr) => "el mando",
            (Language::Spanish, _, Class::Keys) => "el mouse",
            (Language::Spanish, _, Class::Vr) => "el control",
            (Language::German, _, Class::Pad) => "dem rechten Stick",
            (Language::German, _, Class::Keys) => "der Maus",
            (Language::German, _, Class::Vr) => "dem Controller",
            (Language::Italian, _, Class::Pad) => "lo stick destro",
            (Language::Italian, _, Class::Keys) => "il mouse",
            (Language::Italian, _, Class::Vr) => "il controller",
            (Language::Japanese, _, Class::Pad) => "右スティック",
            (Language::Japanese, _, Class::Keys) => "マウス",
            (Language::Japanese, _, Class::Vr) => "コントローラー",
            (Language::Chinese, _, Class::Pad) => "右搖桿",
            (Language::Chinese, _, Class::Keys) => "滑鼠",
            (Language::Chinese, _, Class::Vr) => "控制器",
        }
    }

    /// The Wii Remote's names in this version's text, the longest first: what [`Edit::Name`]
    /// finds. A longer name may begin with a shorter, so that the plural of English's and
    /// French's is the name and an "s" ("Wii Remotes").
    pub(super) fn remote_names(self) -> &'static [&'static str] {
        match (self.language, self.version) {
            (Language::French, Version::Europe) => &["télécommandes Wii", "télécommande Wii", "Wii Remote"],
            (Language::Spanish, Version::Europe) => &["mandos de Wii", "mando de Wii", "Wii Remote"],
            (Language::German, _) => &["Wii-Fernbedienungen", "Wii-Fernbedienung"],
            (Language::Italian, _) => &["telecomandi Wii", "telecomando Wii", "Wii Remote"],
            (Language::Japanese, _) => &["Wiiリモコン", "リモコン"],
            (Language::Chinese, _) => &["Wii遙控器", "遙控器"],
            _ => &["Wii Remote"],
        }
    }
}

// ---------------------------------------------------------------------------------------------
// What changes
// ---------------------------------------------------------------------------------------------

/// The Nunchuk's name, which the game's English, French and Spanish have as it is, and the
/// words before it that, with it, name the Nunchuk's stick ("the [stick] of the Nunchuk" is
/// five words in each of them).
pub(super) const NUNCHUK: &str = "Nunchuk";
pub(super) const STICK_WORDS_BEFORE: usize = 4;

/// One change to a message. Pictures are counted from 1, in the message as the game has it.
/// What is put in is a template in the message's language: `{stick}` is the picture of the
/// stick that moves Mario (painted as the player's own), `{cursor}` the pointer's picture,
/// `{pad}` the picture of the controller itself, `{pic:N}` the game's picture number N,
/// `{pointer}` the words for what moves the pointer, `{ruby:kanji:reading}` kanji with their
/// furigana; `[` and `]` put the words between them in the colour the game picks out
/// directions with. What is looked for may have `{remote}`, `{stick}` and `{pad}` for those
/// pictures, and a space in it is any space or line break.
#[derive(Clone, Copy, Debug)]
pub(super) enum Edit {
    /// The n-th picture of the Wii Remote.
    Picture(usize, &'static str),
    /// The n-th picture of the Wii Remote and the word before it (its article).
    PictureAndWordBefore(usize, &'static str),
    /// The clause around the n-th picture of the Wii Remote, from the punctuation before it to
    /// that after it, and `more` clauses after that one.
    Clause { picture: usize, more: usize, put: &'static str },
    /// The clause around the n-th picture of the Wii Remote and all that follows it in its
    /// page (for a text that does not end in a mark).
    Tail { picture: usize, put: &'static str },
    /// The n-th Wii Remote by name; put nothing, it goes with a space beside it.
    Name(usize, &'static str),
    /// The n-th Wii Remote by name and the word before it (its article), as with `Name`.
    NameAndWordBefore(usize, &'static str),
    /// The word before the n-th picture of the Wii Remote (its article), the picture kept; put
    /// nothing, it goes with the space before it.
    WordBeforePicture(usize, &'static str),
    /// The n-th place these words are, put nothing and they go with a space beside them.
    Text(usize, &'static str, &'static str),
    /// The words for the n-th Nunchuk's stick (its name and the four words before it).
    NunchukStick(usize, &'static str),
    /// The whole message.
    Whole(&'static str),
}

/// What changes in a message in one language: how many pictures of the Wii Remote it has (a
/// message that does not have as many is left as it is), and the edits.
#[derive(Clone, Copy, Debug)]
pub(super) struct Change {
    pub(super) pictures: usize,
    pub(super) edits: &'static [Edit],
}

/// What the table says of a message in one language of one version.
#[derive(Clone, Copy, Debug)]
pub(super) enum Says {
    /// It changes.
    Edits(Change),
    /// It is fine as the game has it (with this many pictures of the Wii Remote, which are the
    /// spin's: "shake [it]" shows the button that spins).
    Same(usize),
}

pub(super) const fn change(pictures: usize, edits: &'static [Edit]) -> Change {
    Change { pictures, edits }
}

const fn edit(pictures: usize, edits: &'static [Edit]) -> Says {
    Says::Edits(change(pictures, edits))
}

const fn same(pictures: usize) -> Says {
    Says::Same(pictures)
}

/// What Europe's English, French and Spanish say where it is not what America's do.
#[derive(Clone, Copy, Debug)]
pub(super) struct Europe {
    pub(super) en: Option<Says>,
    pub(super) fr: Option<Says>,
    pub(super) es: Option<Says>,
}

const AS_AMERICA: Europe = Europe { en: None, fr: None, es: None };

/// A message, by its archive (under the language's `MessageData`), file and label, and what
/// changes in it in each language.
pub(super) struct Target {
    pub(super) archive: &'static str,
    pub(super) file: &'static str,
    pub(super) label: &'static str,
    pub(super) en: Says,
    pub(super) fr: Says,
    pub(super) es: Says,
    pub(super) de: Says,
    pub(super) it: Says,
    pub(super) ja: Says,
    pub(super) zh: Says,
    pub(super) europe: Europe,
}

impl Target {
    pub(super) fn says(&self, dialect: Dialect) -> Says {
        let (language, europe) = (dialect.language, dialect.version == Version::Europe);
        let (own, theirs) = match language {
            Language::English => (self.en, self.europe.en),
            Language::French => (self.fr, self.europe.fr),
            Language::Spanish => (self.es, self.europe.es),
            Language::German => (self.de, None),
            Language::Italian => (self.it, None),
            Language::Japanese => (self.ja, None),
            Language::Chinese => (self.zh, None),
        };
        if europe { theirs.unwrap_or(own) } else { own }
    }

    /// Whether it speaks to the second player, whose buttons it shows.
    pub(super) fn for_second(&self) -> bool {
        SECOND_PLAYER.contains(&(self.file, self.label))
    }
}

/// The messages that tell the second player what to press, by file and label: the pause menu's
/// pages on that player, the guide shown as that player joins, and Starship Mario Luma's word on
/// what a friend can do ("stop enemies with A, then shake").
pub(super) const SECOND_PLAYER: [(&str, &str); 7] = [
    ("Layout_P2Manual.msbt", "2PGuidance001"),
    ("Layout_P2Manual.msbt", "2PGuidance002"),
    ("Layout_P2Manual.msbt", "2PGuidance003"),
    ("Layout_P2Manual.msbt", "2PGuidance004"),
    ("Layout_P2Manual.msbt", "2PGuidance005"),
    ("Layout_SupportPlayGuidance.msbt", "SupportPlayGuidance_Text"),
    ("MarioFaceShipZone.msbt", "Tico061"),
];

use Edit::{Clause, Name, NameAndWordBefore, NunchukStick, Picture, PictureAndWordBefore, Tail, Text, Whole, WordBeforePicture};

/// A message with one picture of the Wii Remote in every language, fine as it is; a row
/// changes what differs.
const ONE: Target = Target {
    archive: "",
    file: "",
    label: "",
    en: same(1),
    fr: same(1),
    es: same(1),
    de: same(1),
    it: same(1),
    ja: same(1),
    zh: same(1),
    europe: AS_AMERICA,
};

/// The same, with no picture of the Wii Remote.
const NONE: Target = Target { en: same(0), fr: same(0), es: same(0), de: same(0), it: same(0), ja: same(0), zh: same(0), ..ONE };

// ---------------------------------------------------------------------------------------------
// The messages
// ---------------------------------------------------------------------------------------------

/// The messages that speak of the Wii Remote in a way the other controllers do not fit. Those
/// of the game's test stages, which are never played, are left out.
pub(super) const TARGETS: &[Target] = &[
    // ---- Fluzzard: the stick steers it as the remote's tilt did (pushed forward it dives,
    // pulled back it climbs, let go it flies level).
    // The signboard in the Fluzzard race galaxy: turn, then dive.
    Target {
        archive: "ChallengeGliderGalaxy.arc",
        file: "ChallengeGliderGalaxy.msbt",
        label: "SignBoard000",
        en: edit(2, &[Picture(1, "{stick}"), Clause { picture: 2, more: 0, put: "Tilt {stick} [forward] for a nosedive!" }]),
        fr: edit(2, &[Picture(1, "{stick}"), Clause { picture: 2, more: 0, put: "Inclinez {stick} [vers l'avant]\npour piquer!" }]),
        es: edit(2, &[Picture(1, "{stick}"), Clause { picture: 2, more: 0, put: "Inclina el {stick}\n[hacia adelante] para bajar en picado." }]),
        de: edit(
            2,
            &[
                Clause { picture: 1, more: 1, put: "Neige {stick} nach links oder rechts, um in die entsprechende Richtung zu fliegen!" },
                Clause { picture: 2, more: 0, put: "Neige {stick} [nach vorn] für einen Sinkflug!" },
            ],
        ),
        it: edit(
            2,
            &[
                Clause { picture: 1, more: 0, put: "Inclina {stick} a sinistra o a destra per virare!" },
                Clause { picture: 2, more: 0, put: "Inclina {stick} [in avanti] per una discesa in picchiata." },
            ],
        ),
        ja: edit(
            2,
            &[
                Clause { picture: 1, more: 0, put: "{stick}を[{ruby:左右:さゆう}]にたおして {ruby:曲:ま}がる!" },
                Clause { picture: 2, more: 0, put: "{stick}を[{ruby:前:まえ}にたおして {ruby:急降下:きゅうこうか}]!" },
            ],
        ),
        zh: edit(
            2,
            &[
                Clause { picture: 1, more: 0, put: "把{stick}向左或向右推來轉彎！" },
                Clause { picture: 2, more: 0, put: "把{stick}向前推緊急下降！" },
            ],
        ),
        europe: Europe {
            fr: Some(edit(
                2,
                &[
                    Clause { picture: 1, more: 0, put: "Incline {stick} [vers la gauche ou la droite]\npour tourner!" },
                    Clause { picture: 2, more: 0, put: "Incline {stick} [vers l'avant] pour piquer!" },
                ],
            )),
            ..AS_AMERICA
        },
    },
    // Fluzzard's lessons in its first galaxy: level, turn, dive, slow down.
    Target {
        archive: "JungleGliderGalaxy.arc",
        file: "JungleGliderGalaxy.msbt",
        label: "GliBirdTutorial_Flow001",
        en: edit(1, &[Clause { picture: 1, more: 0, put: "[Let go] of {stick}!" }]),
        fr: edit(1, &[Clause { picture: 1, more: 1, put: "[Lâche] {stick} et vole\nà [plat]!" }]),
        es: edit(1, &[Clause { picture: 1, more: 0, put: "¡[Suelta] el {stick}!" }]),
        de: edit(1, &[Clause { picture: 1, more: 2, put: "[Lass] {stick} los! Flieg [waagerecht]! Eben!" }]),
        it: edit(1, &[Clause { picture: 1, more: 1, put: "[Lascia] {stick}! Vola [dritto]!" }]),
        ja: edit(1, &[Clause { picture: 1, more: 1, put: "{stick}から{ruby:手:て}を はなして!" }]),
        zh: edit(1, &[Clause { picture: 1, more: 1, put: "放開{stick}，\n維持水平飛行！" }]),
        europe: Europe { fr: Some(edit(1, &[Clause { picture: 1, more: 2, put: "[Lâche] {stick} et vole\nà [plat]! À plat!" }])), ..AS_AMERICA },
    },
    Target {
        archive: "JungleGliderGalaxy.arc",
        file: "JungleGliderGalaxy.msbt",
        label: "GliBirdTutorial_Flow003",
        en: edit(1, &[Picture(1, "{stick}")]),
        // With the clause after it, whose pronoun is the remote's gender.
        fr: edit(1, &[Clause { picture: 1, more: 1, put: "[incline] {stick} [vers la gauche]!" }]),
        es: edit(1, &[Picture(1, "{stick}")]),
        de: edit(1, &[Clause { picture: 1, more: 1, put: "neige {stick} [nach links]! Neigen!" }]),
        it: edit(1, &[Clause { picture: 1, more: 0, put: "inclina {stick} [verso sinistra]." }]),
        ja: edit(
            1,
            &[Clause {
                picture: 1,
                more: 1,
                put: "{ruby:左:ひだり}に{ruby:曲:ま}がるなら {ruby:基本姿勢:きほんしせい}から\n{stick}を [{ruby:左:ひだり}にたおして]! たおして!",
            }],
        ),
        zh: edit(1, &[Clause { picture: 1, more: 0, put: "把{stick}向左推！" }]),
        europe: Europe { fr: Some(edit(1, &[Clause { picture: 1, more: 0, put: "[incline] {stick} [vers la gauche]!" }])), ..AS_AMERICA },
    },
    Target {
        archive: "JungleGliderGalaxy.arc",
        file: "JungleGliderGalaxy.msbt",
        label: "GliBirdTutorial_Flow005",
        en: edit(1, &[Clause { picture: 1, more: 0, put: "Gently tilt {stick} [forward]\nto dive!" }]),
        fr: edit(1, &[Clause { picture: 1, more: 0, put: "incline doucement {stick}\n[vers l'avant] pour piquer." }]),
        es: edit(1, &[Clause { picture: 1, more: 0, put: "¡Inclina el {stick}\n[hacia adelante] para bajar\nen picada!" }]),
        de: edit(1, &[Clause { picture: 1, more: 2, put: "Neige {stick} sanft [nach vorn] für einen Sinkflug!" }]),
        it: edit(1, &[Clause { picture: 1, more: 0, put: "inclina {stick} delicatamente [in avanti]\nper una discesa in picchiata!" }]),
        ja: edit(1, &[Clause { picture: 1, more: 0, put: "{stick}を\nかるく かるく {ruby:前:まえ}にたおしたら {ruby:急降下:きゅうこうか}!" }]),
        zh: edit(1, &[Clause { picture: 1, more: 0, put: "把{stick}\n稍稍向前推就可以急速下降！" }]),
        europe: Europe {
            fr: Some(edit(1, &[Clause { picture: 1, more: 0, put: "incline doucement {stick}\n[vers l'avant] pour piquer!" }])),
            es: Some(edit(1, &[Clause { picture: 1, more: 0, put: "¡Inclina el {stick}\n[hacia adelante] para bajar\nen picado!" }])),
            ..AS_AMERICA
        },
    },
    Target {
        archive: "JungleGliderGalaxy.arc",
        file: "JungleGliderGalaxy.msbt",
        label: "GliBirdTutorial_Flow006",
        en: edit(1, &[Clause { picture: 1, more: 0, put: "tilt {stick} [back]!" }]),
        fr: edit(1, &[Clause { picture: 1, more: 0, put: "incline {stick}\n[vers toi]!" }]),
        es: edit(1, &[Clause { picture: 1, more: 0, put: "inclina el {stick} [hacia atrás]!" }]),
        de: edit(1, &[Clause { picture: 1, more: 1, put: "neige {stick} [nach hinten]!" }]),
        it: edit(1, &[Clause { picture: 1, more: 1, put: "inclina {stick} [indietro]! Indietro!" }]),
        ja: edit(1, &[Clause { picture: 1, more: 0, put: "スピード{ruby:落:お}とすなら\n{stick}を [{ruby:後:うし}ろ]に たおせば イイ!" }]),
        zh: edit(1, &[Clause { picture: 1, more: 0, put: "想減速就把{stick}往後拉。" }]),
        europe: AS_AMERICA,
    },
    // On Starship Mario: a tip for diving with Fluzzard.
    Target {
        archive: "MarioFaceShipZone.arc",
        file: "MarioFaceShipZone.msbt",
        label: "Pichan000_Flow000",
        en: edit(1, &[Clause { picture: 1, more: 0, put: "Tilt {stick} [forward] to dive!" }]),
        fr: edit(1, &[Clause { picture: 1, more: 0, put: "Incline {stick} [vers l'avant] pour piquer!" }]),
        es: edit(1, &[Clause { picture: 1, more: 0, put: "¡Inclina el {stick} [hacia adelante]\npara bajar en picada!" }]),
        de: edit(1, &[Clause { picture: 1, more: 1, put: "Neige {stick} [nach vorn], um zu sinken!" }]),
        it: edit(1, &[Clause { picture: 1, more: 0, put: "Inclina {stick} [in avanti]\nper scendere in picchiata!" }]),
        ja: edit(1, &[Clause { picture: 1, more: 0, put: "{stick}を[{ruby:前:まえ}]にたおして {ruby:急降下:きゅうこうか}!" }]),
        zh: edit(1, &[Clause { picture: 1, more: 0, put: "向前推{stick}緊急下降！" }]),
        europe: Europe {
            es: Some(edit(1, &[Clause { picture: 1, more: 0, put: "¡Inclina el {stick} [hacia adelante]\npara bajar en picado!" }])),
            ..AS_AMERICA
        },
    },
    // ---- The Star Ball (the stick rolls it as the remote's tilt did): hold still, then tilt
    // to roll.
    Target {
        archive: "SceneCommonMessage.arc",
        file: "Tamakoro.msbt",
        label: "TamakoroTutorial_Flow003",
        en: edit(1, &[Clause { picture: 1, more: 0, put: "Now [let go] of {stick},\nlike this." }]),
        fr: edit(1, &[Clause { picture: 1, more: 0, put: "[lâchez] {stick}," }]),
        es: edit(1, &[Clause { picture: 1, more: 0, put: "[suelta] el {stick}," }]),
        de: edit(1, &[Clause { picture: 1, more: 0, put: "Lass nun {stick} [los]." }]),
        it: edit(1, &[Clause { picture: 1, more: 0, put: "Ora [lascia] {stick},\ncome mostrato sullo schermo." }]),
        ja: edit(1, &[Tail { picture: 1, put: "じゃ {stick}から{ruby:手:て}を はなしてみろ" }]),
        zh: edit(1, &[Clause { picture: 1, more: 0, put: "放開{stick}。" }]),
        europe: Europe { fr: Some(edit(1, &[Clause { picture: 1, more: 0, put: "[lâche] {stick}, comme ça." }])), ..AS_AMERICA },
    },
    Target {
        archive: "SceneCommonMessage.arc",
        file: "Tamakoro.msbt",
        label: "TamakoroTutorial_Flow005",
        en: edit(1, &[Picture(1, "{stick}")]),
        fr: edit(1, &[Picture(1, "{stick}")]),
        // The remote's name beside its picture.
        es: edit(1, &[Picture(1, "{stick}"), Name(1, "")]),
        de: edit(1, &[Text(1, "die {remote} Wii-Fernbedienung", "{stick}")]),
        it: edit(1, &[Text(1, "il telecomando Wii {remote}", "{stick}")]),
        ja: edit(1, &[Picture(1, "{stick}"), Name(1, "")]),
        zh: edit(1, &[Picture(1, "{stick}"), Name(1, "")]),
        europe: Europe {
            fr: Some(edit(1, &[PictureAndWordBefore(1, "{stick}")])),
            es: Some(edit(1, &[Picture(1, "{stick}")])),
            ..AS_AMERICA
        },
    },
    // ---- The pointer: on Starship Mario, where a Luma first shows it, and in the castle's
    // courtyard.
    Target {
        archive: "MarioFaceShipZone.arc",
        file: "MarioFaceShipZone.msbt",
        label: "Tico000",
        en: edit(1, &[Clause { picture: 1, more: 0, put: "Move the {cursor} cursor\nwith {pointer}!" }]),
        fr: edit(1, &[Clause { picture: 1, more: 0, put: "Déplace le curseur {cursor}\navec {pointer}!" }]),
        es: edit(1, &[Clause { picture: 1, more: 0, put: "¡Mueve el cursor {cursor}\ncon {pointer}!" }]),
        de: edit(1, &[Clause { picture: 1, more: 1, put: "Bewege den {cursor} Sternenzeiger\nmit {pointer}!" }]),
        it: edit(1, &[Clause { picture: 1, more: 0, put: "Muovi il Cursore Stella {cursor}\ncon {pointer}!" }]),
        ja: edit(1, &[Clause { picture: 1, more: 0, put: "{pointer}で{cursor}ポインターを\n{ruby:動:うご}かせます!" }]),
        zh: edit(1, &[Clause { picture: 1, more: 1, put: "用{pointer}移動{cursor}！" }]),
        europe: Europe { fr: Some(edit(1, &[Clause { picture: 1, more: 0, put: "Déplace le {cursor}\navec {pointer}!" }])), ..AS_AMERICA },
    },
    Target {
        archive: "PeachCastle2DZone.arc",
        file: "PeachCastle2DZone.msbt",
        label: "Kinopio004",
        en: edit(1, &[Clause { picture: 1, more: 0, put: "Move the cursor with {pointer} and..." }]),
        fr: edit(1, &[Clause { picture: 1, more: 0, put: "Déplace le curseur avec {pointer} et..." }]),
        es: edit(1, &[Clause { picture: 1, more: 0, put: "¡Mueve el cursor con {pointer}!" }]),
        de: edit(1, &[Clause { picture: 1, more: 0, put: "Bewege den Zeiger mit {pointer}..." }]),
        it: edit(1, &[Clause { picture: 1, more: 0, put: "Muovi il cursore con {pointer} e..." }]),
        ja: edit(1, &[Clause { picture: 1, more: 0, put: "{pointer}でポインターを{ruby:動:うご}かして・・・" }]),
        zh: edit(1, &[Clause { picture: 1, more: 0, put: "用{pointer}移動游標…" }]),
        europe: AS_AMERICA,
    },
    // The notice shown while the pointer is off the screen. Japan's and Asia's name the remote
    // in words alone.
    Target {
        archive: "LayoutMessage.arc",
        file: "Layout_PointerGuidance.msbt",
        label: "PointerGuidance_Frame1",
        en: edit(1, &[Picture(1, "{pointer}")]),
        fr: edit(1, &[Picture(1, "{pointer}")]),
        es: edit(1, &[PictureAndWordBefore(1, "{pointer}")]),
        de: edit(1, &[Clause { picture: 1, more: 0, put: "Zeige mit {pointer} auf den Bildschirm." }]),
        it: edit(1, &[Clause { picture: 1, more: 0, put: "Punta con {pointer} verso lo schermo." }]),
        ja: edit(0, &[Whole("{pointer}で画面をポイントしてください")]),
        zh: edit(0, &[Whole("請用{pointer}指向螢幕")]),
        europe: Europe { fr: Some(edit(1, &[PictureAndWordBefore(1, "{pointer}")])), ..AS_AMERICA },
    },
    // ---- A second player: the pause menu's pages on it, a Luma on Starship Mario, Starship
    // Mario's captain. Those of them that speak to that player show that player's buttons (see
    // `SECOND_PLAYER`); the others only change, when at all, for the shake's picture or the
    // remote's name beside it.
    Target {
        archive: "LayoutMessage.arc",
        file: "Layout_P2Manual.msbt",
        label: "2PGuidance001",
        en: edit(1, &[Name(1, "controller"), PictureAndWordBefore(1, "point")]),
        fr: edit(0, &[Name(1, "manettes")]),
        es: edit(2, &[Picture(1, "controles"), Picture(2, "control")]),
        de: edit(
            2,
            &[
                Text(1, "{remote} Wii-Fernbedienungen", "Controllern"),
                Text(1, "Richte die zweite {remote} auf den Bildschirm und drücke {pic:0}", "Drücke {pic:0} am zweiten Controller"),
            ],
        ),
        it: edit(
            2,
            &[
                Text(1, "telecomandi Wii {remote}", "controller"),
                Text(1, "punta {remote} verso lo schermo e premi {pic:0}", "premi {pic:0} sul secondo controller"),
            ],
        ),
        ja: edit(
            1,
            &[Text(1, "{remote}Wiiリモコン", "コントローラー"), Text(1, "2PのWiiリモコンを画面に向けて", "2Pのコントローラーで")],
        ),
        zh: edit(1, &[Text(1, "{remote}Wii遙控器", "控制器"), Text(1, "將2P的Wii遙控器對著螢幕後按", "使用2P的控制器按")]),
        europe: Europe {
            fr: Some(edit(2, &[Text(1, "télécommandes Wii {remote}", "manettes"), Picture(2, "manette")])),
            es: Some(edit(1, &[Text(1, "mandos de Wii", "mandos"), Picture(1, "mando")])),
            ..AS_AMERICA
        },
    },
    Target { archive: "LayoutMessage.arc", file: "Layout_P2Manual.msbt", label: "2PGuidance002", ..NONE },
    Target { archive: "LayoutMessage.arc", file: "Layout_P2Manual.msbt", label: "2PGuidance003", ..NONE },
    // The remote's picture is the shake's.
    Target {
        archive: "LayoutMessage.arc",
        file: "Layout_P2Manual.msbt",
        label: "2PGuidance004",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target { archive: "LayoutMessage.arc", file: "Layout_P2Manual.msbt", label: "2PGuidance005", ..NONE },
    // The guide shown as the second player joins; the remote's picture is the shake's.
    Target {
        archive: "LayoutMessage.arc",
        file: "Layout_SupportPlayGuidance.msbt",
        label: "SupportPlayGuidance_Text",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ..ONE
    },
    Target {
        archive: "MarioFaceShipZone.arc",
        file: "MarioFaceShipZone.msbt",
        label: "Tico061",
        // The second picture is the spin's.
        // The full label makes the English co-op prompt split a word mid-line (#13).
        en: edit(2, &[Picture(1, "pad")]),
        fr: edit(2, &[Picture(1, "manette")]),
        es: edit(2, &[Picture(1, "control")]),
        de: edit(2, &[Text(1, "einer zweiten {remote} Wii-Fernbedienung", "einem zweiten Controller")]),
        it: edit(2, &[Picture(1, "controller")]),
        ja: edit(2, &[Text(1, "{remote}Wiiリモコン", "コントローラー"), Name(2, "")]),
        zh: edit(2, &[Text(1, "{remote}Wii遙控器", "控制器"), Name(2, "")]),
        europe: Europe { es: Some(edit(2, &[Picture(1, "mando")])), ..AS_AMERICA },
    },
    Target {
        archive: "SceneCommonMessage.arc",
        file: "Meister.msbt",
        label: "Meister_10EventTalk_Flow000",
        // The full label makes the English co-op prompt split a word mid-line (#13).
        en: edit(1, &[Picture(1, "pad")]),
        fr: edit(1, &[Picture(1, "manette")]),
        es: edit(1, &[Picture(1, "control")]),
        de: edit(1, &[Text(1, "einer weiteren {remote} Wii-Fernbedienung", "einem weiteren Controller")]),
        it: edit(1, &[Text(1, "telecomando Wii {remote}", "controller")]),
        ja: edit(1, &[Text(1, "{remote}Wiiリモコン", "コントローラー")]),
        zh: edit(1, &[Text(1, "{remote}Wii遙控器", "控制器")]),
        europe: Europe { es: Some(edit(1, &[Picture(1, "mando")])), ..AS_AMERICA },
    },
    // ---- The captain's warning that the batteries are low, and the picture that goes with it.
    Target {
        archive: "SceneCommonMessage.arc",
        file: "MeisterTalk.msbt",
        label: "Meister_PriorityTalkBatteryEmpty_Flow000",
        en: edit(1, &[Picture(1, "controller's")]),
        fr: edit(1, &[Picture(1, "ta manette")]),
        es: edit(1, &[Picture(1, "control")]),
        de: edit(1, &[Text(1, "deiner {remote} Wii-Fernbedienung", "deines Controllers")]),
        it: edit(1, &[Text(1, "telecomando Wii {remote}", "controller")]),
        ja: edit(1, &[Text(1, "{remote}Wiiリモコン", "コントローラー")]),
        zh: edit(1, &[Text(1, "{remote}Wii遙控器", "控制器")]),
        europe: Europe {
            fr: Some(edit(1, &[Picture(1, "manette")])),
            es: Some(edit(1, &[Picture(1, "mando")])),
            ..AS_AMERICA
        },
    },
    Target {
        archive: "SceneCommonMessage.arc",
        file: "MeisterTalk.msbt",
        label: "Meister_PriorityTalkBatteryEmpty_Flow001",
        en: edit(1, &[Picture(1, "{pad}")]),
        fr: edit(1, &[Picture(1, "{pad}")]),
        es: edit(1, &[Picture(1, "{pad}")]),
        de: edit(1, &[Picture(1, "{pad}")]),
        it: edit(1, &[Picture(1, "{pad}")]),
        ja: edit(1, &[Picture(1, "{pad}")]),
        zh: edit(1, &[Picture(1, "{pad}")]),
        europe: AS_AMERICA,
    },
    // ---- The notices of a remote that has stopped answering.
    Target {
        archive: "SystemMessage.arc",
        file: "GuideLine.msbt",
        label: "CONT_10",
        en: edit(0, &[Name(1, "controller"), NunchukStick(1, "{stick}")]),
        fr: edit(0, &[Name(1, ""), NunchukStick(1, "{stick}")]),
        es: edit(0, &[Name(1, "control"), NunchukStick(1, "{stick}")]),
        de: edit(
            1,
            &[Text(1, "zur {remote} Wii-Fernbedienung", "zum Controller"), Text(1, "den {stick} Control Stick des {pad} Nunchuks", "{stick}")],
        ),
        it: edit(
            0,
            &[
                Text(1, "il telecomando Wii", "il controller"),
                Text(1, "il pulsante A", "{pic:0}"),
                Text(1, "il Control Stick del Nunchuk", "{stick}"),
            ],
        ),
        ja: edit(0, &[Name(1, "コントローラー"), Text(1, "ヌンチャクの\nコントロールスティック", "{stick}")]),
        zh: edit(0, &[Name(1, "控制器"), Text(1, "雙節棍控制器的操控搖桿", "{stick}")]),
        europe: Europe {
            fr: Some(edit(0, &[Name(1, "manette"), NunchukStick(1, "{stick}")])),
            es: Some(edit(0, &[Name(1, "mando"), NunchukStick(1, "{stick}")])),
            ..AS_AMERICA
        },
    },
    Target {
        archive: "SystemMessage.arc",
        file: "GuideLine.msbt",
        label: "CONT_10_2",
        en: edit(0, &[Name(1, "controller"), NunchukStick(1, "{stick}")]),
        fr: edit(0, &[Name(1, ""), NunchukStick(1, "{stick}")]),
        es: edit(0, &[Name(1, "control"), NunchukStick(1, "{stick}")]),
        de: edit(
            1,
            &[Text(1, "zur {remote} Wii-Fernbedienung", "zum Controller"), Text(1, "den {stick} Control Stick des {pad} Nunchuks", "{stick}")],
        ),
        it: edit(
            0,
            &[
                Text(1, "il telecomando Wii", "il controller"),
                Text(1, "il pulsante A", "{pic:0}"),
                Text(1, "il Control Stick del Nunchuk", "{stick}"),
            ],
        ),
        ja: edit(0, &[Name(1, "コントローラー"), Text(1, "ヌンチャクのコントロールスティック", "{stick}")]),
        zh: edit(0, &[Name(1, "控制器"), Text(1, "雙節棍控制器的\n操控搖桿", "{stick}")]),
        europe: Europe {
            fr: Some(edit(0, &[Name(1, "manette"), NunchukStick(1, "{stick}")])),
            es: Some(edit(0, &[Name(1, "mando"), NunchukStick(1, "{stick}")])),
            ..AS_AMERICA
        },
    },
    // The notice that the Nunchuk is not connected: the port's remote always has one.
    Target { archive: "SystemMessage.arc", file: "GuideLine.msbt", label: "CONT_01", de: same(1), ..NONE },
    // ---- Rock Mario: shake, beside the remote's name where the game has it. English shakes
    // the picture without an article, as everywhere else in the game; Spanish keeps its
    // article, as it does elsewhere; German keeps "die", as it does elsewhere.
    Target {
        archive: "SystemMessage.arc",
        file: "InformationMessage.msbt",
        label: "InformationObserverRock",
        en: edit(1, &[Name(1, ""), WordBeforePicture(1, "")]),
        fr: edit(1, &[NameAndWordBefore(1, "")]),
        es: edit(1, &[Name(1, "")]),
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        // Europe's French and Spanish do not name it.
        europe: Europe { fr: Some(same(1)), es: Some(same(1)), ..AS_AMERICA },
    },
    // ---- The same, in the messages that tell what shaking does: German, Italian, Japanese and
    // Chinese name the remote beside its picture in many more than America's languages do.
    Target {
        archive: "SystemMessage.arc",
        file: "InformationMessage.msbt",
        label: "InformationObserverCloud",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ..ONE
    },
    Target {
        archive: "SystemMessage.arc",
        file: "InformationMessage.msbt",
        label: "InformationObserverDrill",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "SystemMessage.arc",
        file: "InformationMessage.msbt",
        label: "InformationObserverFire",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ..ONE
    },
    Target {
        archive: "SystemMessage.arc",
        file: "InformationMessage.msbt",
        label: "InformationObserverTeresa",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "DrumBombMazeZone.arc",
        file: "DrumBombMazeZone.msbt",
        label: "Tico000_Flow000",
        de: edit(1, &[Name(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "HoleSphere3Zone.arc",
        file: "HoleSphere3Zone.msbt",
        label: "DreamerEnd003",
        de: edit(1, &[Name(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "HoleSphere3Zone.arc",
        file: "HoleSphere3Zone.msbt",
        label: "Tico002_Flow003",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: same(0),
        zh: same(0),
        ..ONE
    },
    Target {
        archive: "HoneyBeeClimbEasyZone.arc",
        file: "HoneyBeeClimbEasyZone.msbt",
        label: "HoneyBee011",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "MarioFaceShipZone.arc",
        file: "MarioFaceShipZone.msbt",
        label: "Penguin000",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "MarioFaceShipZone.arc",
        file: "MarioFaceShipZone.msbt",
        label: "Rabbit001",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "MarioFaceShipZone.arc",
        file: "MarioFaceShipZone.msbt",
        label: "Tico050_Flow001",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: same(0),
        zh: same(0),
        ..ONE
    },
    Target {
        archive: "ObakeTowerPlanetZone.arc",
        file: "ObakeTowerPlanetZone.msbt",
        label: "SignBoard002_Flow001",
        de: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "PeachCastle2DTicoMeetsZone.arc",
        file: "PeachCastle2DTicoMeetsZone.msbt",
        label: "StoryBook008",
        de: edit(1, &[Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ..ONE
    },
    // Where it is "your" remote that is shaken: the shake's picture, with no "your".
    Target {
        archive: "PeachCastleTown3DZone.arc",
        file: "PeachCastleTown3DZone.msbt",
        label: "SuperSpinDriver000",
        en: edit(1, &[WordBeforePicture(1, "")]),
        de: edit(1, &[Text(1, "deine", "die"), Name(1, "")]),
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ja: edit(1, &[Name(1, "")]),
        zh: edit(1, &[Name(1, "")]),
        ..ONE
    },
    Target {
        archive: "IslandFleetGalaxy.arc",
        file: "IslandFleetGalaxy.msbt",
        label: "SuperSpinDriver000",
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ..ONE
    },
    Target {
        archive: "BigTreePlanetWideZone.arc",
        file: "BigTreePlanetWideZone.msbt",
        label: "SignBoard002",
        it: edit(1, &[NameAndWordBefore(1, "")]),
        ..ONE
    },
    // ---- The Nunchuk's name beside its picture (painted as the controller itself), in the
    // signs that tell how to reset the camera, to get off Yoshi and to steer a stomp: the word
    // goes, the picture and what is pressed stay.
    Target {
        archive: "GoroMarioHomeZone.arc",
        file: "GoroMarioHomeZone.msbt",
        label: "SignBoard002",
        de: edit(0, &[Text(1, "Nunchuk", "")]),
        it: edit(0, &[Text(1, "Nunchuk", "")]),
        ja: edit(0, &[Text(1, "ヌンチャク", "")]),
        zh: edit(0, &[Text(1, "雙節棍控制器", "")]),
        ..NONE
    },
    Target {
        archive: "MokumokuValleyGalaxy.arc",
        file: "MokumokuValleyGalaxy.msbt",
        label: "SignBoard001",
        it: edit(0, &[Text(1, "Nunchuk", "")]),
        ja: edit(0, &[Text(1, "ヌンチャク", "")]),
        zh: edit(0, &[Text(1, "雙節棍控制器", "")]),
        ..NONE
    },
    Target {
        archive: "MokumokuValleyGalaxy.arc",
        file: "MokumokuValleyGalaxy.msbt",
        label: "SignBoard002",
        ja: edit(0, &[Text(1, "ヌンチャクの", "")]),
        zh: edit(0, &[Text(1, "雙節棍控制器的", "")]),
        ..NONE
    },
    Target {
        archive: "YoshiHomeAPlanetZone.arc",
        file: "YoshiHomeAPlanetZone.msbt",
        label: "SignBoard005",
        de: edit(0, &[Text(1, "Nunchuk", "")]),
        it: edit(0, &[Text(1, "Nunchuk", "")]),
        ja: edit(0, &[Text(1, "ヌンチャク", "")]),
        zh: edit(0, &[Text(1, "雙節棍控制器", "")]),
        europe: Europe { fr: Some(edit(0, &[Text(1, "le Nunchuk", "")])), ..AS_AMERICA },
        ..NONE
    },
    Target {
        archive: "MarioFaceShipZone.arc",
        file: "MarioFaceShipZone.msbt",
        label: "SignBoard011",
        de: edit(0, &[Text(1, "Nunchuk", "")]),
        ja: edit(0, &[Text(1, "ヌンチャク", "")]),
        ..NONE
    },
];
