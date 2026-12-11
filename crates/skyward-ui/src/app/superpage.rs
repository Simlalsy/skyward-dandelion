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
use skyward_super::{LEAST_USERDATA, Refused, bytes_of_mib, megabyte};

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
    /// Make super the size the slider stands at, moving what follows it.
    Resize,
    /// Put back the table the last resize replaced.
    Restore,
}

impl SuperChoice {
    /// The choices, in the order the page shows them.
    pub const ALL: [SuperChoice; 3] = [SuperChoice::Record, SuperChoice::Resize, SuperChoice::Restore];
}

impl SuperFacts {
    pub fn behind(&self) -> bool {
        self.recorded < self.real
    }

    pub fn real_text(&self) -> String {
        megabyte(self.real)
    }

    pub fn recorded_text(&self) -> String {
        megabyte(self.recorded)
    }

    /// The real size, in whole MiB, as a size the page can offer.
    pub fn real_mib(&self) -> u32 {
        u32::try_from(self.real / (1024 * 1024)).unwrap_or(MOST_MIB)
    }

    /// The smallest size the page offers: the room the metadata records,
    /// since the logical partitions were made for it, and never under what
    /// this recovery makes at all.
    pub fn least_mib(&self) -> u32 {
        let recorded = u32::try_from(self.recorded.div_ceil(1024 * 1024)).unwrap_or(MOST_MIB);
        recorded.clamp(LEAST_MIB, MOST_MIB)
    }

    /// The largest size the page offers: what leaves userdata the least
    /// room this recovery goes below.
    pub fn most_mib(&self) -> u32 {
        let spare = (self.real + self.userdata).saturating_sub(LEAST_USERDATA);
        u32::try_from(spare / (1024 * 1024)).unwrap_or(MOST_MIB).min(MOST_MIB)
    }

    /// Whether there is a size to offer at all.
    pub fn can_resize(&self) -> bool {
        self.least_mib() <= self.most_mib()
    }

    /// Where `mib` stands between the least and the most, as a share of
    /// the slider's travel.
    pub fn level(&self, mib: u32) -> f32 {
        let (least, most) = (self.least_mib(), self.most_mib());
        if most <= least {
            return 0.0;
        }
        ((mib.max(least) - least) as f32 / (most - least) as f32).clamp(0.0, 1.0)
    }

    /// The size the slider stands at when dragged to `level`, in whole MiB.
    pub fn mib_at(&self, level: f32) -> u32 {
        let (least, most) = (self.least_mib(), self.most_mib());
        let span = most.saturating_sub(least) as f32;
        least + (level.clamp(0.0, 1.0) * span).round() as u32
    }
}

impl From<skyward_super::Facts> for SuperFacts {
    fn from(facts: skyward_super::Facts) -> Self {
        SuperFacts { real: facts.real, recorded: facts.recorded, userdata: facts.userdata, kept: facts.kept }
    }
}

impl App {
    /// The room super has and the room its metadata records, as the phone
    /// was read. The size the slider stands at is brought into the range
    /// the phone offers, and the choice is the first one the page can do.
    pub fn set_super_facts(&mut self, facts: Result<SuperFacts, Why>) {
        self.state.super_facts = Some(facts);
        if let Some(Ok(facts)) = self.state.super_facts {
            let (least, most) = (facts.least_mib(), facts.most_mib());
            let wanted = if self.state.super_mib == 0 { facts.real_mib() } else { self.state.super_mib };
            self.state.super_mib = wanted.clamp(least.min(most), most);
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
            SuperChoice::Resize => facts.can_resize(),
            SuperChoice::Restore => facts.kept,
        }
    }

    /// The size the slider stands at, in MiB, once the phone has been read.
    pub fn super_mib_now(&self) -> u32 {
        self.super_mib.max(1)
    }

    /// The size the slider stands at, as the page writes it.
    pub fn super_size_text(&self) -> String {
        megabyte(bytes_of_mib(self.super_mib_now()))
    }
}

/// A step of the work, in the language the page speaks.
pub fn step_text(l: crate::lang::Lang, step: Step) -> String {
    use texts::super_partition as said;
    match step {
        Step::Starting => l.pick(said::STARTING).to_string(),
        Step::Metadata { bytes, copies } => said::metadata(l, megabyte(bytes), copies),
        Step::Making { bytes } => said::making(l, megabyte(bytes)),
        Step::Keeping => l.pick(said::KEEPING).to_string(),
        Step::MovingVbmeta => l.pick(said::MOVING_VBMETA).to_string(),
        Step::VbmetaBack => l.pick(said::VBMETA_BACK).to_string(),
        Step::Erasing => l.pick(said::ERASING).to_string(),
        Step::Table => l.pick(said::WRITING_TABLE).to_string(),
        Step::Reading => l.pick(said::READING_KEPT).to_string(),
        Step::Recorded { bytes } => said::recorded_back(l, megabyte(bytes)),
    }
}

/// How the work ended, in the language the page speaks.
pub fn done_text(l: crate::lang::Lang, done: Done) -> String {
    use texts::super_partition as said;
    match done {
        Done::Recorded { bytes, copies } => said::done_recorded(l, megabyte(bytes), copies),
        Done::Resized { super_bytes, userdata_bytes } => said::done_resized(l, megabyte(super_bytes), megabyte(userdata_bytes)),
        Done::Restored { super_bytes, userdata_bytes } => said::done_restored(l, megabyte(super_bytes), megabyte(userdata_bytes)),
        Done::Unchanged { super_bytes } => said::done_unchanged(l, megabyte(super_bytes)),
    }
}

/// Why it could not be done, in the language the page speaks. What the
/// system itself said is shown as it said it: that is the one thing this
/// code cannot put into the reader's words.
pub fn why_text(l: crate::lang::Lang, why: &Why) -> String {
    use texts::super_partition as said;
    match why {
        Why::Refused(Refused::NotWholeMegabytes(_)) => l.pick(said::WHY_WHOLE).to_string(),
        Why::Refused(Refused::BelowRecorded { recorded, .. }) => said::why_below(l, megabyte(*recorded)),
        Why::Refused(Refused::MissingPartition(name)) => said::why_missing(l, name),
        Why::Refused(Refused::NotBackToBack) => l.pick(said::WHY_BACK_TO_BACK).to_string(),
        Why::Refused(Refused::NoRoom) => l.pick(said::WHY_NO_ROOM).to_string(),
        Why::Refused(Refused::UserdataTooSmall { left, least }) => said::why_userdata(l, megabyte(*left), megabyte(*least)),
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
    fn the_slider_runs_from_what_the_metadata_records_to_what_data_can_give_up() {
        let facts = phone();
        assert_eq!(facts.least_mib(), 24 * 1024, "never under what the metadata records");
        assert_eq!(facts.most_mib(), 106 * 1024, "what leaves data its least room");
        assert_eq!(facts.mib_at(0.0), facts.least_mib());
        assert_eq!(facts.mib_at(1.0), facts.most_mib());
        assert_eq!(facts.level(facts.least_mib()), 0.0);
        assert_eq!(facts.level(facts.most_mib()), 1.0);
        let middle = facts.mib_at(0.5);
        assert!(middle > facts.least_mib() && middle < facts.most_mib(), "{middle} MiB is between them");
    }

    #[test]
    fn a_phone_with_no_room_to_give_offers_no_size() {
        let tight = SuperFacts { userdata: 4 * GIB, ..phone() };
        assert!(!tight.can_resize(), "24 GiB of super and 4 GiB of data leave data under its least");
        let behind = SuperFacts { recorded: 20 * GIB, ..phone() };
        assert_eq!(behind.least_mib(), 20 * 1024, "the metadata's own room is the floor");
        assert!(behind.behind(), "and the page says the metadata is behind the partition");
    }
}
