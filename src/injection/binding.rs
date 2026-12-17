//! Sentence-level window binding (pure, mock-tested on every platform).
//!
//! Every dictated sentence is bound to the window + control that had focus
//! when the sentence *started*. Before its text is typed, the injector
//! revalidates that exact target ([`crate::injection::focus::revalidate`]:
//! foreground HWND, focused HWND, class, process id and UI Automation
//! element id). When the user switched windows or fields in the meantime,
//! nothing is typed into the new place: the sentence is held in the
//! recovery store and the refusal is logged and shown.
//!
//! `follow_focus` only moves the binding at a sentence boundary, and only
//! to a valid target the user explicitly chose: the focused target differs
//! from the bound one *and* the platform saw real user input (a click or a
//! key such as Alt+Tab) after Sones' last delivery. A window that steals
//! focus on its own (a pop-up, a notification) never receives text.

use crate::injection::{FocusTarget, RefuseReason};

/// Where the next sentence goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingDecision {
    /// Keep the current binding (also when focus is elsewhere right now:
    /// delivery will revalidate and hold the text if it is still away).
    Keep(FocusTarget),
    /// Bind to a newly, explicitly chosen valid target.
    Rebind(FocusTarget),
    /// No target: hold the sentence until a valid target is chosen.
    Unbound(RefuseReason),
}

impl BindingDecision {
    /// The target this decision binds the sentence to, if any.
    pub fn target(&self) -> Option<&FocusTarget> {
        match self {
            Self::Keep(target) | Self::Rebind(target) => Some(target),
            Self::Unbound(_) => None,
        }
    }
}

/// True when `a` and `b` identify the same window + control: same
/// foreground and focused HWND, class, process and (when either knows it)
/// UI Automation element.
pub fn same_target(a: &FocusTarget, b: &FocusTarget) -> bool {
    a.foreground == b.foreground
        && a.focus == b.focus
        && a.focus_class == b.focus_class
        && a.process_id == b.process_id
        && a.element_id == b.element_id
}

/// Decide the binding for a sentence that is starting now.
///
/// * `bound` — the current binding (None when none was ever valid);
/// * `probe` — the valid target focused right now, or why the focused
///   control is not a valid target;
/// * `user_input` — real user input happened after the last delivery to
///   (or binding of) `bound`.
///
/// Rules: the same target keeps its binding; a different valid target is
/// bound only with user input; without user input the old binding stays
/// (and its delivery will be held if focus did not return); with no
/// binding at all and no valid, explicitly chosen target the sentence is
/// unbound (held, never typed until one is chosen).
pub fn decide_binding(
    bound: Option<&FocusTarget>,
    probe: Result<&FocusTarget, &RefuseReason>,
    user_input: bool,
) -> BindingDecision {
    match (bound, probe) {
        (Some(bound), Ok(now)) if same_target(bound, now) => BindingDecision::Keep(bound.clone()),
        (_, Ok(now)) if user_input => BindingDecision::Rebind(now.clone()),
        (Some(bound), _) => BindingDecision::Keep(bound.clone()),
        (None, Ok(_)) => BindingDecision::Unbound(RefuseReason::UnconfirmedFocusChange),
        (None, Err(reason)) => BindingDecision::Unbound(reason.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::injection::focus::make_target;

    fn t(fg: isize, focus: isize) -> FocusTarget {
        make_target(fg, focus, 1, "Edit", 0)
    }

    #[test]
    fn same_target_keeps_binding_with_or_without_input() {
        let a = t(1, 2);
        for input in [false, true] {
            assert_eq!(
                decide_binding(Some(&a), Ok(&a.clone()), input),
                BindingDecision::Keep(a.clone())
            );
        }
    }

    #[test]
    fn explicit_click_on_a_new_valid_target_rebinds() {
        let a = t(1, 2);
        let b = t(3, 4);
        assert_eq!(
            decide_binding(Some(&a), Ok(&b), true),
            BindingDecision::Rebind(b.clone())
        );
        assert_eq!(
            decide_binding(None, Ok(&b), true),
            BindingDecision::Rebind(b)
        );
    }

    #[test]
    fn focus_steal_without_input_never_rebinds() {
        let a = t(1, 2);
        let popup = t(9, 9);
        assert_eq!(
            decide_binding(Some(&a), Ok(&popup), false),
            BindingDecision::Keep(a)
        );
        assert_eq!(
            decide_binding(None, Ok(&popup), false),
            BindingDecision::Unbound(RefuseReason::UnconfirmedFocusChange)
        );
    }

    #[test]
    fn invalid_focus_keeps_old_binding_or_stays_unbound() {
        let a = t(1, 2);
        let reason = RefuseReason::PasswordField;
        assert_eq!(
            decide_binding(Some(&a), Err(&reason), true),
            BindingDecision::Keep(a)
        );
        assert_eq!(
            decide_binding(None, Err(&reason), true),
            BindingDecision::Unbound(RefuseReason::PasswordField)
        );
    }

    #[test]
    fn element_identity_separates_fields_sharing_one_hwnd() {
        let mut field_a = t(1, 2);
        field_a.element_id = "42.1.7".into();
        let mut field_b = field_a.clone();
        field_b.element_id = "42.1.9".into();
        assert!(!same_target(&field_a, &field_b));
        assert_eq!(
            decide_binding(Some(&field_a), Ok(&field_b), false),
            BindingDecision::Keep(field_a.clone())
        );
        assert_eq!(
            decide_binding(Some(&field_a), Ok(&field_b), true),
            BindingDecision::Rebind(field_b)
        );
    }
}
