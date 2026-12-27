//! The state of the session bus thread, without I/O (ADR 0102, #265, part B): the calls that other programs make, which
//! generation of the run may answer them, the names the shell asks for, and whether they are owned. `real.rs` makes the
//! I/O and gives this state what the bus says; the steps it returns are what the thread does next.
//!
//! A generation is one run of the program: a hot reload attaches the next one, after the old one is detached. A call
//! is given to the ready generation, and held while there is none. When a generation ends, the calls it was given and
//! has not answered are held again, before the calls that came later, so that the next generation answers them.
//! A call is answered once: an answer of a generation that the call is not given to is dropped.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The most calls of a bus that are open (held or given, and not answered): one more is refused.
pub const OPEN_CALLS: usize = 1000;

/// What the thread does next, as the state decides it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The call `token` goes to the loop of `generation`.
    Give { token: u64, generation: u64 },
    /// Asks the bus for the name (`RequestName`, without flags: the shell waits in the queue).
    Request(String),
    /// Gives the name back (`ReleaseName`), or takes the request back when the bus has not answered it yet.
    Release(String),
    /// Whether the shell owns the name has changed: the owns watches of the name are told.
    Owned(String, bool),
    /// A warning for the loop to write, with its code and the text after `dbus: `.
    Warn { code: &'static str, message: String },
    /// The call `token` is over the limit of open calls and is not kept: it is answered with an error when `reply` is
    /// true, and dropped otherwise.
    Refuse { token: u64, reply: bool },
}

/// The generation that is attached, and whether its main has returned (it may get calls).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Current {
    generation: u64,
    ready: bool,
}

/// A call that has no answer yet: whether it gets one (a `NoReplyExpected` call does not).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    token: u64,
    reply: bool,
}

/// A call that is given to a generation, and whether it gets an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Given {
    generation: u64,
    reply: bool,
}

/// A name the shell wants: whether it owns it, whether a request is on the bus for it, and whether the bus has it
/// queued for the shell (a wait is announced once).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Name {
    owned: bool,
    requested: bool,
    waiting: bool,
}

/// The state of one session bus thread.
#[derive(Debug, Default)]
pub struct BusState {
    next_token: u64,
    current: Option<Current>,
    held: VecDeque<Entry>,
    given: BTreeMap<u64, Given>,
    names: BTreeMap<String, Name>,
    /// The names that the attached generation asked for since it was attached.
    asked: BTreeSet<String>,
    connected: bool,
    /// Warnings that come while no generation is attached: they are written when one is.
    queued: Vec<Step>,
}

impl BusState {
    /// No call, no name, no connection.
    pub fn new() -> BusState {
        BusState::default()
    }

    /// The attached generation, if there is one.
    pub fn current(&self) -> Option<u64> {
        self.current.map(|c| c.generation)
    }

    /// Whether the shell owns `name` now.
    pub fn owns(&self, name: &str) -> bool {
        self.names.get(name).is_some_and(|n| n.owned)
    }

    /// Attaches `generation`: the attached one before it is detached, as `detach` does. Its names and calls start new.
    pub fn attach(&mut self, generation: u64) -> Vec<Step> {
        if let Some(old) = self.current {
            self.detach(old.generation);
        }
        self.current = Some(Current { generation, ready: false });
        self.asked.clear();
        std::mem::take(&mut self.queued)
    }

    /// Detaches `generation` if it is the attached one. Its calls that have no answer are held again, in order, before
    /// the calls that came later.
    pub fn detach(&mut self, generation: u64) {
        if self.current.is_none_or(|c| c.generation != generation) {
            return;
        }
        self.current = None;
        let mut again: Vec<Entry> = self
            .given
            .iter()
            .filter(|(_, given)| given.generation == generation)
            .map(|(token, given)| Entry { token: *token, reply: given.reply })
            .collect();
        for entry in &again {
            self.given.remove(&entry.token);
        }
        again.reverse();
        for entry in again {
            self.held.push_front(entry);
        }
    }

    /// The main of `generation` has returned: the held calls are given to it in order, and the names that it did not
    /// ask for are released.
    pub fn ready(&mut self, generation: u64) -> Vec<Step> {
        let Some(current) = self.current.as_mut() else {
            return Vec::new();
        };
        if current.generation != generation {
            return Vec::new();
        }
        current.ready = true;
        let mut steps = Vec::new();
        while let Some(entry) = self.held.pop_front() {
            self.given.insert(entry.token, Given { generation, reply: entry.reply });
            steps.push(Step::Give { token: entry.token, generation });
        }
        let unasked: Vec<String> = self.names.keys().filter(|name| !self.asked.contains(*name)).cloned().collect();
        for name in unasked {
            let Some(held) = self.names.remove(&name) else {
                continue;
            };
            if held.owned {
                steps.push(Step::Owned(name.clone(), false));
            }
            if held.requested {
                steps.push(Step::Release(name));
            }
        }
        steps
    }

    /// A method call of another program arrives. It gets the number `token`, and it is given to the ready generation or
    /// held. `reply` is false for a call with `NoReplyExpected`. While `OPEN_CALLS` calls are open, the call is refused
    /// instead (`Step::Refuse`) and is not kept.
    pub fn arrive(&mut self, reply: bool) -> (u64, Vec<Step>) {
        let token = self.next_token;
        self.next_token += 1;
        if self.held.len() + self.given.len() >= OPEN_CALLS {
            return (token, vec![Step::Refuse { token, reply }]);
        }
        match self.current {
            Some(current) if current.ready => {
                self.given.insert(token, Given { generation: current.generation, reply });
                (token, vec![Step::Give { token, generation: current.generation }])
            }
            _ => {
                self.held.push_back(Entry { token, reply });
                (token, Vec::new())
            }
        }
    }

    /// The answer of `generation` to `token`. None when the call is not given to `generation`: the answer is dropped
    /// and the call stays where it is. Else the call is closed, and the value says whether its reply is sent (false for
    /// a `NoReplyExpected` call).
    pub fn answer(&mut self, generation: u64, token: u64) -> Option<bool> {
        match self.given.get(&token) {
            Some(given) if given.generation == generation => {
                let reply = given.reply;
                self.given.remove(&token);
                Some(reply)
            }
            _ => None,
        }
    }

    /// The shell asks for the name `name` (`own`). It is requested on the bus when there is a connection; else when the
    /// connection is made. A name that is wanted already is not asked for again.
    pub fn own(&mut self, name: &str) -> Vec<Step> {
        self.asked.insert(name.to_string());
        if self.names.contains_key(name) {
            return Vec::new();
        }
        let mut requested = false;
        let mut steps = Vec::new();
        if self.connected {
            requested = true;
            steps.push(Step::Request(name.to_string()));
        }
        self.names.insert(name.to_string(), Name { owned: false, requested, waiting: false });
        steps
    }

    /// The connection is made: the names that are not requested on it are requested now.
    pub fn connected(&mut self) -> Vec<Step> {
        self.connected = true;
        let mut steps = Vec::new();
        for (name, held) in self.names.iter_mut() {
            if !held.requested {
                held.requested = true;
                steps.push(Step::Request(name.clone()));
            }
        }
        steps
    }

    /// The connection is lost: the calls that have no answer are dropped (their callers are gone), the names are not
    /// owned any more, and they are requested again with the next connection.
    pub fn lost(&mut self) -> Vec<Step> {
        self.connected = false;
        self.held.clear();
        self.given.clear();
        let mut steps = Vec::new();
        for (name, held) in self.names.iter_mut() {
            if held.owned {
                steps.push(Step::Owned(name.clone(), false));
            }
            *held = Name::default();
        }
        steps
    }

    /// The bus answered `RequestName` for `name` with `code` (1 primary owner, 2 in the queue, 4 already the owner), or
    /// refused it with `message`. A reply for a name that is not requested is no news.
    pub fn request_reply(&mut self, name: &str, code: Result<u32, String>) -> Vec<Step> {
        let mut steps = Vec::new();
        if !self.names.get(name).is_some_and(|n| n.requested) {
            return steps;
        }
        match code {
            Ok(1) | Ok(4) => self.set_owned(name, true, &mut steps),
            Ok(2) => {
                let held = self.names.get_mut(name).expect("the name is wanted");
                if !held.waiting {
                    held.waiting = true;
                    let message = format!(
                        "the name `{name}` belongs to another program; the shell takes it over when it is free"
                    );
                    self.warn(&mut steps, "W0022", message);
                }
            }
            Ok(other) => self.refuse(name, &format!("the bus answered {other}"), &mut steps),
            Err(message) => self.refuse(name, &message, &mut steps),
        }
        steps
    }

    /// The bus says that the shell owns `name` (`NameAcquired`).
    pub fn name_acquired(&mut self, name: &str) -> Vec<Step> {
        let mut steps = Vec::new();
        if self.names.contains_key(name) {
            self.set_owned(name, true, &mut steps);
            self.names.get_mut(name).expect("the name is wanted").waiting = false;
        }
        steps
    }

    /// The bus says that the shell lost `name` (`NameLost`). Nobody takes a name from us (we never allow replacement),
    /// so this only follows our own release: the name is not owned any more, and a request that is on the bus stays.
    pub fn name_lost(&mut self, name: &str) -> Vec<Step> {
        let mut steps = Vec::new();
        if let Some(held) = self.names.get_mut(name) {
            if std::mem::replace(&mut held.owned, false) {
                steps.push(Step::Owned(name.to_string(), false));
            }
        }
        steps
    }

    /// Changes whether the shell owns `name`, and says so when it changed.
    fn set_owned(&mut self, name: &str, owned: bool, steps: &mut Vec<Step>) {
        if let Some(held) = self.names.get_mut(name) {
            if held.owned != owned {
                held.owned = owned;
                steps.push(Step::Owned(name.to_string(), owned));
            }
        }
    }

    /// The bus refused the name: it is not wanted any more, and the refusal is written (W0021).
    fn refuse(&mut self, name: &str, why: &str, steps: &mut Vec<Step>) {
        let held = self.names.remove(name).unwrap_or_default();
        if held.owned {
            steps.push(Step::Owned(name.to_string(), false));
        }
        let message = format!("the name `{name}` is not owned: {why}");
        self.warn(steps, "W0021", message);
    }

    /// A warning: written by the attached generation, or when one is attached.
    fn warn(&mut self, steps: &mut Vec<Step>, code: &'static str, message: String) {
        let step = Step::Warn { code, message };
        if self.current.is_some() {
            steps.push(step);
        } else {
            self.queued.push(step);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn give(token: u64, generation: u64) -> Step {
        Step::Give { token, generation }
    }

    /// The tokens that the steps give, in order.
    fn given(steps: &[Step]) -> Vec<(u64, u64)> {
        steps
            .iter()
            .filter_map(|s| match s {
                Step::Give { token, generation } => Some((*token, *generation)),
                _ => None,
            })
            .collect()
    }

    /// A state with generation 1 attached and ready, and the connection made.
    fn ready_state() -> BusState {
        let mut state = BusState::new();
        state.attach(1);
        state.connected();
        state.ready(1);
        state
    }

    #[test]
    fn a_call_before_ready_is_held_and_given_when_the_main_has_returned() {
        let mut state = BusState::new();
        state.attach(1);
        let (first, steps) = state.arrive(true);
        assert!(steps.is_empty(), "no call is given before the main has returned");
        let (second, _) = state.arrive(true);
        let steps = state.ready(1);
        assert_eq!(given(&steps), vec![(first, 1), (second, 1)], "held calls go in order when the generation is ready");
        assert!(state.ready(1).is_empty(), "a second ready is no news");
    }

    #[test]
    fn a_call_that_arrives_when_ready_is_given_at_once() {
        let mut state = ready_state();
        let (token, steps) = state.arrive(true);
        assert_eq!(steps, vec![give(token, 1)]);
    }

    #[test]
    fn detach_holds_the_open_calls_again_in_order_before_the_later_ones() {
        let mut state = ready_state();
        let (a, _) = state.arrive(true);
        let (b, _) = state.arrive(true);
        state.detach(1);
        let (c, steps) = state.arrive(true);
        assert!(steps.is_empty(), "nothing is given while no generation is attached");
        state.attach(2);
        let steps = state.ready(2);
        assert_eq!(given(&steps), vec![(a, 2), (b, 2), (c, 2)], "a and b come before c");
    }

    #[test]
    fn a_late_answer_of_the_old_generation_is_dropped() {
        let mut state = ready_state();
        let (a, _) = state.arrive(true);
        state.detach(1);
        assert_eq!(state.answer(1, a), None, "a call that is held again has no answer of generation 1");
        state.attach(2);
        state.ready(2);
        assert_eq!(state.answer(1, a), None, "the call is given to generation 2 now");
        assert_eq!(state.answer(2, a), Some(true), "the answer of the generation the call is given to is sent");
    }

    #[test]
    fn a_call_is_answered_once_over_two_reloads_in_a_row() {
        let mut state = ready_state();
        let (a, _) = state.arrive(true);
        state.detach(1);
        state.attach(2);
        state.ready(2);
        state.detach(2);
        state.attach(3);
        let steps = state.ready(3);
        assert_eq!(given(&steps), vec![(a, 3)], "the call goes to the third generation");
        assert_eq!(state.answer(3, a), Some(true));
        assert_eq!(state.answer(3, a), None, "a second answer is dropped");
        assert_eq!(state.answer(2, a), None, "an answer of an older generation is dropped too");
    }

    #[test]
    fn a_no_reply_call_is_given_and_its_answer_is_dropped() {
        let mut state = ready_state();
        let (token, steps) = state.arrive(false);
        assert_eq!(steps, vec![give(token, 1)], "the call runs");
        assert_eq!(state.answer(1, token), Some(false), "it gets no reply");
    }

    #[test]
    fn a_call_over_a_thousand_open_calls_is_refused_and_an_answer_frees_its_place() {
        let mut state = ready_state();
        let (first, _) = state.arrive(true);
        for _ in 1..1000 {
            let (_, steps) = state.arrive(true);
            assert_eq!(steps.len(), 1, "the calls up to 1000 open ones are given");
        }
        let (refused, steps) = state.arrive(true);
        assert_eq!(steps, vec![Step::Refuse { token: refused, reply: true }], "the 1001st open call is refused");
        let (dropped, steps) = state.arrive(false);
        assert_eq!(steps, vec![Step::Refuse { token: dropped, reply: false }], "without a reply it is dropped");
        assert_eq!(state.answer(1, first), Some(true), "an answer closes a call");
        let (taken, steps) = state.arrive(true);
        assert_eq!(steps, vec![give(taken, 1)], "the answer freed a place for the next call");
    }

    #[test]
    fn a_name_is_requested_once_and_owned_when_the_bus_says_so() {
        let mut state = BusState::new();
        state.attach(1);
        assert!(state.own("org.example.A").is_empty(), "no connection yet: the request waits for it");
        let steps = state.connected();
        assert_eq!(steps, vec![Step::Request("org.example.A".to_string())]);
        let steps = state.request_reply("org.example.A", Ok(1));
        assert_eq!(steps, vec![Step::Owned("org.example.A".to_string(), true)]);
        assert!(state.owns("org.example.A"));
        assert!(state.own("org.example.A").is_empty(), "a name wanted already is not asked for again");
    }

    #[test]
    fn a_name_that_is_taken_is_waited_for_and_announced_once() {
        let mut state = BusState::new();
        state.attach(1);
        state.connected();
        let steps = state.own("org.example.A");
        assert_eq!(steps, vec![Step::Request("org.example.A".to_string())]);
        let steps = state.request_reply("org.example.A", Ok(2));
        let Step::Warn { code, message } = &steps[0] else {
            panic!("a wait is announced: {steps:?}");
        };
        assert_eq!(*code, "W0022");
        assert!(message.contains("org.example.A") && message.contains("another program"), "{message}");
        assert!(state.request_reply("org.example.A", Ok(2)).is_empty(), "the same wait is announced once");
        let steps = state.name_acquired("org.example.A");
        assert_eq!(steps, vec![Step::Owned("org.example.A".to_string(), true)], "the name is handed over");
    }

    #[test]
    fn a_name_the_bus_refuses_is_dropped_with_a_warning() {
        let mut state = BusState::new();
        state.attach(1);
        state.connected();
        state.own("org.example.A");
        let steps = state.request_reply("org.example.A", Err("the name is invalid".to_string()));
        assert!(matches!(&steps[0], Step::Warn { code: "W0021", .. }), "{steps:?}");
        assert!(!state.owns("org.example.A"));
        let steps = state.own("org.example.A");
        assert_eq!(steps, vec![Step::Request("org.example.A".to_string())], "a refused name may be asked again");
    }

    #[test]
    fn a_name_not_asked_for_again_is_released_at_ready_and_one_asked_for_again_is_kept() {
        let mut state = BusState::new();
        state.attach(1);
        state.connected();
        state.own("org.example.Kept");
        state.own("org.example.Gone");
        state.request_reply("org.example.Kept", Ok(1));
        state.request_reply("org.example.Gone", Ok(1));
        state.ready(1);
        state.detach(1);
        state.attach(2);
        let asked_again = state.own("org.example.Kept");
        assert!(asked_again.is_empty(), "a name the shell owns is not requested twice");
        let steps = state.ready(2);
        assert!(steps.contains(&Step::Owned("org.example.Gone".to_string(), false)));
        assert!(steps.contains(&Step::Release("org.example.Gone".to_string())));
        assert!(!steps.iter().any(|s| matches!(s, Step::Release(n) if n == "org.example.Kept")), "{steps:?}");
        assert!(state.owns("org.example.Kept"));
        assert!(!state.owns("org.example.Gone"));
    }

    #[test]
    fn a_lost_connection_drops_the_calls_and_the_owned_names_and_the_next_one_requests_them_again() {
        let mut state = ready_state();
        state.own("org.example.A");
        state.request_reply("org.example.A", Ok(1));
        let (open, _) = state.arrive(true);
        state.detach(1);
        let (held, _) = state.arrive(true);
        let steps = state.lost();
        assert_eq!(steps, vec![Step::Owned("org.example.A".to_string(), false)]);
        assert!(!state.owns("org.example.A"));
        assert_eq!(state.answer(1, open), None, "an open call is dropped with the connection");
        state.attach(2);
        assert!(state.own("org.example.A").is_empty(), "no connection: the request waits for it");
        assert!(state.ready(2).is_empty(), "the calls that were held are dropped too");
        assert_eq!(state.answer(2, held), None);
        let steps = state.connected();
        assert_eq!(steps, vec![Step::Request("org.example.A".to_string())], "the names are requested again");
    }

    #[test]
    fn a_name_that_is_lost_is_not_owned_and_a_late_answer_for_it_is_no_news() {
        let name = "org.example.A";
        let mut state = ready_state();
        state.own(name);
        state.request_reply(name, Ok(1));
        state.detach(1);
        state.attach(2);
        let steps = state.ready(2);
        assert_eq!(
            steps,
            vec![Step::Owned(name.to_string(), false), Step::Release(name.to_string())],
            "generation 2 does not ask for the name: it is released once, and the loss is reported with it"
        );
        assert!(state.name_lost(name).is_empty(), "the loss was reported already");
        assert!(state.request_reply(name, Ok(1)).is_empty(), "the name is not wanted any more");
    }

    #[test]
    fn a_warning_while_no_generation_is_attached_is_written_when_one_is() {
        let mut state = BusState::new();
        state.attach(1);
        state.connected();
        state.own("org.example.A");
        state.detach(1);
        let steps = state.request_reply("org.example.A", Ok(2));
        assert!(steps.is_empty(), "no generation writes it now");
        let steps = state.attach(2);
        assert!(matches!(&steps[0], Step::Warn { code: "W0022", .. }), "{steps:?}");
    }

    /// Generation 1 owns `org.example.A`; generation 2 does not ask for it, so its release is sent; generation 3 asks
    /// for it again before the bus's `NameLost` for that release is read. Then the reply `reply` to the new request
    /// comes, and generation 4 does not ask for the name either. Returns the steps of the last `ready`.
    fn released_and_wanted_again(reply: Result<u32, String>) -> (BusState, Vec<Step>, Vec<Step>) {
        let name = "org.example.A";
        let mut state = ready_state();
        state.own(name);
        state.request_reply(name, Ok(1));
        state.detach(1);
        state.attach(2);
        let released = state.ready(2);
        assert!(released.contains(&Step::Release(name.to_string())), "generation 2 drops the name: {released:?}");
        state.detach(2);
        state.attach(3);
        assert_eq!(state.own(name), vec![Step::Request(name.to_string())], "generation 3 asks again");
        state.ready(3);
        state.name_lost(name);
        let answered = state.request_reply(name, reply);
        state.detach(3);
        state.attach(4);
        let dropped = state.ready(4);
        (state, answered, dropped)
    }

    #[test]
    fn a_name_lost_for_an_earlier_release_keeps_the_request_made_after_it() {
        let name = "org.example.A";
        let (_, answered, dropped) = released_and_wanted_again(Ok(1));
        assert_eq!(answered, vec![Step::Owned(name.to_string(), true)], "the reply to the new request is taken");
        assert!(
            dropped.contains(&Step::Owned(name.to_string(), false)),
            "generation 4 drops the owned name: {dropped:?}"
        );
        let releases = dropped.iter().filter(|s| matches!(s, Step::Release(n) if n == name)).count();
        assert_eq!(releases, 1, "the name the shell kept is released exactly once: {dropped:?}");
    }

    #[test]
    fn a_name_lost_for_an_earlier_release_keeps_a_queued_request_and_its_wait_is_announced() {
        let name = "org.example.A";
        let (_, answered, dropped) = released_and_wanted_again(Ok(2));
        assert!(
            matches!(&answered[..], [Step::Warn { code: "W0022", .. }]),
            "the queued request is answered with the wait warning: {answered:?}"
        );
        let releases = dropped.iter().filter(|s| matches!(s, Step::Release(n) if n == name)).count();
        assert_eq!(releases, 1, "the queued request is taken back once: {dropped:?}");
    }
}
