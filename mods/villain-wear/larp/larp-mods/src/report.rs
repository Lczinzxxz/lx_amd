//! What [`load`](crate::resolve::load) found, for the player: for every mod
//! one status, and for every piece whether it is used, which piece of which
//! mod beat it, or why it was left out. [`Report::sentences`] gives it in
//! words; [`Report::to_toml`] gives a copy other tools can read.

use crate::manifest::{FORMAT, ModId};
use crate::quoted;

/// Everything `load` found: notes on the folder and the mods, then one row
/// for each mod, top to bottom as they are applied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub notes: Vec<String>,
    pub mods: Vec<ModReport>,
}

/// One mod file, or one folder, of the mods folder, or one entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModReport {
    /// The mod's id, when it is known.
    pub id: Option<ModId>,
    /// The bare name of the file or folder.
    pub file: String,
    /// The manifest's `name` when the mod opened; for a project, its built
    /// mod's, else its project file's; else the file's name.
    pub name: String,
    /// Whether the player's list places this row.
    pub listed: bool,
    pub status: ModStatus,
    /// The fingerprint of the check, for a mod that was checked.
    pub fit: Option<String>,
    /// The game files the mod says it was made for (its manifest's
    /// `made_for`), when it opened.
    pub made_for: Vec<String>,
    /// The mod's pieces that were worked out, in the index's order.
    pub pieces: Vec<PieceReport>,
    /// For a row that is a project (an entry of the mods folder holding
    /// `larp-project.toml`, or a list entry naming one), what its builds
    /// say.
    pub project: Option<ProjectRow>,
}

/// What the builds of a project say, for its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectRow {
    /// The last build failed, the player chose to use the earlier build
    /// that worked, and that build takes part (it is not switched off, nor
    /// held back for an answer).
    pub earlier_build: bool,
    /// When the build that is there was made, in seconds since 1970, when
    /// it is known.
    pub built_at: Option<u64>,
    /// For a project the list names whose `larp-project.toml` is refused,
    /// or cannot be read: what the reader said of it, one sentence or more.
    /// Such a project stands for the entry's id as a project whose build
    /// failed.
    pub project_file: Option<String>,
}

/// One piece of a mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceReport {
    pub name: String,
    pub label: String,
    pub status: PieceStatus,
}

/// What became of a mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModStatus {
    /// Every piece is used.
    Used,
    /// Some pieces are used.
    UsedInPart,
    /// No piece is used.
    DoingNothing,
    /// The list switches it off.
    SwitchedOff,
    /// It was made for other game files and the player has not answered
    /// for this check.
    WaitingForAnswer,
    /// It was made for other game files and the player chose to leave it off.
    AnsweredOff,
    /// It could not be opened, or it breaks a rule of an extension the
    /// loader has ([`check::Extension::accept`](crate::check::Extension::accept));
    /// the sentence says why.
    Refused(String),
    /// A folder in the earlier trial format.
    EarlierFormat,
    /// The file named holds a newer version of the same mod.
    OlderVersion(String),
    /// The file named holds the same mod and version.
    SameAs(String),
    /// The list names this file for another mod; the string is the name of
    /// the mod the file holds.
    HoldsAnother(String),
    /// The list names it, but the folder does not hold it.
    Missing,
    /// A project with no build: it is not used.
    NotBuilt,
    /// A project whose last build failed, with no build used in its place;
    /// `waiting` while the player has not chosen what to do.
    DidNotBuild { waiting: bool },
    /// A mod file kept off because a project of the same id is in the mods
    /// folder, which is used for that mod in its place, built or not; the
    /// string is the project's name in the mods folder.
    SetAside(String),
}

/// What became of a piece.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PieceStatus {
    Used,
    /// A piece of a mod lower in the list changes the same thing, or holds
    /// it (an edit that claims bytes and changes none, standard section
    /// 7.4): `piece` is that piece's name and `piece_label` its label;
    /// `intended` when either mod's `overlaps` names the other;
    /// `holds_only` when every claim of that piece on the shared bytes is a
    /// hold, so it uses them as the game has them.
    BeatenBy {
        mod_id: ModId,
        mod_name: String,
        piece: String,
        piece_label: String,
        intended: bool,
        holds_only: bool,
    },
    /// Made for other game files; the sentence says why.
    OtherFiles(String),
    /// Left out: it needs the capability named here, which the loader
    /// lacks (the first of the piece's `needs` it lacks), maybe an
    /// extension's name. Never "other files".
    Lacks(String),
}

impl Report {
    /// The report in sentences, one a line: a first line saying the list's
    /// direction when there is any row, the rows top to bottom, then the
    /// notes. Text a mod gives is shown without control characters, so a
    /// mod cannot add lines of its own, and every name, label and file name
    /// stands in quotation marks ([`in_quotes`]), so none can imitate the
    /// report's own words.
    pub fn sentences(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.mods.is_empty() {
            out.push("Mods, top to bottom; lower wins.".to_owned());
        }
        for row in &self.mods {
            row.sentences(&mut out);
        }
        out.extend(self.notes.iter().map(|note| clean(note)));
        out
    }

    /// Whether something needs the player: a mod waits for their answer,
    /// or a project did not build and they have not chosen what to do.
    pub fn needs_player(&self) -> bool {
        self.mods.iter().any(|row| {
            matches!(
                row.status,
                ModStatus::WaitingForAnswer | ModStatus::DidNotBuild { waiting: true }
            )
        })
    }

    /// A copy of the report as TOML, for other tools: `format`, `notes`,
    /// then a `[[mod]]` table for each row, top to bottom, each followed by
    /// a `[[mod.piece]]` table for each of its pieces. A row that is a
    /// project says `project = true`, `earlier_build = true` when an
    /// earlier build is used, and `project_file` with what the reader said
    /// when the list names it and its project file cannot be used.
    pub fn to_toml(&self) -> String {
        let notes: Vec<String> = self.notes.iter().map(|note| quoted(note)).collect();
        let mut out = format!("format = {FORMAT}\nnotes = [{}]\n", notes.join(", "));
        for row in &self.mods {
            out.push_str("\n[[mod]]\n");
            if let Some(id) = &row.id {
                out.push_str(&format!("id = {}\n", quoted(id.as_str())));
            }
            out.push_str(&format!(
                "file = {}\nname = {}\nlisted = {}\nstatus = \"{}\"\n",
                quoted(&row.file),
                quoted(&row.name),
                row.listed,
                row.status.word()
            ));
            if let Some(detail) = row.status.detail() {
                out.push_str(&format!("detail = {}\n", quoted(detail)));
            }
            if let Some(fit) = &row.fit {
                out.push_str(&format!("fit = {}\n", quoted(fit)));
            }
            if let Some(project) = &row.project {
                out.push_str("project = true\n");
                if project.earlier_build {
                    out.push_str("earlier_build = true\n");
                }
                if let Some(why) = &project.project_file {
                    out.push_str(&format!("project_file = {}\n", quoted(why)));
                }
            }
            for piece in &row.pieces {
                out.push_str(&format!(
                    "\n[[mod.piece]]\nname = {}\nlabel = {}\n",
                    quoted(&piece.name),
                    quoted(&piece.label)
                ));
                match &piece.status {
                    PieceStatus::Used => out.push_str("status = \"used\"\n"),
                    PieceStatus::BeatenBy {
                        mod_id,
                        piece,
                        intended,
                        ..
                    } => out.push_str(&format!(
                        "status = \"beaten\"\nby_mod = {}\nby_piece = {}\nintended = {intended}\n",
                        quoted(mod_id.as_str()),
                        quoted(piece)
                    )),
                    PieceStatus::OtherFiles(why) => out.push_str(&format!(
                        "status = \"other-files\"\nwhy = {}\n",
                        quoted(why)
                    )),
                    PieceStatus::Lacks(name) => {
                        out.push_str(&format!("status = \"lacks\"\nlacks = {}\n", quoted(name)))
                    }
                }
            }
        }
        out
    }
}

impl ModReport {
    /// The row's sentences: its status, then for a mod that is used in part
    /// or does nothing, one line for each piece not used. A project's row
    /// that speaks of its mod says it is a mod project.
    fn sentences(&self, out: &mut Vec<String>) {
        let file = in_quotes(&self.file);
        let name = match self.project {
            Some(_) => format!("{} (a mod project)", in_quotes(&self.name)),
            None => in_quotes(&self.name),
        };
        // For a project the list names whose project file cannot be used:
        // what the reader said of it, after the status's own sentence.
        let project_file = self
            .project
            .as_ref()
            .and_then(|p| p.project_file.as_deref());
        let mut first = match &self.status {
            ModStatus::Used => format!("{name}: used."),
            ModStatus::UsedInPart => format!("{name}: used in part."),
            ModStatus::DoingNothing => {
                let all = |status: fn(&PieceStatus) -> bool| {
                    self.pieces.iter().all(|piece| status(&piece.status))
                };
                if all(|status| matches!(status, PieceStatus::BeatenBy { .. })) {
                    format!(
                        "{name}: doing nothing, because every piece it changes is taken by a mod \
                         lower in your list."
                    )
                } else if all(|status| matches!(status, PieceStatus::OtherFiles(_))) {
                    format!(
                        "{name}: doing nothing, because none of its pieces fit your game files."
                    )
                } else if all(|status| matches!(status, PieceStatus::Lacks(_))) {
                    format!(
                        "{name}: doing nothing, because this loader cannot do what its pieces need."
                    )
                } else {
                    format!("{name}: doing nothing; none of its pieces is used.")
                }
            }
            ModStatus::SwitchedOff => format!("{name}: switched off in your list."),
            ModStatus::WaitingForAnswer => {
                let made_for = match self.made_for.is_empty() {
                    true => "other game files".to_owned(),
                    false => {
                        let items: Vec<String> =
                            self.made_for.iter().map(|item| in_quotes(item)).collect();
                        items.join(", ")
                    }
                };
                let pieces: Vec<String> = self
                    .pieces
                    .iter()
                    .filter(|piece| matches!(piece.status, PieceStatus::OtherFiles(_)))
                    .map(|piece| in_quotes(&piece.label))
                    .collect();
                // No line to paste: this sentence holds the mod's own text,
                // so the mods window and the command are only named; a tool
                // that prints a line to paste prints it alone on its own
                // line.
                format!(
                    "{name}: off until you decide. It was made for {made_for} and some of your \
                     game files differ ({}). Decide in the mods window, or with the command \
                     larp-mods answer: use the pieces that still fit, or leave it off.",
                    pieces.join(", ")
                )
            }
            ModStatus::AnsweredOff => {
                format!("{name}: off, as you chose, because it was made for other game files.")
            }
            ModStatus::Refused(why) => format!("{file}: not used. {}", clean(why)),
            ModStatus::EarlierFormat => format!(
                "{file}: this mod is in the earlier trial format; rebuild it from its project."
            ),
            ModStatus::OlderVersion(other) => format!(
                "{file}: not used, because {} holds a newer version of the same mod.",
                in_quotes(other)
            ),
            ModStatus::SameAs(other) if self.project.is_some() => format!(
                "{file}: not used, because {} is also a project of this mod and comes before it \
                 by name; take one of them out of your mods folder.",
                in_quotes(other)
            ),
            ModStatus::SameAs(other) => format!(
                "{file}: not used, because {} is the same mod and version; remove one of them.",
                in_quotes(other)
            ),
            ModStatus::HoldsAnother(other) => {
                let expected = match &self.id {
                    Some(id) => id.as_str(),
                    None => "that mod",
                };
                let what = match self.project {
                    Some(_) => "project",
                    None => "file",
                };
                format!(
                    "{file}: your list expects another mod in this {what}; it holds {}. If you no \
                     longer want {expected}, take it out of order.toml; otherwise put its {what} \
                     back.",
                    in_quotes(other)
                )
            }
            ModStatus::Missing => format!("{file}: named in your list but not in the folder."),
            ModStatus::NotBuilt => {
                format!("{name}: not used, because this version of LARP does not build projects.")
            }
            ModStatus::DidNotBuild { waiting: true } if project_file.is_some() => format!(
                "{name}: did not build, so it is not used until you decide. The mod window asks \
                 what to do."
            ),
            ModStatus::DidNotBuild { waiting: true } => format!(
                "{name}: did not build, so it is not used until you decide. The mod window shows \
                 what the builder said and asks what to do."
            ),
            ModStatus::DidNotBuild { waiting: false } => {
                format!("{name}: did not build, so it is not used, as you chose.")
            }
            ModStatus::SetAside(project) => format!(
                "{file}: off while its project {} is in your mods folder. Take the project out \
                 to use this file.",
                in_quotes(project)
            ),
        };
        let applied = matches!(
            self.status,
            ModStatus::Used | ModStatus::UsedInPart | ModStatus::DoingNothing
        );
        let earlier = self.project.as_ref().is_some_and(|p| p.earlier_build);
        if earlier && applied {
            first.push_str(" Its last build failed, so an earlier build is used.");
        }
        if applied && !self.listed {
            first.push_str(
                " It is not in your list yet, so it counts as below every mod in your list.",
            );
        }
        if let Some(why) = project_file {
            first.push(' ');
            first.push_str(&clean(why));
        }
        out.push(first);
        if !matches!(self.status, ModStatus::UsedInPart | ModStatus::DoingNothing) {
            return;
        }
        for piece in &self.pieces {
            let label = in_quotes(&piece.label);
            match &piece.status {
                PieceStatus::Used => {}
                PieceStatus::BeatenBy {
                    mod_name,
                    piece_label,
                    intended,
                    holds_only,
                    ..
                } => out.push(format!(
                    "  its {label} is not used: {} is lower in your list and {}.{}",
                    in_quotes(mod_name),
                    match holds_only {
                        true => format!(
                            "uses the same bytes ({}), as the game has them",
                            in_quotes(piece_label)
                        ),
                        false => format!("changes the same thing ({})", in_quotes(piece_label)),
                    },
                    match intended {
                        true => " This is expected: the mods say they are meant to overlap.",
                        false => "",
                    }
                )),
                PieceStatus::OtherFiles(why) => out.push(format!(
                    "  its {label} is left out: it was made for other game files ({}).",
                    trimmed(why)
                )),
                PieceStatus::Lacks(need) => out.push(format!(
                    "  its {label} is left out: it needs {}, which this loader does not have.",
                    in_quotes(need)
                )),
            }
        }
    }
}

impl ModStatus {
    /// The status's word in the TOML copy.
    fn word(&self) -> &'static str {
        match self {
            ModStatus::Used => "used",
            ModStatus::UsedInPart => "used-in-part",
            ModStatus::DoingNothing => "doing-nothing",
            ModStatus::SwitchedOff => "switched-off",
            ModStatus::WaitingForAnswer => "waiting-for-answer",
            ModStatus::AnsweredOff => "answered-off",
            ModStatus::Refused(_) => "refused",
            ModStatus::EarlierFormat => "earlier-format",
            ModStatus::OlderVersion(_) => "older-version",
            ModStatus::SameAs(_) => "same-as",
            ModStatus::HoldsAnother(_) => "holds-another",
            ModStatus::Missing => "missing",
            ModStatus::NotBuilt => "not-built",
            ModStatus::DidNotBuild { .. } => "did-not-build",
            ModStatus::SetAside(_) => "set-aside",
        }
    }

    /// The text the status carries, if any.
    fn detail(&self) -> Option<&str> {
        match self {
            ModStatus::Refused(text)
            | ModStatus::OlderVersion(text)
            | ModStatus::SameAs(text)
            | ModStatus::HoldsAnother(text)
            | ModStatus::SetAside(text) => Some(text),
            _ => None,
        }
    }
}

/// Why a loader switched a used piece off during play, for the rest of the
/// run (standard, sections 9.2 and 10.4). More reasons may come, so a
/// loader's `match` needs an arm for the others.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Off {
    /// A chunk it changes no longer holds the bytes the check found.
    ChangedBytes,
    /// A file with a chunk it changes, not appended, ends before that
    /// chunk.
    FileEnds,
    /// The title asked for a request it grows at the game's own size.
    AskedAtGameSize,
    /// A file it appends to is no longer the length it was made for.
    AppendedLength,
    /// The bytes of a chunk it appends, which an extension makes, could not
    /// be made; the string says why.
    NotMade(String),
    /// A chunk it changes failed the test its extension puts later than the
    /// start; the string says why.
    LateTest(String),
    /// The loader's hook for an extension its pieces need could not be
    /// placed at the start, so its pieces are off; the string says why.
    HookNotPlaced(String),
}

/// The player's sentence for the piece `piece` of the mod `mod_name`,
/// switched off during play for the reason `why`: both names in quotation
/// marks ([`in_quotes`]), and the reason a loader gives without control
/// characters, so the sentence stays one line.
pub fn switched_off(mod_name: &str, piece: &str, why: &Off) -> String {
    let because = match why {
        Off::ChangedBytes => "a game file it changes is not as it was when the mods were checked, \
                              so the file changed after the check"
            .to_owned(),
        Off::FileEnds => "a game file it changes now ends before the part it changes, so the \
                          file changed after the check"
            .to_owned(),
        Off::AskedAtGameSize => {
            "the game asked for a part it makes longer at the game's own size".to_owned()
        }
        Off::AppendedLength => "a game file it adds to is not the length it was made for, so \
                                the file changed after the check"
            .to_owned(),
        Off::NotMade(reason) => {
            format!("the bytes it adds could not be made ({})", trimmed(reason))
        }
        Off::LateTest(reason) => format!(
            "a part it changes failed its extension's test during play ({})",
            trimmed(reason)
        ),
        Off::HookNotPlaced(reason) => format!(
            "what the loader needs for it could not be put in place when the game started ({})",
            trimmed(reason)
        ),
    };
    format!(
        "{}: its {} is switched off for the rest of this run, because {because}.",
        in_quotes(mod_name),
        in_quotes(piece)
    )
}

/// A reason a loader or a check gives, to be said inside brackets: without
/// control characters ([`clean`]), then without the spaces and full stops
/// that end it, so "x.\n" is said "(x)".
fn trimmed(reason: &str) -> String {
    clean(reason).trim_end().trim_end_matches('.').to_owned()
}

/// `text` in quotation marks, as a report shows a name, a label or a file
/// name: without control characters or line and paragraph separators, and
/// with each quotation mark inside it written as an apostrophe, so that what
/// a mod gives can neither add lines nor close the quotation and go on in
/// words that look like the report's own.
pub fn in_quotes(text: &str) -> String {
    format!("\"{}\"", clean(text).replace('"', "'"))
}

/// `text` without control characters or line and paragraph separators, and
/// without the characters that turn the direction of a line
/// ([`turns_direction`]), so that text a mod or a path gives stays on the
/// line it is quoted in and cannot make the words around it read in another
/// order. The loader, the window and the command all show text through it.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|&c| {
            !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}') && !turns_direction(c)
        })
        .collect()
}

/// Whether `c` turns the direction of a line: the embeddings and overrides
/// U+202A to U+202E, the isolates U+2066 to U+2069, and the marks U+200E,
/// U+200F and U+061C.
fn turns_direction(c: char) -> bool {
    matches!(
        c,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_takes_out_line_breaks_and_what_turns_a_line_s_direction() {
        assert_eq!(clean("a\nb\u{2028}c\u{2029}d\te"), "abcde");
        let turns: String = ('\u{202a}'..='\u{202e}')
            .chain('\u{2066}'..='\u{2069}')
            .chain(['\u{200e}', '\u{200f}', '\u{061c}'])
            .collect();
        assert_eq!(turns.chars().count(), 12);
        assert_eq!(clean(&format!("Kit{turns}fox")), "Kitfox");
        assert_eq!(in_quotes("\u{202e}xof\""), "\"xof'\"");
    }

    #[test]
    fn a_report_needs_the_player_only_when_a_mod_waits_for_an_answer() {
        let row = |status| ModReport {
            id: None,
            file: "a.larp".into(),
            name: "A".into(),
            listed: true,
            status,
            fit: None,
            made_for: vec![],
            pieces: vec![],
            project: None,
        };
        for status in [
            ModStatus::Used,
            ModStatus::SwitchedOff,
            ModStatus::AnsweredOff,
            ModStatus::Refused("x".into()),
            ModStatus::Missing,
            ModStatus::NotBuilt,
            ModStatus::DidNotBuild { waiting: false },
            ModStatus::SetAside("suit-work".into()),
        ] {
            assert!(
                !Report {
                    notes: vec![],
                    mods: vec![row(status)]
                }
                .needs_player()
            );
        }
        let report = Report {
            notes: vec![],
            mods: vec![row(ModStatus::Used), row(ModStatus::WaitingForAnswer)],
        };
        assert!(report.needs_player());
        assert!(!Report::default().needs_player());
        let report = Report {
            notes: vec![],
            mods: vec![row(ModStatus::DidNotBuild { waiting: true })],
        };
        assert!(report.needs_player());
    }

    /// A row of the project "suit-work", named "Suit", of `status`.
    fn previewed(status: ModStatus, earlier_build: bool) -> ModReport {
        ModReport {
            id: Some(ModId::parse("a.suit").unwrap()),
            file: "suit-work".into(),
            name: "Suit".into(),
            listed: true,
            status,
            fit: None,
            made_for: vec![],
            pieces: vec![],
            project: Some(ProjectRow {
                earlier_build,
                built_at: Some(1_700_000_000),
                project_file: None,
            }),
        }
    }

    /// The first sentence of the row `row`.
    fn first(row: ModReport) -> String {
        Report {
            notes: vec![],
            mods: vec![row],
        }
        .sentences()[1]
            .clone()
    }

    #[test]
    fn a_project_s_row_says_it_is_a_project_and_how_its_build_went() {
        assert_eq!(
            first(previewed(ModStatus::Used, false)),
            "\"Suit\" (a mod project): used."
        );
        assert_eq!(
            first(previewed(ModStatus::Used, true)),
            "\"Suit\" (a mod project): used. Its last build failed, so an earlier \
             build is used."
        );
        assert_eq!(
            first(ModReport {
                listed: false,
                ..previewed(ModStatus::UsedInPart, true)
            }),
            "\"Suit\" (a mod project): used in part. Its last build failed, so an \
             earlier build is used. It is not in your list yet, so it counts as below every mod in \
             your list."
        );
        // Switched off, no build is used.
        assert_eq!(
            first(previewed(ModStatus::SwitchedOff, true)),
            "\"Suit\" (a mod project): switched off in your list."
        );
        assert_eq!(
            first(previewed(ModStatus::NotBuilt, false)),
            "\"Suit\" (a mod project): not used, because this version of LARP does not build \
             projects."
        );
        assert_eq!(
            first(previewed(ModStatus::DidNotBuild { waiting: true }, false)),
            "\"Suit\" (a mod project): did not build, so it is not used until you \
             decide. The mod window shows what the builder said and asks what to do."
        );
        assert_eq!(
            first(previewed(ModStatus::DidNotBuild { waiting: false }, false)),
            "\"Suit\" (a mod project): did not build, so it is not used, as you chose."
        );
        assert_eq!(
            first(previewed(ModStatus::Missing, false)),
            "\"suit-work\": named in your list but not in the folder."
        );
        assert_eq!(
            first(previewed(ModStatus::HoldsAnother("Hat".into()), false)),
            "\"suit-work\": your list expects another mod in this project; it holds \"Hat\". If \
             you no longer want a.suit, take it out of order.toml; otherwise put its project back."
        );
        assert_eq!(
            first(ModReport {
                file: "b-work".into(),
                ..previewed(ModStatus::SameAs("a-work".into()), false)
            }),
            "\"b-work\": not used, because \"a-work\" is also a project of this mod and comes \
             before it by name; take one of them out of your mods folder."
        );
        let set_aside = ModReport {
            file: "suit.larp".into(),
            listed: false,
            project: None,
            ..previewed(ModStatus::SetAside("suit\"work".into()), false)
        };
        assert_eq!(
            first(set_aside),
            "\"suit.larp\": off while its project \"suit'work\" is in your mods folder. Take the \
             project out to use this file."
        );
    }

    #[test]
    fn a_waiting_mod_names_the_mods_window_then_the_command() {
        let row = ModReport {
            made_for: vec!["1.0".into()],
            pieces: vec![PieceReport {
                name: "tail".into(),
                label: "Tail".into(),
                status: PieceStatus::OtherFiles("x".into()),
            }],
            project: None,
            ..previewed(ModStatus::WaitingForAnswer, false)
        };
        assert_eq!(
            first(row),
            "\"Suit\": off until you decide. It was made for \"1.0\" and some of your game files \
             differ (\"Tail\"). Decide in the mods window, or with the command larp-mods answer: \
             use the pieces that still fit, or leave it off."
        );
    }

    /// A report of one mod used in part, whose piece "wings" is beaten by
    /// the piece "tail" of a mod lower, which only holds the shared bytes
    /// when `holds_only`.
    fn report_with_beaten(holds_only: bool) -> Report {
        let piece = |name: &str, status| PieceReport {
            name: name.into(),
            label: name.into(),
            status,
        };
        let beaten = PieceStatus::BeatenBy {
            mod_id: ModId::parse("a.tail").unwrap(),
            mod_name: "Tail".into(),
            piece: "tail".into(),
            piece_label: "tail".into(),
            intended: false,
            holds_only,
        };
        Report {
            notes: vec![],
            mods: vec![ModReport {
                pieces: vec![piece("ears", PieceStatus::Used), piece("wings", beaten)],
                project: None,
                ..previewed(ModStatus::UsedInPart, false)
            }],
        }
    }

    #[test]
    fn a_winner_that_only_holds_is_named_so() {
        let r = report_with_beaten(true);
        assert!(
            r.sentences()
                .iter()
                .any(|l| l.contains("uses the same bytes"))
        );
        assert!(
            !r.sentences()
                .iter()
                .any(|l| l.contains("changes the same thing"))
        );
        assert_eq!(
            r.sentences()[2],
            "  its \"wings\" is not used: \"Tail\" is lower in your list and uses the same bytes \
             (\"tail\"), as the game has them."
        );
        let r = report_with_beaten(false);
        assert_eq!(
            r.sentences()[2],
            "  its \"wings\" is not used: \"Tail\" is lower in your list and changes the same \
             thing (\"tail\")."
        );
    }

    #[test]
    fn every_off_reason_names_the_piece() {
        let mut said = Vec::new();
        for why in [
            Off::ChangedBytes,
            Off::FileEnds,
            Off::AskedAtGameSize,
            Off::AppendedLength,
            Off::NotMade("x".into()),
            Off::LateTest("y".into()),
            Off::HookNotPlaced("z".into()),
        ] {
            let s = switched_off("Bat wings", "wings", &why);
            // The names in quotation marks, as the report shows them
            // (standard, section 13).
            assert!(
                s.contains("\"Bat wings\"") && s.contains("\"wings\""),
                "{s}"
            );
            said.push(s);
        }
        said.sort();
        said.dedup();
        assert_eq!(said.len(), 7, "each reason has its own sentence");
        // The reason given is said, on the sentence's own line.
        let s = switched_off(
            "Bat\nwings",
            "wi\"ngs",
            &Off::NotMade("memory ran\n short".into()),
        );
        assert!(s.contains("memory ran short"), "{s}");
        assert!(
            s.contains("\"Batwings\"") && s.contains("\"wi'ngs\""),
            "{s}"
        );
        assert!(!s.contains('\n'), "{s}");
        assert!(
            switched_off("B", "w", &Off::LateTest("the index differs.".into()))
                .contains("the index differs")
        );
    }

    #[test]
    fn a_reason_ending_in_a_full_stop_and_a_line_break_is_said_without_them() {
        for why in [
            Off::NotMade("x.\n".into()),
            Off::LateTest("x.\n".into()),
            Off::HookNotPlaced("x. \r\n".into()),
        ] {
            let s = switched_off("B", "w", &why);
            assert!(s.contains("(x)"), "{s}");
        }
        let mut r = report_with_beaten(false);
        r.mods[0].pieces[1].status = PieceStatus::OtherFiles("x.\n".into());
        assert!(r.sentences()[2].contains("(x)"), "{:?}", r.sentences());
    }

    #[test]
    fn the_toml_copy_marks_a_project_and_names_the_three_statuses() {
        let set_aside = ModReport {
            file: "suit.larp".into(),
            project: None,
            ..previewed(ModStatus::SetAside("suit-work".into()), false)
        };
        let report = Report {
            notes: vec![],
            mods: vec![
                previewed(ModStatus::Used, true),
                previewed(ModStatus::NotBuilt, false),
                previewed(ModStatus::DidNotBuild { waiting: true }, false),
                set_aside,
            ],
        };
        let table: toml::Table = toml::from_str(&report.to_toml()).unwrap();
        let mods = table["mod"].as_array().unwrap();
        let field = |i: usize, key: &str| mods[i].get(key).cloned();
        let words: Vec<_> = mods.iter().map(|m| m["status"].as_str().unwrap()).collect();
        assert_eq!(words, ["used", "not-built", "did-not-build", "set-aside"]);
        assert_eq!(field(0, "project"), Some(toml::Value::Boolean(true)));
        assert_eq!(field(0, "earlier_build"), Some(toml::Value::Boolean(true)));
        assert_eq!(field(1, "project"), Some(toml::Value::Boolean(true)));
        assert_eq!(field(1, "earlier_build"), None);
        assert_eq!(field(3, "project"), None);
        assert_eq!(
            field(3, "detail"),
            Some(toml::Value::String("suit-work".into()))
        );
    }
}
