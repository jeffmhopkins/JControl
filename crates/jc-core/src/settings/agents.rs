//! The agent settings (ADR-0019): this PC's agent switches and its paired agents.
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
//! clipboard = false
//! files = false
//! network = false
//!
//! [[agents.paired]]
//! fingerprint = "<64 hex digits>"
//! name = "Claude Desktop"
//! pc = "<64 hex digits>"
//! pc_name = "Desk"
//!
//! [agents.paired.launcher]
//! name = "Claude.exe"
//! publisher = "Anthropic, PBC"
//!
//! [[agents.removed]]
//! fingerprint = "<64 hex digits>"
//! ```
//!
//! A network agent (ADR-0024), one on another machine on the LAN, records that machine as
//! its [`AgentMachine`] instead of a launcher: the PC it paired with (its `pc`) pins the
//! machine's identity and refuses the agent's key from any other machine.
//!
//! ```toml
//! [agents.paired.machine]
//! fingerprint = "<64 hex digits>"
//! name = "jbrain"
//! address = "192.168.1.40"
//! ```
//!
//! A removed agent's fingerprint stays in `removed` ([`AgentSettings::is_removed`]), at most
//! [`MAX_REMOVED_AGENTS`] of them, so a PC that was away can't approve it here again by
//! announcing it. A removed key is never approved again: the agent pairs with a fresh one.
//!
//! An agent approved on this PC also records its [`AgentLauncher`] (ADR-0018): the program
//! that started `jcontrol mcp` when the user approved it. This PC refuses a later connection
//! from that agent whose launcher differs. An agent approved on another PC has none here,
//! since only the PC it runs on sees its launcher.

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
    /// Putting text on the clipboard (ADR-0019).
    Clipboard,
    /// Sending a file into the landing folder (ADR-0019).
    Files,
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
    /// The clipboard switch (ADR-0019).
    Clipboard,
    /// The files switch (ADR-0019).
    Files,
    /// "Agents from other machines on my network" (ADR-0024).
    Network,
}

/// Where a request's agent runs, seen from the PC it acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentOrigin {
    /// On this PC.
    ThisPc,
    /// On another of the user's PCs.
    OtherPc,
    /// On another machine on the LAN, not one of the user's PCs (ADR-0024), whichever PC
    /// relays its request.
    Network,
}

impl AgentSwitch {
    /// Every switch, in the order the settings window lists them.
    pub const ALL: [Self; 8] = [
        Self::Allow,
        Self::Screenshots,
        Self::Mouse,
        Self::Keyboard,
        Self::Clipboard,
        Self::Files,
        Self::OtherPcs,
        Self::Network,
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
            Self::Clipboard => "Clipboard",
            Self::Files => "Files",
            Self::Network => "Agents from other machines on my network",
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
            Self::Clipboard => "clipboard",
            Self::Files => "files",
            Self::Network => "network",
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
    /// Agents may put text on this PC's clipboard (ADR-0019).
    pub clipboard: bool,
    /// Agents may send files into this PC's landing folder (ADR-0019).
    pub files: bool,
    /// "Agents from other machines on my network" (ADR-0024): agents on a machine on the
    /// LAN that isn't one of the user's PCs may act on this one.
    pub network: bool,
}

impl AgentSwitches {
    /// The switch that refuses `ability` for an agent running at `origin`, or `None` when
    /// the switches allow it. The switch named is the first that is off, in the order allow,
    /// the origin's own (other PCs, or network), then the ability's own.
    #[must_use]
    pub fn refusing(self, ability: AgentAbility, origin: AgentOrigin) -> Option<AgentSwitch> {
        if !self.allow {
            return Some(AgentSwitch::Allow);
        }
        match origin {
            AgentOrigin::ThisPc => {}
            AgentOrigin::OtherPc if !self.other_pcs => return Some(AgentSwitch::OtherPcs),
            AgentOrigin::Network if !self.network => return Some(AgentSwitch::Network),
            AgentOrigin::OtherPc | AgentOrigin::Network => {}
        }
        match ability {
            AgentAbility::List => None,
            AgentAbility::Screenshot => (!self.screenshots).then_some(AgentSwitch::Screenshots),
            AgentAbility::Mouse => (!self.mouse).then_some(AgentSwitch::Mouse),
            AgentAbility::Keyboard => (!self.keyboard).then_some(AgentSwitch::Keyboard),
            AgentAbility::Clipboard => (!self.clipboard).then_some(AgentSwitch::Clipboard),
            AgentAbility::Files => (!self.files).then_some(AgentSwitch::Files),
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
    /// The program that started the agent when it was approved, if it was approved on this
    /// PC; `None` for an agent approved on another PC, or approved here before launchers were
    /// recorded, which must pair again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<AgentLauncher>,
    /// For a network agent (ADR-0024), the machine it runs on; `None` for an agent running
    /// on `pc` itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<AgentMachine>,
}

impl PairedAgent {
    /// Where the agent runs, seen from the PC `here`.
    #[must_use]
    pub fn origin(&self, here: &Fingerprint) -> AgentOrigin {
        if self.machine.is_some() {
            AgentOrigin::Network
        } else if &self.pc == here {
            AgentOrigin::ThisPc
        } else {
            AgentOrigin::OtherPc
        }
    }
}

/// The machine a network agent runs on (ADR-0024): not one of the user's PCs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMachine {
    /// The fingerprint of the machine's identity, its TLS certificate, pinned at pairing.
    #[serde(with = "fingerprint_hex")]
    pub fingerprint: Fingerprint,
    /// The name the machine gave, such as `jbrain`.
    pub name: String,
    /// The address it last connected from, such as `192.168.1.40`. Shown and logged, never
    /// checked: a new DHCP lease needs no new pairing.
    pub address: String,
}

/// The program that started an agent's `jcontrol mcp`: its MCP client (ADR-0018).
///
/// On Windows it is the executable's name and the publisher its Authenticode signature
/// names, so an update the same publisher signs, even in a new versioned folder, still
/// matches; an unsigned program is held to its full path instead. On Linux it is the
/// executable's name and full path, which a package update keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentLauncher {
    /// The executable's file name, such as `Claude.exe`.
    pub name: String,
    /// The publisher its verified code signature names (Windows only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publisher: Option<String>,
    /// The executable's full path: on Linux, and on Windows for an unsigned program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl AgentLauncher {
    /// Whether `found`, the launcher of a new connection, is this recorded one. Every part is
    /// compared exactly, and each must be present in both or in neither. The name keeps its
    /// case, as the OS reports it, so one publisher's `Claude.exe` and `claude.exe` stay apart.
    #[must_use]
    pub fn matches(&self, found: &AgentLauncher) -> bool {
        self.name == found.name && self.publisher == found.publisher && self.path == found.path
    }
}

impl fmt::Display for AgentLauncher {
    /// As the pairing prompt shows it: `Claude.exe, signed by Anthropic, PBC`, or the path.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.publisher, &self.path) {
            (Some(publisher), _) => write!(f, "{}, signed by {publisher}", self.name),
            (None, Some(path)) => f.write_str(path),
            (None, None) => f.write_str(&self.name),
        }
    }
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

    const ALL: [AgentAbility; 6] = [
        AgentAbility::List,
        AgentAbility::Screenshot,
        AgentAbility::Mouse,
        AgentAbility::Keyboard,
        AgentAbility::Clipboard,
        AgentAbility::Files,
    ];

    const ORIGINS: [AgentOrigin; 3] = [
        AgentOrigin::ThisPc,
        AgentOrigin::OtherPc,
        AgentOrigin::Network,
    ];

    fn agent(byte: u8, name: &str) -> PairedAgent {
        PairedAgent {
            fingerprint: Fingerprint([byte; 32]),
            name: name.to_owned(),
            pc: Fingerprint([0xee; 32]),
            pc_name: "Desk".to_owned(),
            launcher: None,
            machine: None,
        }
    }

    fn signed(name: &str, publisher: &str) -> AgentLauncher {
        AgentLauncher {
            name: name.to_owned(),
            publisher: Some(publisher.to_owned()),
            path: None,
        }
    }

    fn at_path(path: &str) -> AgentLauncher {
        AgentLauncher {
            name: path.rsplit('/').next().unwrap_or(path).to_owned(),
            publisher: None,
            path: Some(path.to_owned()),
        }
    }

    #[test]
    fn a_launcher_matches_by_name_and_publisher_or_path() {
        let claude = signed("Claude.exe", "Anthropic, PBC");
        // An update in a new versioned folder, by the same publisher, still matches.
        assert!(claude.matches(&signed("Claude.exe", "Anthropic, PBC")));
        // Another program by the same publisher, whose name differs only in case, doesn't.
        assert!(!claude.matches(&signed("claude.exe", "Anthropic, PBC")));
        assert!(!claude.matches(&signed("Claude.exe", "Someone Else")));
        assert!(!claude.matches(&signed("python.exe", "Anthropic, PBC")));
        // An unsigned program by the same name doesn't.
        assert!(!claude.matches(&AgentLauncher {
            publisher: None,
            ..at_path(r"C:\Temp\Claude.exe")
        }));
        let node = at_path("/usr/bin/node");
        assert!(node.matches(&at_path("/usr/bin/node")));
        assert!(!node.matches(&at_path("/home/user/bin/node")));
    }

    #[test]
    fn a_launcher_shows_its_publisher_or_its_path() {
        assert_eq!(
            signed("Claude.exe", "Anthropic, PBC").to_string(),
            "Claude.exe, signed by Anthropic, PBC"
        );
        assert_eq!(at_path("/usr/bin/node").to_string(), "/usr/bin/node");
    }

    #[test]
    fn a_launcher_round_trips_and_an_entry_without_one_still_reads() {
        let mut entry = agent(1, "Claude");
        let toml = toml::to_string(&entry).expect("written");
        assert!(!toml.contains("launcher"), "{toml}");
        entry.launcher = Some(signed("Claude.exe", "Anthropic, PBC"));
        let toml = toml::to_string(&entry).expect("written");
        let read: PairedAgent = toml::from_str(&toml).expect("read");
        assert_eq!(read, entry);
    }

    #[test]
    fn everything_is_off_on_install() {
        let switches = AgentSwitches::default();
        for ability in ALL {
            for origin in ORIGINS {
                assert_eq!(
                    switches.refusing(ability, origin),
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
            clipboard: true,
            files: true,
            network: true,
        };
        for ability in ALL {
            for origin in ORIGINS {
                assert_eq!(on.refusing(ability, origin), None, "{ability:?}");
            }
        }
        let cases = [
            (AgentAbility::Screenshot, AgentSwitch::Screenshots),
            (AgentAbility::Mouse, AgentSwitch::Mouse),
            (AgentAbility::Keyboard, AgentSwitch::Keyboard),
            (AgentAbility::Clipboard, AgentSwitch::Clipboard),
            (AgentAbility::Files, AgentSwitch::Files),
        ];
        for (ability, switch) in cases {
            let mut off = on;
            match switch {
                AgentSwitch::Screenshots => off.screenshots = false,
                AgentSwitch::Mouse => off.mouse = false,
                AgentSwitch::Clipboard => off.clipboard = false,
                AgentSwitch::Files => off.files = false,
                _ => off.keyboard = false,
            }
            assert_eq!(off.refusing(ability, AgentOrigin::ThisPc), Some(switch));
            assert_eq!(off.refusing(ability, AgentOrigin::Network), Some(switch));
            for other in ALL.into_iter().filter(|a| *a != ability) {
                assert_eq!(off.refusing(other, AgentOrigin::ThisPc), None, "{other:?}");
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
            clipboard: false,
            files: false,
            network: false,
        };
        assert_eq!(
            local_only.refusing(AgentAbility::Screenshot, AgentOrigin::ThisPc),
            None
        );
        assert_eq!(
            local_only.refusing(AgentAbility::Screenshot, AgentOrigin::OtherPc),
            Some(AgentSwitch::OtherPcs)
        );
        // Allow is named first, then other PCs, then the ability's own switch.
        assert_eq!(
            local_only.refusing(AgentAbility::Mouse, AgentOrigin::OtherPc),
            Some(AgentSwitch::OtherPcs)
        );
        assert_eq!(
            local_only.refusing(AgentAbility::Mouse, AgentOrigin::ThisPc),
            Some(AgentSwitch::Mouse)
        );
    }

    #[test]
    fn network_gates_only_network_agents_and_other_pcs_doesnt_stand_in_for_it() {
        let mut switches = AgentSwitches {
            allow: true,
            screenshots: true,
            other_pcs: true,
            ..AgentSwitches::default()
        };
        assert_eq!(
            switches.refusing(AgentAbility::Screenshot, AgentOrigin::Network),
            Some(AgentSwitch::Network)
        );
        switches.other_pcs = false;
        switches.network = true;
        assert_eq!(
            switches.refusing(AgentAbility::Screenshot, AgentOrigin::Network),
            None
        );
        assert_eq!(
            switches.refusing(AgentAbility::Screenshot, AgentOrigin::OtherPc),
            Some(AgentSwitch::OtherPcs)
        );
        // Allow first, then the network switch, then the ability's own.
        switches.network = false;
        assert_eq!(
            switches.refusing(AgentAbility::Mouse, AgentOrigin::Network),
            Some(AgentSwitch::Network)
        );
    }

    #[test]
    fn a_network_agent_is_network_from_every_pc_and_round_trips() {
        let here = Fingerprint([1; 32]);
        let mut entry = agent(3, "JBrain");
        assert_eq!(entry.origin(&entry.pc.clone()), AgentOrigin::ThisPc);
        assert_eq!(entry.origin(&here), AgentOrigin::OtherPc);
        entry.machine = Some(AgentMachine {
            fingerprint: Fingerprint([7; 32]),
            name: String::from("jbrain"),
            address: String::from("192.168.1.40"),
        });
        assert_eq!(entry.origin(&entry.pc.clone()), AgentOrigin::Network);
        assert_eq!(entry.origin(&here), AgentOrigin::Network);
        let toml = toml::to_string(&entry).expect("written");
        assert!(toml.contains("[machine]"), "{toml}");
        let read: PairedAgent = toml::from_str(&toml).expect("read");
        assert_eq!(read, entry);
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
