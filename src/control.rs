//! Decides when to start and stop the two programs. Nothing here touches Windows, so
//! the tests can cover all of it.

use std::mem;

use crate::icon::Look;
use crate::status::{Tv, TvState};

/// How long cast gets to stop. Killing it can leave the page on the TV.
pub const CAST_STOP_SECS: u32 = 90;
const FIRST_RETRY_SECS: u32 = 5;
const LONGEST_RETRY_SECS: u32 = 5 * 60;
/// A server that ran this long was fine, so its next restart is quick again.
const STABLE_SECS: u64 = 10 * 60;
/// A busy PC can make the server miss one check, so one means nothing.
const FROZEN_MISSES: u32 = 3;
/// How long the TV gets to turn on and join the network, once the page is up. A real one
/// took 12 seconds.
const TV_WAKE_SECS: u32 = 20;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The server answers.
    ServerReady,
    /// The server has had plenty of time to start, and still doesn't answer.
    ServerSlow,
    /// Whether a server that was fine still answers. float asks now and then.
    ServerChecked {
        answered: bool,
    },
    /// The server stopped, or couldn't be started.
    ServerExited {
        ran_secs: u64,
    },
    ServerRetryDue,
    PortInUse,
    CastExited {
        code: i32,
    },
    CastCantStart(String),
    /// What cast says about each TV now. Empty if it hasn't said.
    CastStatus(Vec<Tv>),
    /// float turned the TV off.
    TvTurnedOff,
    /// Whether the TV came back on, a while after the page went up.
    TvChecked {
        on: bool,
    },
    /// Another second has passed while cast was stopping.
    StopTick,
    Locked,
    Unlocked,
    CastNow,
    TogglePause,
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    StartServer,
    RetryServerIn(u32),
    /// It has nothing to clean up. `ServerExited` follows.
    KillServer,
    /// Leaves the TV alone if something else is on it.
    StartCast,
    /// Starts cast too, but replaces whatever is on the TV.
    TakeOver,
    /// Asks cast to stop, by closing its input.
    CloseCastInput,
    KillCast,
    TurnOffTv,
    /// `TvChecked` follows, unless cast stops first.
    CheckTvIn(u32),
    SavePaused(bool),
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Server {
    Starting,
    /// Still starting, but it's taking too long.
    Slow,
    Ready,
    Crashed,
    PortInUse,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cast {
    Off,
    Running,
    Stopping { secs: u32 },
}

pub struct Control {
    server: Server,
    /// How many checks in a row the server has missed.
    misses: u32,
    retry_secs: u32,
    cast: Cast,
    /// Why cast is off, if nobody asked for that. It isn't restarted by itself, because a
    /// fresh start ignores screed's quiet hours and could turn the TV on at night.
    cast_problem: Option<String>,
    /// Someone picked Cast now, so the next cast may replace whatever is on the TV.
    take_over: bool,
    /// What the running cast last said about each TV.
    tvs: Vec<Tv>,
    /// Cast was killed before it could take the page off the TV. The next cast replaces it.
    page_left: bool,
    /// Whether float knows a TV that it can turn off.
    can_turn_off_tv: bool,
    /// float turned the TV off, and hasn't checked since that casting turned it back on.
    tv_was_off: bool,
    /// A check is on its way for the running cast.
    checking_tv: bool,
    locked: bool,
    paused: bool,
    quitting: bool,
}

impl Control {
    /// `cast_leftover` is whether an earlier float's cast is still cleaning up.
    pub fn new(locked: bool, paused: bool, cast_leftover: bool) -> Self {
        Self {
            server: Server::Starting,
            misses: 0,
            retry_secs: FIRST_RETRY_SECS,
            cast: if cast_leftover {
                Cast::Stopping { secs: 0 }
            } else {
                Cast::Off
            },
            cast_problem: None,
            take_over: false,
            tvs: Vec::new(),
            page_left: false,
            can_turn_off_tv: false,
            tv_was_off: false,
            checking_tv: false,
            locked,
            paused,
            quitting: false,
        }
    }

    /// Turns the TV off once the page is off it, if that's because the PC was locked.
    pub fn turning_off_tv(mut self, can: bool) -> Self {
        self.can_turn_off_tv = can;
        self
    }

    pub fn handle(&mut self, event: Event) -> Vec<Action> {
        let mut actions = Vec::new();
        match event {
            Event::ServerReady => {
                self.server = Server::Ready;
                self.misses = 0;
            }
            Event::ServerChecked { answered } => {
                self.misses = if answered { 0 } else { self.misses + 1 };
                if self.misses >= FROZEN_MISSES && self.server == Server::Ready {
                    actions.push(Action::KillServer);
                }
            }
            Event::ServerSlow => {
                if self.server == Server::Starting {
                    self.server = Server::Slow;
                }
            }
            Event::ServerExited { ran_secs } => {
                self.server = Server::Crashed;
                if ran_secs >= STABLE_SECS {
                    self.retry_secs = FIRST_RETRY_SECS;
                }
                if !self.quitting {
                    actions.push(Action::RetryServerIn(self.retry_secs));
                }
                self.retry_secs = (self.retry_secs * 2).min(LONGEST_RETRY_SECS);
            }
            Event::ServerRetryDue => {
                if self.server == Server::Crashed && !self.quitting {
                    self.start_server(&mut actions);
                }
            }
            Event::PortInUse => self.server = Server::PortInUse,
            Event::CastExited { code } => {
                if self.cast == Cast::Running {
                    self.cast_problem = Some(format!("stopped by itself (exit code {code})"));
                }
                if self.is_stopping_cast() && self.should_turn_off_tv() {
                    actions.push(Action::TurnOffTv);
                }
                self.cast = Cast::Off;
            }
            Event::CastCantStart(why) => {
                self.cast = Cast::Off;
                self.cast_problem = Some(why);
            }
            Event::CastStatus(tvs) => self.tvs = tvs,
            Event::TvTurnedOff => self.tv_was_off = true,
            Event::TvChecked { on } => {
                if self.is_casting() && self.tv_was_off {
                    // Only one more try. The TV may be unplugged.
                    self.tv_was_off = false;
                    if !on && self.page_is_up() {
                        self.stop_cast(&mut actions); // It starts again once it's off.
                    }
                }
            }
            Event::StopTick => {
                if let Cast::Stopping { secs } = &mut self.cast {
                    *secs += 1;
                    if *secs == CAST_STOP_SECS {
                        self.page_left = true;
                        actions.push(Action::KillCast);
                    }
                }
            }
            Event::Locked => self.locked = true,
            Event::Unlocked => {
                self.locked = false;
                self.try_again(&mut actions);
            }
            Event::CastNow => {
                // Only someone at an unlocked PC can click this.
                self.locked = false;
                self.set_paused(false, &mut actions);
                self.try_again(&mut actions);
                self.take_over = true;
                self.stop_cast(&mut actions); // It starts again once it's off.
            }
            Event::TogglePause => {
                self.locked = false;
                self.set_paused(!self.paused, &mut actions);
                if !self.paused {
                    self.try_again(&mut actions);
                }
            }
            Event::Quit => self.quitting = true,
        }

        if self.locked || self.paused || self.quitting {
            self.stop_cast(&mut actions);
            self.take_over = false;
        }
        if !matches!(self.server, Server::Starting | Server::Ready) {
            // It could be a long wait, and someone may be watching something by then.
            self.take_over = false;
        }
        if self.cast == Cast::Off {
            if self.quitting {
                actions.push(Action::Exit);
            } else if self.wants_cast() && self.server == Server::Ready {
                self.cast = Cast::Running;
                self.page_left = false;
                self.tvs.clear();
                self.checking_tv = false;
                actions.push(if mem::take(&mut self.take_over) {
                    Action::TakeOver
                } else {
                    Action::StartCast
                });
            }
        }
        // A new cast should turn the TV back on, but sometimes the TV misses that.
        if self.tv_was_off && !self.checking_tv && self.is_casting() && self.page_is_up() {
            self.checking_tv = true;
            actions.push(Action::CheckTvIn(TV_WAKE_SECS));
        }
        actions
    }

    fn wants_cast(&self) -> bool {
        !self.locked && !self.paused && !self.quitting && self.cast_problem.is_none()
    }

    /// Not if the page wasn't up, because someone may be watching something else. cast's
    /// last word from before it was told to stop is still here.
    fn should_turn_off_tv(&self) -> bool {
        self.can_turn_off_tv && self.locked && !self.paused && !self.quitting && self.page_is_up()
    }

    fn page_is_up(&self) -> bool {
        !self.tvs.is_empty() && self.tvs.iter().all(|tv| tv.state == TvState::Casting)
    }

    fn start_server(&mut self, actions: &mut Vec<Action>) {
        self.server = Server::Starting;
        actions.push(Action::StartServer);
    }

    fn stop_cast(&mut self, actions: &mut Vec<Action>) {
        if self.cast == Cast::Running {
            self.cast = Cast::Stopping { secs: 0 };
            actions.push(Action::CloseCastInput);
        }
    }

    fn set_paused(&mut self, paused: bool, actions: &mut Vec<Action>) {
        if self.paused != paused {
            self.paused = paused;
            actions.push(Action::SavePaused(paused));
        }
    }

    /// Someone is here, so it's worth another go at whatever failed.
    fn try_again(&mut self, actions: &mut Vec<Action>) {
        self.cast_problem = None;
        if matches!(self.server, Server::Crashed | Server::PortInUse) && !self.quitting {
            self.retry_secs = FIRST_RETRY_SECS;
            self.start_server(actions);
        }
    }

    pub fn is_stopping_cast(&self) -> bool {
        matches!(self.cast, Cast::Stopping { .. })
    }

    pub fn is_casting(&self) -> bool {
        self.cast == Cast::Running
    }

    pub fn tvs(&self) -> &[Tv] {
        &self.tvs
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn server_status(&self) -> &'static str {
        match self.server {
            Server::Starting => "starting",
            Server::Slow => "started, but isn't answering",
            Server::Ready => "running",
            Server::Crashed => "stopped, will try again",
            Server::PortInUse => "its port is already in use",
        }
    }

    pub fn cast_status(&self) -> String {
        let status = match self.cast {
            Cast::Running => return self.tv_status(),
            Cast::Stopping { .. } => "stopping",
            Cast::Off if self.page_left => "had to be killed, so the TV may still show the page",
            Cast::Off if self.paused => "paused",
            Cast::Off if self.locked => "off while locked",
            Cast::Off => match &self.cast_problem {
                Some(why) => why,
                None => "waiting for the server",
            },
        };
        status.to_owned()
    }

    /// There's only room for one TV, so this picks the one that most needs a look.
    fn tv_status(&self) -> String {
        let find = |state| self.tvs.iter().find(|tv| tv.state == state);
        match find(TvState::Failed).or_else(|| find(TvState::Waiting)) {
            Some(tv) if self.tvs.len() > 1 => format!("{}: {}", tv.name, tv.text),
            Some(tv) => tv.text.clone(),
            None if self.tvs.is_empty() => "running, with no word on the TV yet".to_owned(),
            None if self.tvs.len() > 1 => "on every TV".to_owned(),
            None => "on the TV".to_owned(),
        }
    }

    pub fn look(&self) -> Look {
        let server_problem = matches!(
            self.server,
            Server::Slow | Server::Crashed | Server::PortInUse
        );
        let running = self.cast == Cast::Running;
        let tv_failed = running && self.tvs.iter().any(|tv| tv.state == TvState::Failed);
        if server_problem || self.cast_problem.is_some() || self.page_left || tv_failed {
            Look::Problem
        } else if running && self.page_is_up() {
            Look::Casting
        } else {
            Look::Idle
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unlocked, with the server and cast both running.
    fn casting() -> Control {
        let mut control = Control::new(false, false, false);
        assert_eq!(
            control.handle(Event::ServerReady),
            [Action::StartCast],
            "cast starts once the server answers"
        );
        assert_eq!(
            control.look(),
            Look::Idle,
            "cast hasn't said it's on the TV"
        );
        control.handle(tvs(&[TvState::Casting]));
        assert_eq!(control.look(), Look::Casting);
        control
    }

    fn tvs(states: &[TvState]) -> Event {
        let tv = |(number, state): (usize, &TvState)| Tv {
            name: format!("TV {number}"),
            state: *state,
            text: format!("{state:?}."),
        };
        Event::CastStatus(states.iter().enumerate().map(tv).collect())
    }

    const EXITED: Event = Event::CastExited { code: 0 };

    #[test]
    fn lock_stops_cast_and_unlock_starts_it() {
        let mut control = casting();
        assert_eq!(control.handle(Event::Locked), [Action::CloseCastInput]);
        assert_eq!(control.handle(EXITED), []);
        assert_eq!(control.cast_status(), "off while locked");
        assert_eq!(control.look(), Look::Idle);
        assert_eq!(control.handle(Event::Unlocked), [Action::StartCast]);
    }

    #[test]
    fn a_quick_unlock_waits_for_the_old_cast() {
        let mut control = casting();
        control.handle(Event::Locked);
        assert_eq!(control.handle(Event::Unlocked), []);
        assert_eq!(control.handle(EXITED), [Action::StartCast]);
    }

    #[test]
    fn a_quick_unlock_and_lock_leaves_cast_off() {
        let mut control = casting();
        control.handle(Event::Locked);
        control.handle(Event::Unlocked);
        assert_eq!(control.handle(Event::Locked), []);
        assert_eq!(control.handle(EXITED), []);
    }

    #[test]
    fn locking_turns_the_tv_off_once_the_page_is_off_it() {
        let mut control = casting().turning_off_tv(true);
        assert_eq!(control.handle(Event::Locked), [Action::CloseCastInput]);
        assert_eq!(control.handle(EXITED), [Action::TurnOffTv]);
        assert_eq!(control.handle(Event::Unlocked), [Action::StartCast]);
    }

    #[test]
    fn the_tv_stays_on_if_the_page_was_not_up() {
        use TvState::{Casting, Failed, Waiting};
        for states in [&[][..], &[Waiting], &[Failed], &[Casting, Waiting]] {
            let mut control = casting().turning_off_tv(true);
            control.handle(tvs(states));
            control.handle(Event::Locked);
            assert_eq!(control.handle(EXITED), [], "{states:?}");
        }
    }

    #[test]
    fn only_a_lock_turns_the_tv_off() {
        for (events, expected) in [
            (&[Event::TogglePause][..], &[][..]),
            (&[Event::TogglePause, Event::Locked], &[]),
            (&[Event::Quit], &[Action::Exit]),
            (&[Event::Locked, Event::Quit], &[Action::Exit]),
            (&[Event::CastNow], &[Action::TakeOver]),
            (&[Event::Locked, Event::Unlocked], &[Action::StartCast]),
            (&[Event::CastNow, Event::Locked], &[Action::TurnOffTv]),
        ] {
            let mut control = casting().turning_off_tv(true);
            for event in events {
                control.handle(event.clone());
            }
            assert_eq!(control.handle(EXITED), expected, "{events:?}");
        }
        let mut control = casting().turning_off_tv(true);
        assert_eq!(control.handle(EXITED), [], "it stopped by itself");
        assert_eq!(control.handle(Event::Locked), []);
    }

    /// Unlocked, after a lock that turned the TV off. The page is up again.
    fn casting_after_tv_was_off() -> Control {
        let mut control = casting().turning_off_tv(true);
        control.handle(Event::Locked);
        assert_eq!(control.handle(EXITED), [Action::TurnOffTv]);
        assert_eq!(control.handle(Event::TvTurnedOff), []);
        assert_eq!(control.handle(Event::Unlocked), [Action::StartCast]);
        assert_eq!(control.handle(tvs(&[TvState::Waiting])), []);
        assert_eq!(control.handle(tvs(&[TvState::Casting])), [CHECK_TV]);
        control
    }

    const CHECK_TV: Action = Action::CheckTvIn(TV_WAKE_SECS);
    const TV_ON: Event = Event::TvChecked { on: true };
    const TV_OFF: Event = Event::TvChecked { on: false };

    #[test]
    fn a_tv_that_stays_off_gets_one_more_cast() {
        let mut control = casting_after_tv_was_off();
        assert_eq!(control.handle(TV_OFF), [Action::CloseCastInput]);
        assert_eq!(control.handle(EXITED), [Action::StartCast]);
        assert_eq!(control.handle(tvs(&[TvState::Casting])), []);
        assert_eq!(control.handle(TV_OFF), []);
    }

    #[test]
    fn a_tv_that_came_on_is_left_alone() {
        let mut control = casting_after_tv_was_off();
        assert_eq!(control.handle(TV_ON), []);
        // The page coming and going doesn't bring another check.
        assert_eq!(control.handle(tvs(&[TvState::Failed])), []);
        assert_eq!(control.handle(tvs(&[TvState::Casting])), []);
    }

    #[test]
    fn a_tv_showing_something_else_is_left_alone() {
        let mut control = casting_after_tv_was_off();
        assert_eq!(control.handle(tvs(&[TvState::Waiting])), []);
        assert_eq!(control.handle(TV_OFF), []);
    }

    #[test]
    fn the_tv_is_checked_only_if_float_turned_it_off() {
        let mut control = casting().turning_off_tv(true);
        control.handle(Event::Locked);
        assert_eq!(control.handle(EXITED), [Action::TurnOffTv]);
        // It couldn't, so there's no `TvTurnedOff`.
        control.handle(Event::Unlocked);
        assert_eq!(control.handle(tvs(&[TvState::Casting])), []);
    }

    #[test]
    fn the_tv_is_checked_if_it_goes_off_after_the_page_is_up() {
        let mut control = casting().turning_off_tv(true);
        control.handle(Event::Locked);
        control.handle(EXITED);
        control.handle(Event::Unlocked);
        control.handle(tvs(&[TvState::Casting]));
        assert_eq!(control.handle(Event::TvTurnedOff), [CHECK_TV]);
    }

    #[test]
    fn a_check_that_a_lock_cut_short_happens_after_the_next_unlock() {
        let mut control = casting_after_tv_was_off();
        assert_eq!(control.handle(Event::Locked), [Action::CloseCastInput]);
        assert_eq!(control.handle(TV_OFF), []);
        // The TV is still off, so this can't turn it off again.
        assert_eq!(control.handle(EXITED), [Action::TurnOffTv]);
        assert_eq!(control.handle(Event::Unlocked), [Action::StartCast]);
        assert_eq!(control.handle(tvs(&[TvState::Casting])), [CHECK_TV]);
    }

    #[test]
    fn cast_now_gives_the_tv_its_time_again() {
        let mut control = casting_after_tv_was_off();
        assert_eq!(control.handle(Event::CastNow), [Action::CloseCastInput]);
        assert_eq!(control.handle(EXITED), [Action::TakeOver]);
        assert_eq!(control.handle(tvs(&[TvState::Casting])), [CHECK_TV]);
    }

    #[test]
    fn pausing_survives_a_lock_and_unlock() {
        let mut control = casting();
        assert_eq!(
            control.handle(Event::TogglePause),
            [Action::SavePaused(true), Action::CloseCastInput]
        );
        control.handle(EXITED);
        control.handle(Event::Locked);
        assert_eq!(control.handle(Event::Unlocked), []);
        assert_eq!(control.cast_status(), "paused");
        assert_eq!(
            control.handle(Event::TogglePause),
            [Action::SavePaused(false), Action::StartCast]
        );
    }

    #[test]
    fn cast_now_resumes_if_paused() {
        let mut control = Control::new(false, true, false);
        assert_eq!(control.handle(Event::ServerReady), []);
        assert_eq!(
            control.handle(Event::CastNow),
            [Action::SavePaused(false), Action::TakeOver]
        );
    }

    #[test]
    fn cast_now_restarts_a_running_cast() {
        let mut control = casting();
        assert_eq!(control.handle(Event::CastNow), [Action::CloseCastInput]);
        assert_eq!(control.handle(Event::CastNow), []);
        assert_eq!(control.handle(EXITED), [Action::TakeOver]);
    }

    #[test]
    fn only_the_cast_right_after_cast_now_takes_over() {
        let mut control = casting();
        control.handle(Event::CastNow);
        assert_eq!(control.handle(EXITED), [Action::TakeOver]);
        control.handle(Event::Locked);
        control.handle(EXITED);
        assert_eq!(control.handle(Event::Unlocked), [Action::StartCast]);

        // The PC was locked, or casting paused, before the old cast had stopped.
        for (stop, start) in [
            (Event::Locked, Event::Unlocked),
            (Event::TogglePause, Event::TogglePause),
        ] {
            let mut control = casting();
            control.handle(Event::CastNow);
            control.handle(stop);
            control.handle(start);
            assert_eq!(control.handle(EXITED), [Action::StartCast]);
        }
    }

    #[test]
    fn cast_now_takes_over_only_if_the_server_starts_soon() {
        let crashed = || {
            let mut control = Control::new(false, false, false);
            control.handle(Event::ServerExited { ran_secs: 1 });
            assert_eq!(control.handle(Event::CastNow), [Action::StartServer]);
            control
        };
        assert_eq!(crashed().handle(Event::ServerReady), [Action::TakeOver]);

        for problem in [
            Event::ServerSlow,
            Event::ServerExited { ran_secs: 1 },
            Event::PortInUse,
        ] {
            let mut control = crashed();
            control.handle(problem);
            control.handle(Event::ServerRetryDue);
            assert_eq!(control.handle(Event::ServerReady), [Action::StartCast]);
        }
    }

    #[test]
    fn a_cast_that_exits_by_itself_waits_for_someone() {
        for (wake, start) in [
            (Event::Unlocked, Action::StartCast),
            (Event::CastNow, Action::TakeOver),
        ] {
            let mut control = casting();
            assert_eq!(control.handle(Event::CastExited { code: 1 }), []);
            assert_eq!(control.look(), Look::Problem);
            assert!(control.cast_status().contains("exit code 1"));
            // Not even a restarted server brings it back.
            control.handle(Event::ServerExited { ran_secs: 1 });
            control.handle(Event::ServerRetryDue);
            assert_eq!(control.handle(Event::ServerReady), []);
            assert_eq!(control.handle(wake), [start]);
            assert_eq!(control.look(), Look::Idle);
        }
    }

    #[test]
    fn cast_is_killed_only_after_the_time_limit() {
        let mut control = casting();
        control.handle(Event::Locked);
        for _ in 1..CAST_STOP_SECS {
            assert_eq!(control.handle(Event::StopTick), []);
        }
        assert_eq!(control.handle(Event::StopTick), [Action::KillCast]);
        assert_eq!(control.handle(Event::StopTick), []);
        assert!(control.is_stopping_cast(), "until it has really exited");
    }

    #[test]
    fn a_killed_cast_is_a_problem_until_the_next_one() {
        let mut control = casting();
        control.handle(Event::Locked);
        for _ in 0..CAST_STOP_SECS {
            control.handle(Event::StopTick);
        }
        control.handle(Event::CastExited { code: 1 });
        assert_eq!(control.look(), Look::Problem);
        assert!(control.cast_status().contains("TV may still show"));
        assert_eq!(control.handle(Event::Unlocked), [Action::StartCast]);
        assert_eq!(control.look(), Look::Idle);
    }

    #[test]
    fn the_icon_is_green_only_with_the_page_on_every_tv() {
        use TvState::{Casting, Failed, Waiting};
        let mut control = casting();
        for (states, look, status) in [
            (&[Casting][..], Look::Casting, "on the TV"),
            (&[Waiting], Look::Idle, "Waiting."),
            (&[Failed], Look::Problem, "Failed."),
            (&[Casting, Casting], Look::Casting, "on every TV"),
            (&[Casting, Waiting], Look::Idle, "TV 1: Waiting."),
            (&[Waiting, Casting, Failed], Look::Problem, "TV 2: Failed."),
            (&[], Look::Idle, "running, with no word on the TV yet"),
        ] {
            assert_eq!(control.handle(tvs(states)), []);
            assert_eq!(control.look(), look, "{states:?}");
            assert_eq!(control.cast_status(), status);
        }
    }

    #[test]
    fn what_cast_said_is_forgotten_once_it_stops() {
        let mut control = casting();
        control.handle(tvs(&[TvState::Failed]));
        control.handle(Event::Locked);
        assert_eq!(control.look(), Look::Idle);
        assert_eq!(control.cast_status(), "stopping");
        control.handle(EXITED);
        assert_eq!(control.look(), Look::Idle);
        control.handle(Event::Unlocked);
        assert_eq!(control.look(), Look::Idle);
        assert!(control.tvs().is_empty());
    }

    #[test]
    fn a_server_that_does_not_answer_is_a_problem_until_it_does() {
        let mut control = Control::new(false, false, false);
        assert_eq!(control.look(), Look::Idle);
        assert_eq!(control.handle(Event::ServerSlow), []);
        assert_eq!(control.look(), Look::Problem);
        assert!(control.server_status().contains("isn't answering"));
        assert_eq!(control.handle(Event::ServerReady), [Action::StartCast]);
        assert_eq!(control.look(), Look::Idle);
        // A warning that was already on its way changes nothing.
        control.handle(Event::ServerSlow);
        assert_eq!(control.look(), Look::Idle);
    }

    #[test]
    fn someone_being_here_retries_a_crashed_server_at_once() {
        for wake in [Event::Unlocked, Event::CastNow] {
            let mut control = Control::new(false, false, false);
            for _ in 0..5 {
                control.handle(Event::ServerExited { ran_secs: 1 });
                control.handle(Event::ServerRetryDue);
            }
            control.handle(Event::ServerExited { ran_secs: 1 });
            assert_eq!(control.handle(wake), [Action::StartServer]);
            // The old timer may still go off, but it's already starting.
            assert_eq!(control.handle(Event::ServerRetryDue), []);
            assert_eq!(
                control.handle(Event::ServerExited { ran_secs: 1 }),
                [Action::RetryServerIn(5)],
                "the waits start over"
            );
        }
    }

    #[test]
    fn a_crashing_server_is_restarted_more_and_more_slowly() {
        let mut control = casting();
        let mut waits = Vec::new();
        for _ in 0..8 {
            // The running cast is left alone: it copes with a missing server.
            match control.handle(Event::ServerExited { ran_secs: 1 })[..] {
                [Action::RetryServerIn(secs)] => waits.push(secs),
                ref other => panic!("{other:?}"),
            }
            assert_eq!(control.handle(Event::ServerRetryDue), [Action::StartServer]);
        }
        assert_eq!(waits, [5, 10, 20, 40, 80, 160, 300, 300]);
        assert_eq!(
            control.handle(Event::ServerExited { ran_secs: 3600 }),
            [Action::RetryServerIn(5)]
        );
    }

    #[test]
    fn a_frozen_server_is_restarted_and_cast_is_left_alone() {
        const ANSWERED: Event = Event::ServerChecked { answered: true };
        const MISSED: Event = Event::ServerChecked { answered: false };
        let mut control = casting();
        for event in [MISSED, MISSED, ANSWERED, MISSED, MISSED] {
            assert_eq!(control.handle(event), []);
        }
        assert_eq!(control.look(), Look::Casting, "that could be a busy PC");
        assert_eq!(control.handle(MISSED), [Action::KillServer]);
        assert_eq!(
            control.handle(Event::ServerExited { ran_secs: 3600 }),
            [Action::RetryServerIn(5)]
        );
        assert_eq!(control.look(), Look::Problem);
        // A late answer about the old one changes nothing.
        assert_eq!(control.handle(MISSED), []);
        assert_eq!(control.handle(Event::ServerRetryDue), [Action::StartServer]);
        assert_eq!(control.handle(Event::ServerReady), []);
        assert_eq!(control.look(), Look::Casting);
        assert_eq!(control.handle(MISSED), [], "the count starts over");
    }

    #[test]
    fn a_port_in_use_is_not_retried_until_someone_is_here() {
        let mut control = Control::new(false, false, false);
        assert_eq!(control.handle(Event::PortInUse), []);
        assert_eq!(control.look(), Look::Problem);
        assert_eq!(control.handle(Event::ServerRetryDue), []);
        assert_eq!(control.handle(Event::Locked), []);
        assert_eq!(control.handle(Event::Unlocked), [Action::StartServer]);
        assert_eq!(control.handle(Event::ServerReady), [Action::StartCast]);
    }

    #[test]
    fn quit_waits_for_cast() {
        let mut control = casting();
        assert_eq!(control.handle(Event::Quit), [Action::CloseCastInput]);
        assert_eq!(control.handle(Event::Unlocked), []);
        assert_eq!(control.handle(EXITED), [Action::Exit]);
    }

    #[test]
    fn quit_is_immediate_if_cast_is_off() {
        let mut control = Control::new(false, true, false);
        assert_eq!(control.handle(Event::Quit), [Action::Exit]);
    }

    #[test]
    fn a_leftover_cast_finishes_before_a_new_one_starts() {
        let mut control = Control::new(false, false, true);
        assert_eq!(control.handle(Event::ServerReady), []);
        assert_eq!(control.handle(EXITED), [Action::StartCast]);
    }

    #[test]
    fn nothing_is_cast_if_float_starts_while_locked() {
        let mut control = Control::new(true, false, false);
        assert_eq!(control.handle(Event::ServerReady), []);
        assert_eq!(control.handle(Event::Unlocked), [Action::StartCast]);
    }
}
