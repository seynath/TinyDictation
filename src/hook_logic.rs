//! Pure keyboard-hook decision logic (no Win32 calls), so the stuck-
//! modifier regression can be unit-tested anywhere.
//!
//! THE v0.3 STUCK-WIN BUG: `should_swallow` decided per-event. Pressing
//! Win *before* Ctrl let the Win keydown through to Windows; the auto-
//! repeat Win keydowns that followed (now with Ctrl held) were swallowed
//! and recorded in a SWALLOWED list, so the matching Win keyup was
//! swallowed too — Windows never saw Win released and every later key
//! became Win+key (Win+E = Explorer, Win+arrows = snap). The fix is
//! pairing: whether a keyup is swallowed is decided once, by whether the
//! *first* keydown of that press was swallowed. Repeats never change it.

/// Normalize left/right modifier variants to the generic VK.
pub fn normalize_vk(vk: u32) -> u32 {
    match vk {
        0xA2 | 0xA3 => 0x11, // ctrl
        0xA4 | 0xA5 => 0x12, // alt
        0xA0 | 0xA1 => 0x10, // shift
        0x5C => 0x5B,        // win
        other => other,
    }
}

pub fn is_modifier(vk: u32) -> bool {
    matches!(normalize_vk(vk), 0x11 | 0x12 | 0x10 | 0x5B | 0x14)
}

/// Tracks physically pressed keys and, per key, whether its first
/// keydown was swallowed (so its keyup must be swallowed too — and
/// *only* then).
#[derive(Default, Clone, Debug)]
pub struct KeyTracker {
    pressed: Vec<(u32, bool)>, // (vk, down_was_swallowed)
}

impl KeyTracker {
    pub const fn new() -> Self {
        Self { pressed: Vec::new() }
    }
    pub fn contains(&self, vk: u32) -> bool {
        self.pressed.iter().any(|(p, _)| *p == vk)
    }
    pub fn vks(&self) -> Vec<u32> {
        self.pressed.iter().map(|(p, _)| *p).collect()
    }
    pub fn is_empty(&self) -> bool {
        self.pressed.is_empty()
    }
    /// Record a keydown. Returns true if this event must be swallowed.
    /// Auto-repeat downs inherit the first down's decision.
    pub fn key_down(&mut self, vk: u32, swallow: bool) -> bool {
        if let Some((_, was_swallowed)) = self.pressed.iter().find(|(p, _)| *p == vk) {
            return *was_swallowed;
        }
        self.pressed.push((vk, swallow));
        swallow
    }
    /// Record a keyup. Returns true only if the matching keydown was
    /// swallowed. A keyup for a key we never saw go down always passes.
    pub fn key_up(&mut self, vk: u32) -> bool {
        if let Some(i) = self.pressed.iter().position(|(p, _)| *p == vk) {
            self.pressed.remove(i).1
        } else {
            false
        }
    }
    pub fn clear(&mut self) {
        self.pressed.clear();
    }
    /// Watchdog reconciliation: drop keys that are no longer physically
    /// down (missed keyup: secure desktop, focus switch, hook reinstall).
    /// Returns the dropped VKs.
    pub fn retain_physically_down(&mut self, is_down: impl Fn(u32) -> bool) -> Vec<u32> {
        let mut dropped = Vec::new();
        self.pressed.retain(|(vk, swallowed)| {
            // A swallowed keydown never reaches Windows' async key
            // state, so GetAsyncKeyState reports it UP while it is
            // physically held. Reconciling it would drop the chord
            // ~1 s into every hold (v0.4.0 watchdog bug: dictation
            // chopped into restart loops). Swallowed keys are paired
            // with their keyup by the hook itself; trust that.
            if *swallowed || is_down(*vk) {
                true
            } else {
                dropped.push(*vk);
                false
            }
        });
        dropped
    }
}

/// Is the configured hold-to-talk chord satisfied by `pressed`?
/// preset: 0 ctrl_win, 1 ctrl_fn, 2 right_ctrl, 3 capslock,
/// 4 ctrl_alt, 5 custom.
pub fn chord_satisfied(pressed: &[u32], preset: u8, fn_vk: u32, custom: &[u32]) -> bool {
    let has = |vk: u32| pressed.iter().any(|p| normalize_vk(*p) == vk);
    let has_raw = |vk: u32| pressed.contains(&vk);
    match preset {
        1 => fn_vk != 0 && has(0x11) && has_raw(fn_vk),
        2 => has_raw(0xA3),
        3 => has_raw(0x14),
        4 => has(0x11) && has(0x12),
        5 => {
            !custom.is_empty()
                && custom.iter().all(|v| has(normalize_vk(*v)) || has_raw(*v))
        }
        _ => has(0x11) && has(0x5B),
    }
}

/// The VK list a preset needs (for conflict checks / labels).
pub fn preset_vks(preset: u8, fn_vk: u32, custom: &[u32]) -> Vec<u32> {
    match preset {
        1 => vec![0x11, fn_vk],
        2 => vec![0xA3],
        3 => vec![0x14],
        4 => vec![0x11, 0x12],
        5 => custom.to_vec(),
        _ => vec![0x11, 0x5B],
    }
}

/// Decide whether a *first* keydown is swallowed so the chord does not
/// trigger OS actions. Plain typing keys are never swallowed unless
/// they complete a custom chord whose other keys are already held.
pub fn should_swallow(
    vk: u32,
    pressed_before: &[u32],
    preset: u8,
    fn_vk: u32,
    custom: &[u32],
    chord_active: bool,
) -> bool {
    let ctrl_held = pressed_before.iter().any(|p| normalize_vk(*p) == 0x11);
    match vk {
        // Win only when Ctrl is already down (Ctrl-first order). In
        // Win-first order the down passes and — via KeyTracker pairing —
        // so do its repeats and its keyup. Never stuck.
        0x5B | 0x5C => preset == 0 && ctrl_held,
        0xA4 | 0xA5 | 0x12 => preset == 4 && ctrl_held,
        0x14 => preset == 3,
        _ => {
            if preset == 1 && fn_vk != 0 && vk == fn_vk {
                return true;
            }
            if preset == 5 && custom.iter().any(|v| normalize_vk(*v) == normalize_vk(vk)) {
                // Swallow the key that completes the chord (all other
                // chord keys already held) or any chord key while the
                // chord is active. A lone plain key types normally.
                let others_held = custom
                    .iter()
                    .filter(|v| normalize_vk(**v) != normalize_vk(vk))
                    .all(|v| {
                        pressed_before
                            .iter()
                            .any(|p| normalize_vk(*p) == normalize_vk(*v) || p == v)
                    });
                return chord_active || (others_held && custom.len() > 1);
            }
            false
        }
    }
}

/// Does pressing `vk` (with `pressed_before` already held) complete the
/// helper chord `chord`? The completing key must be a non-modifier so
/// helpers can never fire on a bare modifier press.
pub fn helper_triggered(vk: u32, pressed_before: &[u32], chord: &[u32]) -> bool {
    if chord.len() < 2 || is_modifier(vk) {
        return false;
    }
    chord.iter().any(|v| normalize_vk(*v) == normalize_vk(vk))
        && chord
            .iter()
            .filter(|v| normalize_vk(**v) != normalize_vk(vk))
            .all(|v| {
                pressed_before
                    .iter()
                    .any(|p| normalize_vk(*p) == normalize_vk(*v) || p == v)
            })
}

/// Human-readable conflict warnings between named chords. Empty = fine.
pub fn chord_conflicts(named: &[(&str, Vec<u32>)]) -> Vec<String> {
    let norm = |vks: &[u32]| {
        let mut v: Vec<u32> = vks.iter().map(|v| normalize_vk(*v)).collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let mut warnings = Vec::new();
    for (i, (name_a, a)) in named.iter().enumerate() {
        let a = norm(a);
        if a.len() == 1 && !is_modifier(a[0]) {
            warnings.push(format!(
                "{name_a} is a single plain key — it would block normal typing."
            ));
        }
        for (name_b, b) in named.iter().skip(i + 1) {
            let b = norm(b);
            if a == b && !a.is_empty() {
                warnings.push(format!("{name_a} and {name_b} use the same chord."));
            } else if !a.is_empty()
                && !b.is_empty()
                && (a.iter().all(|v| b.contains(v)) || b.iter().all(|v| a.contains(v)))
            {
                warnings.push(format!(
                    "{name_a} and {name_b} overlap (one is part of the other) — the shorter one wins."
                ));
            }
        }
    }
    warnings
}

/// Insert idempotency gate: a dictation session may finish/insert at
/// most once. Session ids are monotonic; claiming an id that was
/// already claimed (duplicate Final delivery, double finalize from a
/// deferred double-tap stop, WM_WORKER re-post, ...) is rejected.
/// Session 0 means "no session" (legacy/internal) and is never gated.
#[derive(Default, Clone, Debug)]
pub struct InsertGate {
    last_claimed: u64,
}
impl InsertGate {
    pub const fn new() -> Self { Self { last_claimed: 0 } }
    /// Returns true exactly once per session id (the first claim).
    pub fn claim(&mut self, session: u64) -> bool {
        if session == 0 {
            return true;
        }
        if session <= self.last_claimed {
            return false;
        }
        self.last_claimed = session;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stuck_win_regression_win_first_then_ctrl() {
        // The exact incident sequence: Win down (passes, no Ctrl yet),
        // Ctrl down, Win auto-repeat downs, Win up. The keyup MUST pass.
        let mut t = KeyTracker::new();
        let win = 0x5B;
        assert!(!t.key_down(win, should_swallow(win, &t.vks(), 0, 0, &[], false)));
        assert!(!t.key_down(0xA2, should_swallow(0xA2, &t.vks(), 0, 0, &[], false)));
        assert!(chord_satisfied(&t.vks(), 0, 0, &[]));
        // Repeats: decision inherited from first down, not re-decided.
        assert!(!t.key_down(win, should_swallow(win, &t.vks(), 0, 0, &[], true)));
        assert!(!t.key_up(win), "Win keyup must reach Windows");
        assert!(!t.key_up(0xA2));
        assert!(t.is_empty());
    }

    #[test]
    fn ctrl_first_win_pair_is_swallowed_together() {
        let mut t = KeyTracker::new();
        assert!(!t.key_down(0xA2, should_swallow(0xA2, &t.vks(), 0, 0, &[], false)));
        assert!(t.key_down(0x5B, should_swallow(0x5B, &t.vks(), 0, 0, &[], false)));
        assert!(t.key_down(0x5B, true), "repeat stays swallowed");
        assert!(t.key_up(0x5B), "paired keyup swallowed");
        assert!(!t.key_up(0xA2));
    }

    #[test]
    fn plain_typing_never_swallowed() {
        for vk in [0x45u32, 0x41, 0x20, 0x0D, 0x25, 0x26] {
            // E, A, Space, Enter, Left, Up — even with Ctrl held, preset 0.
            assert!(!should_swallow(vk, &[0xA2], 0, 0, &[], true));
            assert!(!should_swallow(vk, &[], 0, 0, &[], false));
        }
        // Win alone (no Ctrl) is the normal Start-menu key: passes.
        assert!(!should_swallow(0x5B, &[], 0, 0, &[], false));
    }

    #[test]
    fn custom_chord_completing_key_swallowed_lone_key_types() {
        let custom = [0x11, 0x20]; // Ctrl+Space
        assert!(!should_swallow(0x20, &[], 5, 0, &custom, false));
        assert!(should_swallow(0x20, &[0xA2], 5, 0, &custom, false));
        assert!(chord_satisfied(&[0xA2, 0x20], 5, 0, &custom));
    }

    #[test]
    fn helper_chords_need_modifier_plus_key() {
        let hist = [0x11, 0x12, 0x48]; // Ctrl+Alt+H
        assert!(helper_triggered(0x48, &[0xA2, 0xA4], &hist));
        assert!(!helper_triggered(0x48, &[0xA2], &hist));
        assert!(!helper_triggered(0x48, &[], &hist));
        assert!(!helper_triggered(0x11, &[0xA4, 0x48], &hist));
    }

    #[test]
    fn watchdog_drops_missed_keyups() {
        let mut t = KeyTracker::new();
        t.key_down(0xA2, false);
        t.key_down(0x5B, false);
        let dropped = t.retain_physically_down(|vk| vk == 0xA2);
        assert_eq!(dropped, vec![0x5B]);
        assert!(!chord_satisfied(&t.vks(), 0, 0, &[]));
    }

    #[test]
    fn watchdog_never_drops_swallowed_held_keys() {
        // v0.4.0 regression: Ctrl+Win hold, Win swallowed so async
        // state says up; watchdog must keep it or dictation restarts
        // every second.
        let mut t = KeyTracker::new();
        t.key_down(0xA2, false);
        t.key_down(0x5B, true);
        let dropped = t.retain_physically_down(|vk| vk == 0xA2);
        assert!(dropped.is_empty());
        assert!(chord_satisfied(&t.vks(), 0, 0, &[]));
        assert!(t.key_up(0x5B));
    }

    #[test]
    fn insert_gate_claims_each_session_once() {
        let mut g = InsertGate::new();
        assert!(g.claim(1));
        assert!(!g.claim(1), "duplicate Final for same session dropped");
        assert!(g.claim(2));
        assert!(!g.claim(1), "stale session dropped");
        assert!(!g.claim(2));
        assert!(g.claim(0), "session 0 is ungated legacy path");
        assert!(g.claim(3));
    }

    #[test]
    fn conflicts_detected() {
        let w = chord_conflicts(&[
            ("Hold-to-talk", vec![0x11, 0x5B]),
            ("History", vec![0x11, 0x12, 0x48]),
            ("Undo", vec![0x11, 0x12, 0x48]),
        ]);
        assert_eq!(w.len(), 1);
        assert!(chord_conflicts(&[
            ("Hold-to-talk", vec![0x11, 0x5B]),
            ("History", vec![0x11, 0x12, 0x48]),
        ])
        .is_empty());
    }
}
