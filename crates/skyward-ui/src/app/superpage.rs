//! The super page: the room the partition has, the room its own metadata
//! records, and the two ways of putting them right.
//!
//! One is to write the room the partition really has into the metadata,
//! which loses nothing. The other makes `super` another size, which takes
//! the room from `cache` and `userdata`: their contents are not moved but
//! erased, so the page says so before the swipe.

use super::{App, State};
use skyward_super::megabyte;

/// The room `super` has, against the room its own metadata records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SuperFacts {
    pub real: u64,
    pub recorded: u64,
}

/// What the super page offers to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperChoice {
    /// Write the room the partition really has into super's metadata.
    Record,
    /// Make super this many megabytes long, moving what follows it.
    Resize(u32),
}

impl SuperChoice {
    /// The sizes the page offers besides recording the real one, in MiB:
    /// the two the toolkit these phones are resized with ships, and two more
    /// for a super that is already 20 GiB. A size the phone cannot hold is
    /// refused with the reason before anything is written.
    pub const SIZES: [u32; 4] = [1024 * 10, 1024 * 20, 1024 * 24, 1024 * 32];
}

/// What the page is to do with the facts it read: whether the metadata is
/// behind the partition, and how far.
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
}

impl From<skyward_super::Facts> for SuperFacts {
    fn from(facts: skyward_super::Facts) -> Self {
        SuperFacts { real: facts.real, recorded: facts.recorded }
    }
}

impl App {
    /// The room super has and the room its metadata records, as the phone
    /// was read. The choice the page shows is the one it can do: recording
    /// the real size while the metadata is behind, or else a size.
    pub fn set_super_facts(&mut self, facts: Result<SuperFacts, String>) {
        self.state.super_facts = Some(facts);
        if !self.state.super_choice_offered(self.state.super_choice) {
            let choices = [
                SuperChoice::Record,
                SuperChoice::Resize(SuperChoice::SIZES[0]),
                SuperChoice::Resize(SuperChoice::SIZES[1]),
                SuperChoice::Resize(SuperChoice::SIZES[2]),
                SuperChoice::Resize(SuperChoice::SIZES[3]),
            ];
            if let Some(first) = choices.into_iter().find(|choice| self.state.super_choice_offered(*choice)) {
                self.state.super_choice = first;
            }
        }
        self.refresh();
    }

    /// The page has started the work it chose: what it is doing now.
    pub fn super_started(&mut self, said: &str) {
        self.state.super_progress = Some(said.to_string());
        self.state.super_outcome = None;
        self.refresh();
    }

    /// Another step of it is under way.
    pub fn super_said(&mut self, said: &str) {
        self.state.super_progress = Some(said.to_string());
        self.refresh();
    }

    /// How the work ended, in one line: the size super has now, or why it
    /// could not be done.
    pub fn super_ended(&mut self, outcome: Result<String, String>) {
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
            SuperChoice::Resize(mib) => mib as u64 * 1024 * 1024 != facts.real,
        }
    }
}
