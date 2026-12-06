//! The agent settings (ADR-0017): this PC's agent switches and its paired agents.
//!
//! Every switch is off on install, and only this PC's own settings window changes them. An
//! agent is paired like a PC: one entry per agent, naming the PC it runs on, each fingerprint
//! at most once. The agent's private key stays in the credential store of the PC it runs on,
//! so nothing secret is kept here.
//!
//! ```toml
//! [agents]
//! allow = true
//! screenshots = true
//! mouse = false
//! keyboard = false
//! other_pcs = false
//!
//! [[agents.paired]]
//! fingerprint = "<64 hex digits>"
//! name = "Claude Desktop"
//! pc = "<64 hex digits>"
//! pc_name = "Desk"
//!
//! [[agents.removed]]
//! fingerprint = "<64 hex digits>"
//! ```
//!
//! A removed agent's fingerprint stays in `removed` ([`AgentSettings::is_removed`]), at most
//! [`MAX_REMOVED_AGENTS`] of them, so a PC that was away can't approve it here again by
//! announcing it. A removed key is never approved again: the agent pairs with a fresh one.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{Fingerprint, InvalidSettings, fingerprint_hex};

/// One of an agent's abilities on a PC, each behind its own switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentAbility {
    /// Listing the PCs and their monitors.
    List,
    /// Taking a screenshot of one monitor.
    Screenshot,
    /// Moving, clicking, dragging or scrolling the mouse.
    Mouse,
    /// Pressing keys or typing text.
    Keyboard,
}

/// A switch that can refuse an agent's request, named in the refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentSwitch {
    /// "Allow agents to control this PC".
    Allow,
    /// The screenshot switch.
    Screenshots,
    /// The mouse switch.
    Mouse,
    /// The keyboard switch.
    Keyboard,
    /// "Agents on my other PCs".
    OtherPcs,
}

impl AgentSwitch {
    /// Every switch, in the order the settings window lists them.
    pub const ALL: [Self; 5] = [
        Self::Allow,
        Self::Screenshots,
        Self::Mouse,
        Self::Keyboard,
        Self::OtherPcs,
    ];

    /// The switch's label in the settings window, for a refusal's message.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Allow => "Allow agents to control this PC",
            Self::Screenshots => "Screenshots",
            Self::Mouse => "Mouse",
            Self::Keyboard => "Keyboard",
            Self::OtherPcs => "Agents on my other PCs",
        }
    }

    /// The switch's short name, as the audit log writes it.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Screenshots => "screenshots",
            Self::Mouse => "mouse",
            Self::Keyboard => "keyboard",
            Self::OtherPcs => "other_pcs",
        }
    }

    /// The switch with this short name.
    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|switch| switch.key() == key)
    }
}

impl fmt::Display for AgentSwitch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// This PC's agent switches. All off on install ([`Default`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSwitches {
    /// "Allow agents to control this PC": nothing below counts while it is off.
    pub allow: bool,
    /// Agents may take screenshots of this PC.
    pub screenshots: bool,
    /// Agents may move, click, drag and scroll this PC's mouse.
    pub mouse: bool,
    /// Agents may press keys and type on this PC.
    pub keyboard: bool,
    /// "Agents on my other PCs": agents running on another paired PC may act on this one.
    pub other_pcs: bool,
}

impl AgentSwitches {
    /// The switch that refuses `ability` for an agent, or `None` when the switches allow it.
    /// `from_other_pc` is true when the agent runs on another PC than this one. The switch
    /// named is the first that is off, in the order allow, other PCs, then the ability's own.
    #[must_use]
    pub fn refusing(self, ability: AgentAbility, from_other_pc: bool) -> Option<AgentSwitch> {
        if !self.allow {
            return Some(AgentSwitch::Allow);
        }
        if from_other_pc && !self.other_pcs {
            return Some(AgentSwitch::OtherPcs);
        }
        match ability {
            AgentAbility::List => None,
            AgentAbility::Screenshot => (!self.screenshots).then_some(AgentSwitch::Screenshots),
            AgentAbility::Mouse => (!self.mouse).then_some(AgentSwitch::Mouse),
            AgentAbility::Keyboard => (!self.keyboard).then_some(AgentSwitch::Keyboard),
        }
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// An agent this PC trusts: approved here or on a PC this one is paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedAgent {
    /// The agent's id: the fingerprint of its key, pinned at pairing.
    #[serde(with = "fingerprint_hex")]
    pub fingerprint: Fingerprint,
    /// The name the agent gave itself, such as "Claude Desktop".
    pub name: String,
    /// The PC the agent runs on, which approved it.
    #[serde(with = "fingerprint_hex")]
    pub pc: Fingerprint,
    /// That PC's name when the agent was approved.
    pub pc_name: String,
}

/// The agent part of the settings: the switches and the paired agents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSettings {
    /// This PC's switches.
    #[serde(flatten)]
    pub switches: AgentSwitches,
    /// One entry per paired agent, each fingerprint at most once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    paired: Vec<PairedAgent>,
    /// Agents removed on this PC or on a paired PC, each fingerprint at most once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<RemovedAgent>,
}

/// The most removed agents kept; past it, the oldest record goes.
pub const MAX_REMOVED_AGENTS: usize = 256;

/// An agent removed on one of the user's PCs, kept so it stays removed on all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct RemovedAgent {
    #[serde(with = "fingerprint_hex")]
    fingerprint: Fingerprint,
}

impl AgentSettings {
    /// The paired agents, in the order they were paired.
    #[must_use]
    pub fn paired(&self) -> &[PairedAgent] {
        &self.paired
    }

    /// The paired agent with this fingerprint.
    #[must_use]
    pub fn paired_agent(&self, fingerprint: &Fingerprint) -> Option<&PairedAgent> {
        self.paired.iter().find(|a| &a.fingerprint == fingerprint)
    }

    /// Adds `agent`. Pairing again with an agent already paired replaces its entry, keeping
    /// its place. A caller checks [`AgentSettings::is_removed`] first: a removed key is
    /// never paired again.
    pub fn pair(&mut self, agent: PairedAgent) {
        match self
            .paired
            .iter_mut()
            .find(|a| a.fingerprint == agent.fingerprint)
        {
            Some(existing) => *existing = agent,
            None => self.paired.push(agent),
        }
    }

    /// Whether the agent with this fingerprint was removed, here or on a paired PC, and not
    /// approved here since.
    #[must_use]
    pub fn is_removed(&self, fingerprint: &Fingerprint) -> bool {
        self.removed.iter().any(|r| &r.fingerprint == fingerprint)
    }

    /// The removed agents' fingerprints, oldest first.
    pub fn removed(&self) -> impl Iterator<Item = &Fingerprint> {
        self.removed.iter().map(|r| &r.fingerprint)
    }

    /// Removes the agent with this fingerprint and returns its entry, or `None` when it
    /// wasn't paired. Either way it is recorded as removed, so it stays removed.
    pub fn remove(&mut self, fingerprint: &Fingerprint) -> Option<PairedAgent> {
        if !self.is_removed(fingerprint) {
            self.removed.push(RemovedAgent {
                fingerprint: *fingerprint,
            });
            if self.removed.len() > MAX_REMOVED_AGENTS {
                self.removed.remove(0);
            }
        }
        let index = self
            .paired
            .iter()
            .position(|a| &a.fingerprint == fingerprint)?;
        Some(self.paired.remove(index))
    }

    /// Whether this is the install state: every switch off and no agent paired. Such
    /// settings are left out of the file.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.switches.is_default() && self.paired.is_empty() && self.removed.is_empty()
    }

    pub(super) fn check_unique(&self) -> Result<(), InvalidSettings> {
        for (i, agent) in self.paired.iter().enumerate() {
            if self.paired[..i]
                .iter()
                .any(|a| a.fingerprint == agent.fingerprint)
            {
                return Err(InvalidSettings::DuplicateAgent(agent.fingerprint));
            }
        }
        for (i, removed) in self.removed.iter().enumerate() {
            if self.removed[..i]
                .iter()
                .any(|r| r.fingerprint == removed.fingerprint)
            {
                return Err(InvalidSettings::DuplicateAgent(removed.fingerprint));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [AgentAbility; 4] = [
        AgentAbility::List,
        AgentAbility::Screenshot,
        AgentAbility::Mouse,
        AgentAbility::Keyboard,
    ];

    fn agent(byte: u8, name: &str) -> PairedAgent {
        PairedAgent {
            fingerprint: Fingerprint([byte; 32]),
            name: name.to_owned(),
            pc: Fingerprint([0xee; 32]),
            pc_name: "Desk".to_owned(),
        }
    }

    #[test]
    fn everything_is_off_on_install() {
        let switches = AgentSwitches::default();
        for ability in ALL {
            for other in [false, true] {
                assert_eq!(
                    switches.refusing(ability, other),
                    Some(AgentSwitch::Allow),
                    "{ability:?}"
                );
            }
        }
        assert!(AgentSettings::default().is_default());
    }

    #[test]
    fn each_ability_has_its_own_switch() {
        let on = AgentSwitches {
            allow: true,
            screenshots: true,
            mouse: true,
            keyboard: true,
            other_pcs: true,
        };
        for ability in ALL {
            assert_eq!(on.refusing(ability, true), None, "{ability:?}");
        }
        let cases = [
            (AgentAbility::Screenshot, AgentSwitch::Screenshots),
            (AgentAbility::Mouse, AgentSwitch::Mouse),
            (AgentAbility::Keyboard, AgentSwitch::Keyboard),
        ];
        for (ability, switch) in cases {
            let mut off = on;
            match switch {
                AgentSwitch::Screenshots => off.screenshots = false,
                AgentSwitch::Mouse => off.mouse = false,
                _ => off.keyboard = false,
            }
            assert_eq!(off.refusing(ability, false), Some(switch));
            for other in ALL.into_iter().filter(|a| *a != ability) {
                assert_eq!(off.refusing(other, false), None, "{other:?}");
            }
        }
    }

    #[test]
    fn other_pcs_gates_only_agents_running_elsewhere() {
        let local_only = AgentSwitches {
            allow: true,
            screenshots: true,
            mouse: false,
            keyboard: false,
            other_pcs: false,
        };
        assert_eq!(local_only.refusing(AgentAbility::Screenshot, false), None);
        assert_eq!(
            local_only.refusing(AgentAbility::Screenshot, true),
            Some(AgentSwitch::OtherPcs)
        );
        // Allow is named first, then other PCs, then the ability's own switch.
        assert_eq!(
            local_only.refusing(AgentAbility::Mouse, true),
            Some(AgentSwitch::OtherPcs)
        );
        assert_eq!(
            local_only.refusing(AgentAbility::Mouse, false),
            Some(AgentSwitch::Mouse)
        );
    }

    #[test]
    fn switch_keys_round_trip() {
        for switch in AgentSwitch::ALL {
            assert_eq!(AgentSwitch::from_key(switch.key()), Some(switch));
            assert!(!switch.label().is_empty());
        }
        assert_eq!(AgentSwitch::from_key("nope"), None);
    }

    #[test]
    fn pairing_again_replaces_in_place_and_remove_returns_the_entry() {
        let mut agents = AgentSettings::default();
        agents.pair(agent(1, "One"));
        agents.pair(agent(2, "Two"));
        agents.pair(agent(1, "One again"));
        let names: Vec<_> = agents.paired().iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["One again", "Two"]);
        assert_eq!(
            agents
                .paired_agent(&Fingerprint([2; 32]))
                .map(|a| a.name.as_str()),
            Some("Two")
        );
        assert_eq!(
            agents.remove(&Fingerprint([1; 32])),
            Some(agent(1, "One again"))
        );
        assert_eq!(agents.remove(&Fingerprint([1; 32])), None);
        assert_eq!(agents.paired().len(), 1);
        assert!(!agents.is_default());
    }

    #[test]
    fn duplicates_are_found() {
        let agents = AgentSettings {
            paired: vec![agent(1, "a"), agent(2, "b"), agent(1, "c")],
            ..AgentSettings::default()
        };
        assert!(matches!(
            agents.check_unique(),
            Err(InvalidSettings::DuplicateAgent(fp)) if fp == Fingerprint([1; 32])
        ));
    }
}
