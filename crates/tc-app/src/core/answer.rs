//! Question-card clicks: drafts and the keys that answer Claude Code's prompts.

use tc_types::{Draft, Question, SessionKey, TmuxCmd};
use tc_ui::input::CardAct;

use super::AppCore;

/// The whole key list answering `qs` with `picks` (0-based option indices per question),
/// per the Task 0 spike: a digit answers a single-select at once; a multi-select toggles
/// digits, walks `Down` past its options and "Type something else" to Submit/Next, then
/// `Enter`; two or more questions end on a review screen where `1` submits.
pub(crate) fn answer_keys(qs: &[Question], picks: &[Vec<usize>]) -> Vec<String> {
    let mut keys = Vec::new();
    for (q, p) in qs.iter().zip(picks) {
        let n = q.options.len();
        let mut p: Vec<usize> = p.to_vec();
        p.sort_unstable();
        p.dedup();
        // A digit past the options becomes free text in Claude; 1-9 is all tmux sends.
        p.retain(|&i| i < n.min(9));
        keys.extend(p.iter().map(|i| (i + 1).to_string()));
        if q.multi {
            keys.extend(std::iter::repeat_n("Down".to_string(), n + 1));
            keys.push("Enter".into());
        }
    }
    if qs.len() >= 2 {
        keys.push("1".into());
    }
    keys
}

impl AppCore {
    /// Applies a card button press; true if the tile should open instead.
    pub(super) fn card_act(&mut self, k: SessionKey, a: CardAct) -> bool {
        let Some(s) = self.m.session(&k) else {
            return false;
        };
        let (pane, since, qs) = (s.urgent_pane.clone(), s.since, s.questions.clone());
        if a == CardAct::Clear {
            self.send(TmuxCmd::ClearStatus { key: k, pane });
            return false;
        }
        // Open, or no `since`: the tmux guard could not tell this prompt from the next.
        let Some(since) = since.filter(|_| a != CardAct::Open) else {
            return true;
        };
        // Already answered: the pane still asks only until Claude takes the keys, and a second
        // answer would type into its input box.
        let sent = |d: &Draft| d.sent && d.since == Some(since);
        if self.m.drafts.get(&k).is_some_and(sent) {
            return false;
        }
        let keys = if let CardAct::Choice(n) = a {
            vec![n.to_string()]
        } else {
            let d = self.m.drafts.entry(k.clone()).or_default();
            // The hook may rewrite the questions under the same `since`; a stale draft resets too.
            if d.since != Some(since) || d.picks.len() != qs.len() {
                *d = Draft {
                    since: Some(since),
                    step: 0,
                    picks: vec![Vec::new(); qs.len()],
                    sent: false,
                };
            }
            // Only keys 1-9 are typed, and answer_keys drops the rest: open the tile instead.
            if let (CardAct::Pick(i) | CardAct::Toggle(i), Some(q)) = (a, qs.get(d.step))
                && i >= q.options.len().min(9)
            {
                return true;
            }
            let Some(p) = d.picks.get_mut(d.step) else {
                return false;
            };
            match a {
                CardAct::Pick(i) => *p = vec![i],
                CardAct::Toggle(i) => {
                    match p.iter().position(|&j| j == i) {
                        Some(at) => _ = p.remove(at),
                        None => p.push(i),
                    }
                    return false;
                }
                // An empty submit lands on Claude's "Not answered" review screen.
                _ if p.is_empty() => return false,
                _ => {}
            }
            d.step += 1;
            if d.step < qs.len() {
                return false;
            }
            answer_keys(&qs, &d.picks)
        };
        let picks = vec![Vec::new(); qs.len()];
        let done = Draft {
            since: Some(since),
            step: 0,
            picks,
            sent: true,
        };
        self.m.drafts.insert(k.clone(), done);
        self.send(TmuxCmd::Answer {
            key: k,
            pane,
            since,
            keys,
        });
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::*;
    use super::*;
    use tc_types::{AgentStatus, SessionInfo};
    use tc_ui::interact::Intent;

    fn q(multi: bool, n: usize) -> Question {
        Question {
            text: "Which?".into(),
            multi,
            options: (0..n).map(|i| format!("o{i}")).collect(),
        }
    }

    fn keys(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    fn asking(since: Option<u64>, qs: Vec<Question>) -> SessionInfo {
        let mut s = session(0, 3, "a", AgentStatus::Asking);
        s.since = since;
        s.urgent_pane = "%3".into();
        s.questions = qs;
        s
    }

    fn act(c: &mut AppCore, a: CardAct) {
        c.apply(Intent::CardAct(key(0, 3), a), &mut Vec::new());
    }

    fn answer(since: u64, k: &[&str]) -> TmuxCmd {
        TmuxCmd::Answer {
            key: key(0, 3),
            pane: "%3".into(),
            since,
            keys: keys(k),
        }
    }

    #[test]
    fn answer_keys_match_the_spike() {
        assert_eq!(answer_keys(&[q(false, 3)], &[vec![1]]), keys(&["2"]));
        assert_eq!(
            answer_keys(&[q(true, 3)], &[vec![2, 0]]),
            keys(&["1", "3", "Down", "Down", "Down", "Down", "Enter"])
        );
        assert_eq!(
            answer_keys(&[q(false, 2), q(true, 3)], &[vec![1], vec![0]]),
            keys(&["2", "1", "Down", "Down", "Down", "Down", "Enter", "1"])
        );
        // Never a digit past the options.
        assert_eq!(answer_keys(&[q(false, 2)], &[vec![4]]), keys(&[]));
    }

    #[test]
    fn picking_the_only_question_sends_the_answer() {
        let mut c = core();
        c.inject(host(0, vec![asking(Some(100), vec![q(false, 3)])]));
        act(&mut c, CardAct::Pick(1));
        assert_eq!(c.sent, vec![answer(100, &["2"])]);
        assert!(c.m.drafts[&key(0, 3)].sent);
        // Claude has not taken the keys yet, so the pane still asks: a second click sends nothing.
        act(&mut c, CardAct::Pick(0));
        assert_eq!(c.sent.len(), 1);
    }

    #[test]
    fn several_questions_send_once_at_the_end() {
        let mut c = core();
        c.inject(host(
            0,
            vec![asking(Some(100), vec![q(false, 2), q(true, 3)])],
        ));
        act(&mut c, CardAct::Pick(1));
        assert!(c.sent.is_empty());
        assert_eq!(c.m.drafts[&key(0, 3)].step, 1);
        act(&mut c, CardAct::Submit); // nothing picked yet: ignored
        act(&mut c, CardAct::Toggle(0));
        act(&mut c, CardAct::Toggle(2));
        act(&mut c, CardAct::Toggle(2));
        assert!(c.sent.is_empty());
        act(&mut c, CardAct::Submit);
        assert_eq!(
            c.sent,
            vec![answer(
                100,
                &["2", "1", "Down", "Down", "Down", "Down", "Enter", "1"]
            )]
        );
        assert!(c.m.drafts[&key(0, 3)].sent);
    }

    #[test]
    fn a_new_prompt_discards_the_draft() {
        let mut c = core();
        c.inject(host(0, vec![asking(Some(100), vec![q(true, 3)])]));
        act(&mut c, CardAct::Toggle(0));
        assert_eq!(c.m.drafts[&key(0, 3)].picks, vec![vec![0]]);
        c.inject(host(0, vec![asking(Some(105), vec![q(true, 3)])]));
        act(&mut c, CardAct::Toggle(1));
        let d = &c.m.drafts[&key(0, 3)];
        assert_eq!((d.since, &d.picks), (Some(105), &vec![vec![1]]));
        act(&mut c, CardAct::Submit);
        assert_eq!(
            c.sent,
            vec![answer(105, &["2", "Down", "Down", "Down", "Down", "Enter"])]
        );
    }

    #[test]
    fn untypeable_option_opens_the_tile() {
        let mut c = core();
        c.inject(host(0, vec![asking(Some(100), vec![q(false, 3)])]));
        act(&mut c, CardAct::Pick(5));
        assert!(c.sent.is_empty());
        assert_eq!(c.m.focus, Some(key(0, 3)));
    }

    #[test]
    fn a_rewritten_question_list_resets_the_draft() {
        let mut c = core();
        c.inject(host(
            0,
            vec![asking(Some(100), vec![q(false, 2), q(false, 2)])],
        ));
        act(&mut c, CardAct::Pick(0));
        assert_eq!(c.m.drafts[&key(0, 3)].step, 1);
        c.inject(host(0, vec![asking(Some(100), vec![q(true, 3)])]));
        act(&mut c, CardAct::Toggle(0));
        let d = &c.m.drafts[&key(0, 3)];
        assert_eq!((d.step, &d.picks), (0, &vec![vec![0]]));
    }

    #[test]
    fn clear_sends_clear_status_for_the_urgent_pane() {
        let mut c = core();
        let mut s = asking(None, vec![]);
        s.status = AgentStatus::Exited;
        c.inject(host(0, vec![s]));
        act(&mut c, CardAct::Clear);
        assert_eq!(
            c.sent,
            vec![TmuxCmd::ClearStatus {
                key: key(0, 3),
                pane: "%3".into()
            }]
        );
    }

    #[test]
    fn choice_sends_its_digit() {
        let mut c = core();
        c.inject(host(0, vec![asking(Some(100), vec![])]));
        act(&mut c, CardAct::Choice(4));
        assert_eq!(c.sent, vec![answer(100, &["4"])]);
        act(&mut c, CardAct::Choice(1)); // a double click must not answer twice
        assert_eq!(c.sent.len(), 1);
        // Without `since` nothing is typed; the card opens the tile instead.
        c.sent.clear();
        c.inject(host(0, vec![asking(None, vec![q(false, 3)])]));
        act(&mut c, CardAct::Choice(1));
        act(&mut c, CardAct::Pick(0));
        assert!(c.sent.is_empty());
        assert_eq!(c.m.focus, Some(key(0, 3)));
    }
}
