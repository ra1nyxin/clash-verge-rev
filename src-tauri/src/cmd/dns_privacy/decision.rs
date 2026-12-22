#[derive(Debug, PartialEq)]
pub enum Action {
    PinPrevious,
    SetEnabled(bool),
    Skip,
}

pub struct State {
    pub special: bool,
    pub enabled: bool,
    pub pending: bool,
    pub current: bool,
    pub pinned: bool,
}

impl State {
    pub fn decide(&self, shared_changed: bool, choice: Option<bool>) -> Result<Action, &'static str> {
        if choice.is_some() && (!self.special || self.pending) {
            return Err("confirmation");
        }
        if self.pending {
            return if self.current || shared_changed && self.enabled {
                Err("pending")
            } else {
                Ok(Action::Skip)
            };
        }
        Ok(match choice {
            Some(enabled) => Action::SetEnabled(enabled),
            None if !self.special && !self.enabled => Action::SetEnabled(true),
            None if self.special && self.enabled && shared_changed && !self.pinned => Action::PinPrevious,
            None => Action::Skip,
        })
    }
}
pub fn check_token(token: &str, fresh: &str) -> Result<(), &'static str> {
    if token != fresh {
        return Err("stale");
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_special_keeps_current_settings_without_a_choice() {
        let mut state = State {
            special: true,
            enabled: true,
            pending: false,
            current: false,
            pinned: false,
        };
        assert_eq!(state.decide(true, None), Ok(Action::PinPrevious));
        state.pinned = true;
        assert_eq!(state.decide(true, None), Ok(Action::Skip));
        assert_eq!(state.decide(false, None), Ok(Action::Skip));
        assert_eq!(state.decide(true, Some(false)), Ok(Action::SetEnabled(false)));
    }
    #[test]
    fn batch_requires_fresh_inputs_and_never_opts_in_unreadable_profiles() {
        let mut row = State {
            special: false,
            enabled: false,
            pending: true,
            current: false,
            pinned: false,
        };
        assert_eq!(row.decide(true, None), Ok(Action::Skip));
        row.enabled = true;
        assert_eq!(row.decide(true, None), Err("pending"));
        row.pending = false;
        row.enabled = false;
        assert_eq!(row.decide(true, None), Ok(Action::SetEnabled(true)));
        row.special = true;
        assert_eq!(row.decide(true, None), Ok(Action::Skip));
        assert_eq!(row.decide(true, Some(true)), Ok(Action::SetEnabled(true)));
        assert_eq!(check_token("preview", "changed"), Err("stale"));
    }
}
