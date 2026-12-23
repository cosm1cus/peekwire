use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use peekwire_core::{Rule, RuleFileError, RuleSet};

use crate::rules::Rules;

const FILE: &str = "rules.json";

/// The rules of the user: kept in a file, and in use by the proxy.
///
/// The window, the command line and AI clients all change them through this.
pub struct RuleBook {
    /// Where changes are kept. Without it, they are lost at the end.
    path: Option<PathBuf>,
    /// In use by the proxy.
    active: Arc<Rules>,
    state: Mutex<State>,
}

struct State {
    set: RuleSet,
    /// The highest id so far. Ids are not used again, so that nobody changes
    /// another rule by mistake.
    last_id: u64,
    /// Grows with every change.
    revision: u64,
    /// Rules that cannot be used, with the reason.
    wrong: Vec<(u64, String)>,
    /// Why the file could not be read.
    problem: Option<String>,
    /// The file belongs to a newer version and must stay as it is.
    is_locked: bool,
}

impl State {
    fn new(set: RuleSet, active: &Rules) -> Self {
        Self {
            last_id: set.rules.iter().map(|rule| rule.id).max().unwrap_or(0),
            revision: 0,
            wrong: active.set(&set),
            set,
            problem: None,
            is_locked: false,
        }
    }
}

impl RuleBook {
    pub fn open(dir: &Path, active: Arc<Rules>) -> Self {
        let path = Self::file(dir);
        let (mut problem, mut is_locked) = (None, false);
        let set = RuleSet::load(&path).unwrap_or_else(|error| {
            problem = Some(error.to_string());
            match error {
                RuleFileError::Damaged(_) => {
                    let _ = fs::rename(&path, path.with_extension("json.damaged"));
                }
                // The next change must not wipe out what is there.
                RuleFileError::Newer | RuleFileError::Io(_) => is_locked = true,
            }
            RuleSet::default()
        });
        Self {
            path: Some(path),
            state: Mutex::new(State {
                problem,
                is_locked,
                ..State::new(set, &active)
            }),
            active,
        }
    }

    /// Use these rules, and keep changes only until the end.
    pub fn temporary(set: RuleSet, active: Arc<Rules>) -> Self {
        Self {
            path: None,
            state: Mutex::new(State::new(set, &active)),
            active,
        }
    }

    /// The file with the rules of the user.
    pub fn file(dir: &Path) -> PathBuf {
        dir.join(FILE)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The rules as the proxy uses them.
    pub fn active(&self) -> &Arc<Rules> {
        &self.active
    }

    pub fn list(&self) -> RuleSet {
        self.lock().set.clone()
    }

    /// Enabled rules that cannot be used, with the reason.
    pub fn wrong(&self) -> Vec<(u64, String)> {
        self.lock().wrong.clone()
    }

    /// Another number means that something changed.
    pub fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// Why there are no rules, although there were some.
    pub fn problem(&self) -> Option<String> {
        self.lock().problem.clone()
    }

    fn change<T>(
        &self,
        change: impl FnOnce(&mut RuleSet) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut state = self.lock();
        if state.is_locked {
            let problem = state.problem.as_deref().unwrap_or_default();
            return Err(format!("the rules cannot be changed: {problem}"));
        }
        let mut set = state.set.clone();
        let result = change(&mut set)?;
        if let Some(path) = &self.path {
            set.save(path)
                .map_err(|error| format!("cannot save the rules: {error}"))?;
        }
        state.wrong = self.active.set(&set);
        state.set = set;
        state.problem = None;
        state.revision += 1;
        Ok(result)
    }

    /// Add a rule, if its id is 0, or replace the one with this id. Returns
    /// the id.
    pub fn save(&self, mut rule: Rule) -> Result<u64, String> {
        Rules::check(&rule)?;
        if rule.id == 0 {
            let mut state = self.lock();
            state.last_id += 1;
            rule.id = state.last_id;
            drop(state);
            return self.change(|set| {
                let id = rule.id;
                set.rules.push(rule);
                Ok(id)
            });
        }
        self.change(|set| {
            let id = rule.id;
            *find(set, id)? = rule;
            Ok(id)
        })
    }

    pub fn delete(&self, id: u64) -> Result<(), String> {
        self.change(|set| {
            find(set, id)?;
            set.rules.retain(|rule| rule.id != id);
            Ok(())
        })
    }

    /// Turn all rules on or off.
    pub fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        self.change(|set| {
            set.enabled = enabled;
            Ok(())
        })
    }

    pub fn set_rule_enabled(&self, id: u64, enabled: bool) -> Result<(), String> {
        self.change(|set| {
            find(set, id)?.enabled = enabled;
            Ok(())
        })
    }

    /// Put a rule before the one that is now at `to`.
    pub fn move_rule(&self, id: u64, to: usize) -> Result<(), String> {
        self.change(|set| {
            let from = set.rules.iter().position(|rule| rule.id == id);
            let rule = set.rules.remove(from.ok_or(GONE)?);
            set.rules.insert(to.min(set.rules.len()), rule);
            Ok(())
        })
    }
}

const GONE: &str = "this rule no longer exists";

fn find(set: &mut RuleSet, id: u64) -> Result<&mut Rule, String> {
    let rule = set.rules.iter_mut().find(|rule| rule.id == id);
    rule.ok_or_else(|| GONE.to_owned())
}

#[cfg(test)]
mod tests {
    use peekwire_core::{Action, Matcher};

    use super::*;

    fn rule(id: u64, url: &str) -> Rule {
        Rule {
            id,
            name: String::new(),
            enabled: true,
            matcher: Matcher {
                url: url.into(),
                ..Matcher::default()
            },
            by_ai: false,
            action: Action::Block,
        }
    }

    fn open(dir: &Path) -> RuleBook {
        RuleBook::open(dir, Arc::default())
    }

    #[test]
    fn rules_survive_a_restart_and_keep_their_ids() {
        let dir = tempfile::tempdir().unwrap();
        let book = open(dir.path());
        for url in ["a.b", "c.d", "e.f"] {
            book.save(rule(0, url)).unwrap();
        }
        assert!(book.save(rule(0, "")).is_err());
        book.move_rule(3, 0).unwrap();
        book.set_rule_enabled(1, false).unwrap();
        book.delete(2).unwrap();
        assert_eq!(book.save(rule(0, "g.h")), Ok(4));
        assert_eq!(book.save(rule(4, "i.j")), Ok(4));
        assert!(book.save(rule(2, "k.l")).is_err());

        let list = open(dir.path()).list();
        assert_eq!(list, book.list());
        let ids: Vec<_> = list.rules.iter().map(|rule| rule.id).collect();
        assert_eq!(ids, [3, 1, 4]);
        let blocked = |url: &str| book.active().plan("GET", url).blocked.is_some();
        assert!(blocked("http://e.f/") && blocked("http://i.j/"));
        assert!(!blocked("http://a.b/") && !blocked("http://c.d/"));
        book.set_enabled(false).unwrap();
        assert!(!blocked("http://e.f/"));
    }

    #[test]
    fn files_that_cannot_be_read_are_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let newer = r#"{"formatVersion": 2, "rules": "something new"}"#;
        fs::write(&path, newer).unwrap();
        let book = open(dir.path());
        assert!(book.problem().unwrap().contains("newer"));
        assert!(book.save(rule(0, "a.b")).unwrap_err().contains("newer"));
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);

        fs::write(&path, "{").unwrap();
        let book = open(dir.path());
        assert!(book.problem().is_some());
        book.save(rule(0, "a.b")).unwrap();
        assert!(book.problem().is_none());
        let damaged = dir.path().join("rules.json.damaged");
        assert_eq!(fs::read_to_string(damaged).unwrap(), "{");
    }
}
