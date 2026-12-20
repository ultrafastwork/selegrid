//! Key tips: what the keys after Alt do, as a state machine the view
//! feeds and draws. Excel's sequences work whether a button shows, sits in
//! a folded group or is behind ⋯.

use crate::ribbon::spec::{FILE_KEYS, OVERFLOW_KEYS, QUICK, TabId};

/// What the key tips are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// The tabs and the Quick Access Toolbar (after Alt).
    Tabs,
    /// The buttons of a tab.
    Tab(TabId),
}

/// What a key sequence reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    File,
    Tab(TabId),
    Quick(usize),
    Control { group: usize, control: usize },
    Group(usize),
    Overflow,
}

/// What to do after a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// More keys are needed (or the key meant nothing here).
    Wait,
    Reached(Target),
    /// The key tips go away.
    Close,
}

/// The key tips while they show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyTips {
    pub level: Level,
    /// The keys typed so far at this level, uppercase.
    pub typed: String,
    /// The tab of the selected chart is there.
    pub chart: bool,
}

impl Default for KeyTips {
    fn default() -> Self {
        Self::at(Level::Tabs)
    }
}

impl KeyTips {
    pub fn at(level: Level) -> Self {
        Self {
            level,
            typed: String::new(),
            chart: false,
        }
    }

    /// Every key tip of the level and where it leads.
    fn targets(&self) -> Vec<(&'static str, Target)> {
        match self.level {
            Level::Tabs => std::iter::once((FILE_KEYS, Target::File))
                .chain(
                    TabId::every()
                        .filter(|(t, ..)| self.chart || *t != TabId::Chart)
                        .map(|(t, _, k)| (k, Target::Tab(t))),
                )
                .chain(
                    QUICK
                        .iter()
                        .enumerate()
                        .map(|(i, q)| (q.keys, Target::Quick(i))),
                )
                .collect(),
            Level::Tab(tab) => {
                let mut all = vec![(OVERFLOW_KEYS, Target::Overflow)];
                for (g, group) in tab.groups().iter().enumerate() {
                    all.push((group.keys, Target::Group(g)));
                    all.extend(group.controls.iter().enumerate().map(|(c, control)| {
                        (
                            control.keys,
                            Target::Control {
                                group: g,
                                control: c,
                            },
                        )
                    }));
                }
                all
            }
        }
    }

    /// A letter or digit.
    pub fn letter(&mut self, c: char) -> Step {
        let mut typed = self.typed.clone();
        typed.push(c.to_ascii_uppercase());
        let targets = self.targets();
        if let Some(&(_, target)) = targets.iter().find(|(k, _)| *k == typed) {
            self.typed.clear();
            if let Target::Tab(tab) = target {
                self.level = Level::Tab(tab);
            }
            return Step::Reached(target);
        }
        if targets.iter().any(|(k, _)| k.starts_with(&typed)) {
            self.typed = typed;
        }
        Step::Wait
    }

    /// Escape: the last key back, then the tabs, then away.
    pub fn back(&mut self) -> Step {
        if self.typed.pop().is_some() {
            return Step::Wait;
        }
        match self.level {
            Level::Tabs => Step::Close,
            Level::Tab(_) => {
                self.level = Level::Tabs;
                Step::Wait
            }
        }
    }

    /// Whether the button of `keys` on `level` shows its badge: typing
    /// leaves those the typed letters begin.
    pub fn shows(&self, level: Level, keys: &str) -> bool {
        self.level == level && keys.starts_with(&self.typed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(tips: &mut KeyTips, keys: &str) -> Step {
        let mut last = Step::Wait;
        for c in keys.chars() {
            last = tips.letter(c);
        }
        last
    }

    fn label(step: Step, tab: TabId) -> &'static str {
        match step {
            Step::Reached(Target::Control { group, control }) => {
                tab.groups()[group].controls[control].label
            }
            _ => "",
        }
    }

    #[test]
    fn letters_reach_a_tab_then_its_buttons() {
        let mut tips = KeyTips::default();
        assert_eq!(tips.letter('h'), Step::Reached(Target::Tab(TabId::Home)));
        assert_eq!(label(tips.letter('b'), TabId::Home), "Borders");
        let mut tips = KeyTips::default();
        assert_eq!(label(run(&mut tips, "hfp"), TabId::Home), "Format Painter");
        let mut tips = KeyTips::default();
        assert_eq!(label(run(&mut tips, "wf"), TabId::View), "Freeze Panes");
        assert_eq!(KeyTips::default().letter('f'), Step::Reached(Target::File));
        assert_eq!(
            KeyTips::default().letter('2'),
            Step::Reached(Target::Quick(1))
        );
    }

    #[test]
    fn keys_that_lead_nowhere_are_ignored() {
        let mut tips = KeyTips::default();
        run(&mut tips, "jc");
        assert_eq!(tips.level, Level::Tabs, "no chart is selected");
        tips.chart = true;
        run(&mut tips, "jc");
        assert_eq!(tips.level, Level::Tab(TabId::Chart));
        let mut tips = KeyTips::default();
        assert_eq!(tips.letter('q'), Step::Wait);
        assert_eq!(tips.typed, "");
        run(&mut tips, "hf");
        assert_eq!(tips.typed, "F");
        assert_eq!(tips.letter('8'), Step::Wait);
        assert_eq!(tips.typed, "F", "F still waits for its second letter");
    }

    #[test]
    fn escape_goes_back_one_step_at_a_time() {
        let mut tips = KeyTips::default();
        run(&mut tips, "hf");
        assert_eq!(tips.back(), Step::Wait);
        assert_eq!(
            (tips.level, tips.typed.as_str()),
            (Level::Tab(TabId::Home), "")
        );
        assert_eq!(tips.back(), Step::Wait);
        assert_eq!(tips.level, Level::Tabs);
        assert_eq!(tips.back(), Step::Close);
    }

    #[test]
    fn badges_show_on_their_level_and_follow_typing() {
        let home = Level::Tab(TabId::Home);
        assert!(KeyTips::default().shows(Level::Tabs, "H"));
        assert!(!KeyTips::default().shows(home, "B"));
        let mut tips = KeyTips::at(home);
        assert!(tips.shows(home, "B") && tips.shows(home, "FP"));
        tips.letter('f');
        assert!(!tips.shows(home, "B") && tips.shows(home, "FP"));
    }
}
