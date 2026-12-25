//! A bash call: waited on until it ends, its timeout passes or it moves to the
//! background, where the person can also move or stop it.

use crate::procs::{Running, TAIL_INDENT, last_lines};
use crate::session::{Meta, Session, meta};
use crate::{Engine, Error, error as err};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;

/// What the person can do with a bash call that is still being waited on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Background,
    Stop,
}

/// How the wait on a command ended.
enum Ended {
    Done,
    Stopped,
    TimedOut,
    Background(String),
}

fn started_meta(command: &str, process: &str, spill: &str) -> Meta {
    meta([
        ("command", json!(command)),
        ("process", json!(process)),
        ("background", Value::Bool(true)),
        ("spill", json!(spill)),
    ])
}

impl Engine {
    pub(crate) fn run_bash(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        runner: &tools::Runner,
        call: &llm::ToolCall,
    ) -> Result<tools::Outcome, String> {
        let raw = &call.function.arguments;
        let args: tools::RunShellArgs = tools::args::decode("bash", raw)?;
        if !args.background {
            let timeout = runner.shell_timeout(raw);
            return self.watch_bash(cancel, s, runner, &call.id, &args, timeout);
        }
        // It outlives the turn, so it runs under the harness's own token.
        let pr = self
            .procs
            .start(&self.shutdown, runner, &s.id, &call.id, &args)?;
        Ok(tools::Outcome {
            output: prompts::bash_started(&pr.id, pr.pid, &pr.spill),
            meta: Some(started_meta(&args.command, &pr.id, &pr.spill)),
            ..tools::Outcome::default()
        })
    }

    fn watch_bash(
        &self,
        cancel: &CancellationToken,
        s: &Session,
        runner: &tools::Runner,
        call: &str,
        args: &tools::RunShellArgs,
        timeout: Duration,
    ) -> Result<tools::Outcome, String> {
        let pr = self
            .procs
            .watch(&self.shutdown, runner, &s.id, call, args)?;
        let (tell, mut actions) = mpsc::channel(1);
        s.lock().shells.insert(call.to_owned(), tell);

        let began = Instant::now();
        let after = runner.background_after;
        let moves = !after.is_zero() && after < timeout;
        let ended = self.handle.block_on(async {
            tokio::select! {
                biased;
                () = pr.done.cancelled() => Ended::Done,
                () = cancel.cancelled() => Ended::Stopped,
                () = sleep(timeout) => Ended::TimedOut,
                () = sleep(after), if moves => {
                    Ended::Background(format!("Still running after {}s", after.as_secs()))
                }
                Some(action) = actions.recv() => match action {
                    Action::Stop => {
                        let _ = pr.handle().stop_because("stopped by the user");
                        Ended::Stopped
                    }
                    Action::Background => Ended::Background(format!(
                        "The user moved it to the background after {}s",
                        began.elapsed().as_secs()
                    )),
                },
            }
        });
        s.lock().shells.remove(call);

        Ok(match ended {
            Ended::Done => self.end_bash(runner, &pr, args, false, false),
            Ended::Stopped => {
                let _ = pr.handle().stop();
                self.end_bash(runner, &pr, args, false, true)
            }
            Ended::TimedOut => {
                let _ = pr.handle().stop();
                self.end_bash(runner, &pr, args, true, false)
            }
            Ended::Background(why) => {
                if !self.procs.promote(&pr) {
                    return Ok(self.end_bash(runner, &pr, args, false, false));
                }
                let (out, _) = pr.handle().output(runner.output_limit);
                let record = pr.record();
                let spill = pr.handle().spill_path().unwrap_or_default();
                tools::Outcome {
                    output: prompts::bash_moved(
                        &why,
                        &record.id,
                        record.pid,
                        out.trim_end_matches('\n'),
                    ),
                    meta: Some(started_meta(&args.command, &record.id, spill)),
                    ..tools::Outcome::default()
                }
            }
        })
    }

    /// The result of a command that was waited on to its end.
    fn end_bash(
        &self,
        runner: &tools::Runner,
        pr: &Arc<Running>,
        args: &tools::RunShellArgs,
        timed_out: bool,
        stopped: bool,
    ) -> tools::Outcome {
        self.handle.block_on(pr.done.cancelled());
        let exit = tools::Exit {
            timed_out,
            stopped,
            ..pr.exit()
        };
        let out = pr.handle().result(runner.output_limit, exit);
        if !timed_out && !stopped && exit.code == 0 {
            runner.note_shell_reads(&args.command);
        }
        out
    }

    /// Moves a bash call that is still waited on to the background, or stops it.
    pub(crate) fn act_on_shell(&self, id: &str, call: &str, action: &str) -> Result<(), Error> {
        let action = match action {
            "background" => Action::Background,
            "stop" => Action::Stop,
            other => {
                return Err(err::invalid(format!(
                    "Unknown action {}: use background or stop",
                    gostd::quote(other)
                )));
            }
        };
        let s = self.session(id)?;
        let Some(actions) = s.lock().shells.get(call).cloned() else {
            return Err(err::no_shell());
        };
        let _ = actions.try_send(action);
        Ok(())
    }

    /// The background commands of a session and the last lines of each.
    pub(crate) fn list_processes(&self, s: &Session) -> tools::Outcome {
        let procs = self.procs.list(&s.id);
        if procs.is_empty() {
            return crate::ask::said(prompts::no_commands());
        }
        let mut out = String::new();
        for pr in procs {
            out += &format!("{}: {} (pid {}) {}", pr.id, pr.command, pr.pid, pr.status);
            if pr.status == "running" {
                let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
                let started = Duration::from_millis(u64::try_from(pr.started_at).unwrap_or(0));
                let ran = Duration::from_secs(now.saturating_sub(started).as_secs());
                out += &format!(
                    ", running for {}, {} bytes",
                    gostd::time::duration_text(ran),
                    pr.bytes
                );
            } else if let Some(code) = pr.exit_code {
                out += &format!(", exit {code}, {} bytes", pr.bytes);
            }
            out.push('\n');
            let (lines, _) = last_lines(pr.tail.as_deref().unwrap_or_default());
            for line in lines {
                out += TAIL_INDENT;
                out += &line;
                out.push('\n');
            }
        }
        crate::ask::said(out.trim_end_matches('\n'))
    }
}
