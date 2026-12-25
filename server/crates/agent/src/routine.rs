//! Conversations a routine starts, and the schedule tool that proposes one.

use crate::session::{Meta, Sender, Session};
use crate::{Engine, Error, TurnState, error as err};
use config::Mode;
use routines::Routine;

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Reads a schedule call into the routine it proposes.
pub(crate) fn scheduled(a: &tools::ScheduleArgs) -> Result<Routine, String> {
    let mut r = Routine {
        name: a.name.clone(),
        prompt: a.prompt.clone(),
        repeat: a.repeat.clone(),
        time: a.time.clone(),
        date: a.date.clone(),
        mode: Mode::from(a.mode.as_str()),
        enabled: true,
        catch_up: a.catch_up.unwrap_or(true),
        ..Routine::default()
    };
    if a.repeat == routines::WEEKLY {
        let day = DAYS.iter().position(|d| d.eq_ignore_ascii_case(&a.day));
        let Some(day) = day else {
            return Err("schedule: day must be a day of the week, such as monday".into());
        };
        r.day = day as i64;
    }
    r.check().map_err(|e| format!("schedule: {e}"))?;
    Ok(r)
}

/// A 24 hour HH:MM as a 12 hour clock reads it.
fn clock(time: &str) -> String {
    let parsed = time.split_once(':').and_then(|(h, m)| {
        let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
        (h < 24 && m < 60).then_some((h, m))
    });
    let Some((h, m)) = parsed else {
        return time.to_owned();
    };
    let half = if h < 12 { "AM" } else { "PM" };
    format!("{}:{m:02} {half}", (h + 11) % 12 + 1)
}

/// The routine as the permission card shows it.
pub(crate) fn proposal(r: &Routine) -> String {
    let day = usize::try_from(r.day).ok().and_then(|d| DAYS.get(d));
    let when = match r.repeat.as_str() {
        routines::DAILY => "Every day".to_owned(),
        routines::WEEKDAYS => "Weekdays".to_owned(),
        routines::WEEKLY => format!("Every {}", day.copied().unwrap_or_default()),
        routines::ONCE => format!("Once on {}", r.date),
        _ => String::new(),
    };
    let mode = match r.mode {
        Mode::Ask => "Ask",
        Mode::Allowlist => "Allowlist",
        Mode::Full => "Full auto",
        Mode::Other(_) => "",
    };
    format!(
        "{} · {when} at {} · {mode}\n\n{}",
        r.name,
        clock(&r.time),
        r.prompt
    )
}

impl Engine {
    /// Starts a conversation for a routine, which works in `mode`.
    pub(crate) fn start_routine(
        &self,
        project: &str,
        title: &str,
        prompt: &str,
        mode: &Mode,
    ) -> (String, Option<String>) {
        let s = match self.start_session(project) {
            Ok(s) => s,
            Err(e) => return (String::new(), Some(e.message)),
        };
        {
            let mut inner = s.lock();
            inner.doc.routine_mode = mode.clone();
            inner.doc.title = store::title(title);
            inner.doc.named = true;
        }
        if let Err(e) = self.deliver(&s, Sender::default(), prompt, Vec::new(), Meta::new()) {
            return (s.id.clone(), Some(e.message));
        }
        self.save(&s);
        (s.id.clone(), None)
    }

    /// Changes the mode of a conversation a routine started. Any other follows
    /// the global one.
    pub(crate) fn change_routine_mode(&self, id: &str, mode: Mode) -> Result<(), Error> {
        let s = self.session(id)?;
        if matches!(mode, Mode::Other(_)) {
            return Err(err::bad_permissions());
        }
        {
            let mut inner = s.lock();
            if inner.doc.routine_mode.as_str().is_empty() {
                return Err(err::follows_global());
            }
            inner.doc.routine_mode = mode;
        }
        self.save(&s);
        Ok(())
    }

    /// Saves an approved proposal in the conversation's project.
    pub(crate) fn create_routine(&self, s: &Session, mut r: Routine) -> Result<String, String> {
        let Some(store) = self.routines.get() else {
            return Err("schedule: routines are not running in this harness".into());
        };
        r.project = s.lock().doc.project.clone();
        let saved = store.save(r).map_err(|e| format!("schedule: {e}"))?;
        let (year, month, day, hour, minute, _) = saved.next.civil();
        Ok(format!(
            "routine saved, next run {year:04}-{month:02}-{day:02} {hour:02}:{minute:02}"
        ))
    }
}

impl routines::Runner for Engine {
    fn run_prompt(
        &self,
        project: &str,
        title: &str,
        prompt: &str,
        mode: &Mode,
    ) -> (String, Option<String>) {
        self.start_routine(project, title, prompt, mode)
    }

    fn running(&self, session: &str) -> bool {
        self.state_held(session) != TurnState::Idle
    }
}
