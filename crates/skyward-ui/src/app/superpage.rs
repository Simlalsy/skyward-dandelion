//! The super page: the room the partition has, the room its own metadata
//! records, the room it can be made, and the table a resize replaced.
//!
//! The table a resize replaces is kept on the phone, so the page can offer
//! to put it back. That is the only way to a super smaller than the room
//! the metadata records: going below it would leave logical partitions
//! recorded past the end of the partition that holds them, which is the
//! fault this page exists to repair, not to make.

use super::{App, State};
use crate::texts;
pub use skyward_super::{Done, Step, Why};
use skyward_super::{LEAST_USERDATA, Refused, STOCK_SUPER_BYTES, gigabyte};

/// The room `super` has, the room its own metadata records, the room
/// userdata has, and whether a table is kept on the phone to go back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SuperFacts {
    pub real: u64,
    pub recorded: u64,
    pub userdata: u64,
    pub kept: bool,
}

/// The smallest and largest super this recovery makes at all, in MiB;
/// what the phone's own room allows is narrower, and is what the page
/// offers.
const LEAST_MIB: u32 = 1024;
const MOST_MIB: u32 = 262_144;

/// What the super page offers to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperChoice {
    /// Write the room the partition really has into super's metadata.
    Record,
    /// Put back the table the phone left the factory with: the room super
    /// had then, wherever that puts what follows it.
    Official,
    /// Make super the size the page's fields hold, moving what follows it.
    Resize,
    /// Put back the table the last resize replaced.
    Restore,
}

impl SuperChoice {
    /// The choices, in the order the page shows them.
    pub const ALL: [SuperChoice; 4] = [SuperChoice::Record, SuperChoice::Official, SuperChoice::Resize, SuperChoice::Restore];
}

impl SuperFacts {
    pub fn behind(&self) -> bool {
        self.recorded < self.real
    }

    pub fn real_text(&self) -> String {
        gigabyte(self.real)
    }

    pub fn recorded_text(&self) -> String {
        gigabyte(self.recorded)
    }

    /// The real size, in whole MiB, as a size the page can offer.
    pub fn real_mib(&self) -> u32 {
        u32::try_from(self.real / (1024 * 1024)).unwrap_or(MOST_MIB)
    }

    /// The smallest size the page accepts: the room the metadata records,
    /// since the logical partitions were made for it, and never under what
    /// this recovery makes at all.
    pub fn least_mib(&self) -> u32 {
        let recorded = u32::try_from(self.recorded.div_ceil(1024 * 1024)).unwrap_or(MOST_MIB);
        recorded.clamp(LEAST_MIB, MOST_MIB)
    }

    /// The largest size the page accepts: what leaves userdata the least
    /// room this recovery goes below.
    pub fn most_mib(&self) -> u32 {
        let spare = (self.real + self.userdata).saturating_sub(LEAST_USERDATA);
        u32::try_from(spare / (1024 * 1024)).unwrap_or(MOST_MIB).min(MOST_MIB)
    }

    /// Whether there is a size to offer at all.
    pub fn can_resize(&self) -> bool {
        self.least_mib() <= self.most_mib()
    }
}

impl From<skyward_super::Facts> for SuperFacts {
    fn from(facts: skyward_super::Facts) -> Self {
        SuperFacts { real: facts.real, recorded: facts.recorded, userdata: facts.userdata, kept: facts.kept }
    }
}

impl App {
    /// The room super has and the room its metadata records, as the phone
    /// was read. The size the two fields hold starts from the room super
    /// really has, and the choice is the first one the page can do.
    pub fn set_super_facts(&mut self, facts: Result<SuperFacts, Why>) {
        self.state.super_facts = Some(facts);
        if let Some(Ok(facts)) = self.state.super_facts {
            let (least, most) = (facts.least_mib(), facts.most_mib());
            self.state.super_mib = facts.real_mib().clamp(least.min(most), most);
        }
        if !self.state.super_choice_offered(self.state.super_choice)
            && let Some(first) = SuperChoice::ALL.into_iter().find(|choice| self.state.super_choice_offered(*choice))
        {
            self.state.super_choice = first;
        }
        self.refresh();
    }

    /// The page has started the work it chose, and is at its first step.
    pub fn super_started(&mut self, step: Step) {
        self.state.super_progress = Some(step);
        self.state.super_outcome = None;
        self.refresh();
    }

    /// Another step of it is under way.
    pub fn super_said(&mut self, step: Step) {
        self.state.super_progress = Some(step);
        self.refresh();
    }

    /// How the work ended: the size super has now, the table put back, or
    /// why it could not be done.
    pub fn super_ended(&mut self, outcome: Result<Done, Why>) {
        self.state.super_progress = None;
        self.state.super_outcome = Some(outcome);
        self.refresh();
    }
}

impl State {
    /// The choice the page shows, if the phone can do anything with it.
    pub fn super_choice_offered(&self, choice: SuperChoice) -> bool {
        let Some(Ok(facts)) = &self.super_facts else {
            return false;
        };
        match choice {
            SuperChoice::Record => facts.behind(),
            // Restoring the stock sizes is only worth offering when super is
            // not already the room the phone came with.
            SuperChoice::Official => facts.real != STOCK_SUPER_BYTES,
            SuperChoice::Resize => facts.can_resize(),
            SuperChoice::Restore => facts.kept,
        }
    }

    /// The size super is to be made, in MiB: what the page's two fields
    /// stand for.
    pub fn super_mib_now(&self) -> u32 {
        self.super_mib.max(1)
    }

    /// The size the page is to make super, as `unit` writes it.
    pub fn super_text_of(&self, unit: SizeUnit) -> String {
        unit.text(self.super_mib_now())
    }
}

/// The room super had when the phone left the factory, as the page writes it.
pub fn stock_text() -> String {
    gigabyte(STOCK_SUPER_BYTES)
}

/// The two ways the page writes one size: in gigabytes, as the phone's own
/// "24 GB" counts them, and in the megabytes the partition table counts in.
/// The page shows both, each editable, and they stand for the same size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeUnit {
    /// A thousand and twenty-four mebibytes, as the phone's "24 GB" is.
    Gb,
    /// One mebibyte, the unit the partition table counts in.
    Mb,
}

impl SizeUnit {
    /// The unit as it is written after the number, in every language.
    pub fn token(self) -> &'static str {
        match self {
            SizeUnit::Gb => "GB",
            SizeUnit::Mb => "MB",
        }
    }

    /// The number alone, as this unit writes it: two decimals for the
    /// gigabyte, whose hundredth is the finest the page takes.
    pub fn number(self, mib: u32) -> String {
        match self {
            SizeUnit::Gb => format!("{:.2}", mib as f64 / 1024.0),
            SizeUnit::Mb => mib.to_string(),
        }
    }

    /// The number and its unit, as the page's fields show it.
    pub fn text(self, mib: u32) -> String {
        format!("{} {}", self.number(mib), self.token())
    }

    /// The size written in this unit, in whole MiB. `None` when it is not a
    /// size. The gigabyte is taken to its hundredth, so a finer number is
    /// rounded to it rather than turned down; a comma is read as the point.
    pub fn mib_of(self, text: &str) -> Option<u32> {
        let written = text.trim().replace(',', ".");
        let value: f64 = written.parse().ok()?;
        if !value.is_finite() || value <= 0.0 {
            return None;
        }
        let mib = match self {
            SizeUnit::Gb => ((value * 100.0).round() / 100.0 * 1024.0).round(),
            SizeUnit::Mb => value.round(),
        };
        if !(1.0..=f64::from(u32::MAX)).contains(&mib) {
            return None;
        }
        Some(mib as u32)
    }
}

/// A step of the work, in the language the page speaks.
pub fn step_text(l: crate::lang::Lang, step: Step) -> String {
    use texts::super_partition as said;
    match step {
        Step::Starting => l.pick(said::STARTING).to_string(),
        Step::Metadata { bytes, copies } => said::metadata(l, gigabyte(bytes), copies),
        Step::Making { bytes } => said::making(l, gigabyte(bytes)),
        Step::Keeping => l.pick(said::KEEPING).to_string(),
        Step::MovingVbmeta => l.pick(said::MOVING_VBMETA).to_string(),
        Step::VbmetaBack => l.pick(said::VBMETA_BACK).to_string(),
        Step::Erasing => l.pick(said::ERASING).to_string(),
        Step::Table => l.pick(said::WRITING_TABLE).to_string(),
        Step::Reading => l.pick(said::READING_KEPT).to_string(),
        Step::Recorded { bytes } => said::recorded_back(l, gigabyte(bytes)),
    }
}

/// How the work ended, in the language the page speaks.
pub fn done_text(l: crate::lang::Lang, done: Done) -> String {
    use texts::super_partition as said;
    match done {
        Done::Recorded { bytes, copies } => said::done_recorded(l, gigabyte(bytes), copies),
        Done::Resized { super_bytes, userdata_bytes } => said::done_resized(l, gigabyte(super_bytes), gigabyte(userdata_bytes)),
        Done::Restored { super_bytes, userdata_bytes } => said::done_restored(l, gigabyte(super_bytes), gigabyte(userdata_bytes)),
        Done::Official { super_bytes, userdata_bytes } => said::official_done(l, gigabyte(super_bytes), gigabyte(userdata_bytes)),
        Done::Unchanged { super_bytes } => said::done_unchanged(l, gigabyte(super_bytes)),
    }
}

/// Why it could not be done, in the language the page speaks. What the
/// system itself said is shown as it said it: that is the one thing this
/// code cannot put into the reader's words.
pub fn why_text(l: crate::lang::Lang, why: &Why) -> String {
    use texts::super_partition as said;
    match why {
        Why::Refused(Refused::NotWholeMegabytes(_)) => l.pick(said::WHY_WHOLE).to_string(),
        Why::Refused(Refused::BelowRecorded { recorded, .. }) => said::why_below(l, gigabyte(*recorded)),
        Why::Refused(Refused::MissingPartition(name)) => said::why_missing(l, name),
        Why::Refused(Refused::NotBackToBack) => l.pick(said::WHY_BACK_TO_BACK).to_string(),
        Why::Refused(Refused::NoRoom) => l.pick(said::WHY_NO_ROOM).to_string(),
        Why::Refused(Refused::UserdataTooSmall { left, least }) => said::why_userdata(l, gigabyte(*left), gigabyte(*least)),
        Why::NoKept => l.pick(said::WHY_NO_KEPT).to_string(),
        Why::KeptBroken(detail) => said::why_kept_broken(l, detail),
        Why::OtherTable => l.pick(said::WHY_OTHER_TABLE).to_string(),
        Why::RecordedMoreThanReal => l.pick(said::WHY_RECORDED_MORE).to_string(),
        Why::TableNotBack | Why::MetadataNotBack => l.pick(said::WHY_NOT_BACK).to_string(),
        Why::Detail(detail) => detail.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn phone() -> SuperFacts {
        SuperFacts { real: 24 * GIB, recorded: 24 * GIB, userdata: 90 * GIB, kept: true }
    }

    #[test]
    fn the_size_it_accepts_runs_from_the_metadata_to_what_data_can_give_up() {
        let facts = phone();
        assert_eq!(facts.least_mib(), 24 * 1024, "never under what the metadata records");
        assert_eq!(facts.most_mib(), 106 * 1024, "what leaves data its least room");
        let tight = SuperFacts { userdata: 4 * GIB, ..phone() };
        assert!(!tight.can_resize(), "24 GiB of super and 4 GiB of data leave data under its least");
        let behind = SuperFacts { recorded: 20 * GIB, ..phone() };
        assert_eq!(behind.least_mib(), 20 * 1024, "the metadata's own room is the floor");
        assert!(behind.behind(), "and the page says the metadata is behind the partition");
    }

    #[test]
    fn the_page_counts_in_gigabytes_and_in_megabytes() {
        assert_eq!(SizeUnit::Gb.text(24 * 1024), "24.00 GB");
        assert_eq!(SizeUnit::Gb.text(24 * 1024 + 512), "24.50 GB");
        assert_eq!(SizeUnit::Gb.text(24 * 1024 + 10), "24.01 GB");
        assert_eq!(SizeUnit::Mb.text(24 * 1024), "24576 MB", "the same size in the table's own unit");
    }

    #[test]
    fn a_number_becomes_whole_mebibytes_in_either_unit() {
        assert_eq!(SizeUnit::Gb.mib_of("24"), Some(24 * 1024));
        assert_eq!(SizeUnit::Gb.mib_of(" 24.5 "), Some(24 * 1024 + 512));
        assert_eq!(SizeUnit::Gb.mib_of("24,5"), Some(24 * 1024 + 512), "a comma is read as the point");
        assert_eq!(SizeUnit::Gb.mib_of("24.01"), Some(24 * 1024 + 10), "a hundredth of a gigabyte is ten mebibytes");
        assert_eq!(SizeUnit::Gb.mib_of("24.123"), Some(24699), "finer than a hundredth rounds to one");
        assert_eq!(SizeUnit::Mb.mib_of("24576"), Some(24 * 1024), "and the megabytes are the table's own");
        assert_eq!(SizeUnit::Mb.mib_of("24576.6"), Some(24577), "a part of one rounds to the nearer");
        for unit in [SizeUnit::Gb, SizeUnit::Mb] {
            assert_eq!(unit.mib_of("0"), None);
            assert_eq!(unit.mib_of("-5"), None);
            assert_eq!(unit.mib_of("abc"), None);
            assert_eq!(unit.mib_of(""), None);
        }
    }
}
