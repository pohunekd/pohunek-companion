//! The manager kit install through the board's command line (`hofmistr`):
//! the read-only `setup plan --json`, then `setup apply` for exactly the plan
//! the owner saw. The wire types read only the fields the panel shows; every
//! text from the command is cleaned and clipped before it reaches the UI.
//! No UI dependency; a command runs only when the caller asks for it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::badge::{clip_display, sanitize};
use crate::setup::{locate_program, run};

/// Where a GUI launched from the desktop may find the command when it is not
/// on `PATH`.
const FALLBACK_DIRS: [&str; 1] = ["~/.local/bin"];
const PLAN_SCHEMA: &str = "setup-plan.v1";
const APPLY_SCHEMA: &str = "setup-apply.v1";
const PLAN_ARGS: [&str; 3] = ["setup", "plan", "--json"];
/// The only refusal `setup apply` reports in its final document.
const REFUSED_PLAN_CHANGED: &str = "plan_changed";
/// `setup apply` exit code when a step is blocked: stdout is a plan then.
const EXIT_BLOCKED: i32 = 3;
/// Length of a plan id: the sha256 of the plan, in lowercase hex.
const PLAN_ID_LEN: usize = 64;
/// Characters of a plan id shown in prose; the full id is in the command.
const PLAN_ID_SHORT: usize = 12;

/// Where the board command is: `kit.bin` as configured, then `~/.local/bin`
/// for a bare name. `Err` carries the configured value for the message.
pub fn locate_kit(program: &str, login_shell_timeout: Duration) -> Result<PathBuf, String> {
    locate_program(program, login_shell_timeout, &FALLBACK_DIRS)
}

/// A plan id the companion accepts: exactly 64 lowercase hex characters.
/// Only such an id is passed to `--expect-plan`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanId(String);

impl PlanId {
    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == PLAN_ID_LEN && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The first characters, for prose.
    pub fn short(&self) -> &str {
        &self.0[..PLAN_ID_SHORT]
    }
}

/// A plan step's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanStepState {
    /// Apply runs it.
    Todo,
    /// Already in place; apply skips it.
    Done,
    /// It cannot run on this machine; `detail` says why.
    Blocked,
}

impl PlanStepState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Todo => "to do",
            Self::Done => "done",
            Self::Blocked => "blocked",
        }
    }
}

/// One step of a plan, cleaned for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    pub id: String,
    pub state: PlanStepState,
    pub detail: String,
    /// The programs the step runs, each argv joined with spaces; shown, never
    /// run by the companion.
    pub commands: Vec<String>,
}

/// `setup plan --json`, cleaned for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitPlan {
    pub plan_id: PlanId,
    pub platform: String,
    /// The command's own verdict: no step is blocked.
    pub ready: bool,
    pub steps: Vec<PlanStep>,
}

impl KitPlan {
    /// Run is offered only for a plan the command calls ready and in which no
    /// step is blocked; either fact alone keeps it disabled.
    pub fn can_apply(&self) -> bool {
        self.ready
            && self
                .steps
                .iter()
                .all(|step| step.state != PlanStepState::Blocked)
    }
}

#[derive(Deserialize)]
struct WirePlan {
    schema: String,
    platform: String,
    plan_id: String,
    ready: bool,
    steps: Vec<WirePlanStep>,
}

#[derive(Deserialize)]
struct WirePlanStep {
    id: String,
    state: PlanStepState,
    detail: String,
    commands: Vec<Vec<String>>,
}

/// Parses the plan document (the whole stdout of `setup plan --json`).
pub fn parse_plan(stdout: &str, max_chars: usize) -> Result<KitPlan, String> {
    let wire: WirePlan = serde_json::from_str(stdout.trim()).map_err(|err| {
        format!(
            "unexpected plan output: {}",
            clean(&err.to_string(), max_chars)
        )
    })?;
    if wire.schema != PLAN_SCHEMA {
        return Err(format!(
            "unsupported plan format {:?}; this companion reads {PLAN_SCHEMA}",
            clean(&wire.schema, max_chars)
        ));
    }
    let plan_id = PlanId::parse(&wire.plan_id)
        .ok_or_else(|| "the plan id is not a sha256 hex string".to_owned())?;
    Ok(KitPlan {
        plan_id,
        platform: clean(&wire.platform, max_chars),
        ready: wire.ready,
        steps: wire
            .steps
            .into_iter()
            .map(|step| PlanStep {
                id: clean(&step.id, max_chars),
                state: step.state,
                detail: clean(&step.detail, max_chars),
                commands: step
                    .commands
                    .iter()
                    .map(|argv| clean(&argv.join(" "), max_chars))
                    .collect(),
            })
            .collect(),
    })
}

/// A step's result in the final document of `setup apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApplyStepState {
    Done,
    Failed,
    Unchanged,
    Skipped,
}

impl ApplyStepState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Unchanged => "unchanged",
            Self::Skipped => "skipped",
        }
    }
}

/// One step of an apply run, cleaned for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyStep {
    pub id: String,
    pub state: ApplyStepState,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<u64>,
    /// Why a failed step failed; empty otherwise.
    pub detail: String,
}

/// The final document of an apply run that started, cleaned for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyReport {
    /// Every step finished and the command exited 0.
    pub ok: bool,
    pub steps: Vec<ApplyStep>,
    /// What a failed run removed again.
    pub rolled_back: Vec<String>,
    /// What a failed run could not remove, with the reason.
    pub rollback_failed: Vec<String>,
    /// Steps that ran and are never undone.
    pub not_rolled_back: Vec<String>,
}

/// What one `setup apply` call came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// The run started; the report says per step how it went.
    Finished(ApplyReport),
    /// Refused before anything ran: the machine's plan is no longer the one
    /// shown. `current` is the plan id the command computed.
    PlanChanged { current: Option<PlanId> },
    /// Refused before anything ran: a step is blocked now. The command
    /// printed its current plan.
    Blocked(KitPlan),
    /// No result document: a usage error, a crash, or output the companion
    /// cannot read.
    Failed(String),
    /// The run was killed at `setup.install_timeout_secs`: steps may have run,
    /// and the command's own rollback did not.
    TimedOut(String),
}

#[derive(Deserialize)]
struct WireApply {
    schema: String,
    ok: bool,
    #[serde(default)]
    refused: Option<String>,
    #[serde(default)]
    plan_id: Option<String>,
    steps: Vec<WireApplyStep>,
    rolled_back: Vec<String>,
    rollback_failed: Vec<String>,
    not_rolled_back: Vec<String>,
}

#[derive(Deserialize)]
struct WireApplyStep {
    id: String,
    state: ApplyStepState,
    #[serde(default)]
    exit_code: Option<i64>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    detail: Option<String>,
}

/// Reads the result of one `setup apply` run from its exit code and output.
/// Exit 3 prints the current plan instead of a result; every other run ends
/// with the final document on the last non-empty stdout line, after the
/// progress lines. Anything else is a failure with the command's own error
/// text, never a silent success.
pub fn interpret_apply(
    code: Option<i32>,
    stdout: &str,
    stderr: &str,
    max_chars: usize,
) -> ApplyOutcome {
    if code == Some(EXIT_BLOCKED) {
        return match parse_plan(stdout, max_chars) {
            Ok(plan) => ApplyOutcome::Blocked(plan),
            Err(err) => ApplyOutcome::Failed(failure_text(code, stderr, &err, max_chars)),
        };
    }
    let last = stdout.lines().rev().find(|line| !line.trim().is_empty());
    let wire = match last.map(serde_json::from_str::<WireApply>) {
        Some(Ok(wire)) if wire.schema == APPLY_SCHEMA => wire,
        Some(Ok(wire)) => {
            let err = format!(
                "unsupported result format {:?}; this companion reads {APPLY_SCHEMA}",
                clean(&wire.schema, max_chars)
            );
            return ApplyOutcome::Failed(failure_text(code, stderr, &err, max_chars));
        }
        Some(Err(err)) => {
            let err = format!("unexpected result output: {err}");
            return ApplyOutcome::Failed(failure_text(code, stderr, &err, max_chars));
        }
        None => {
            return ApplyOutcome::Failed(failure_text(
                code,
                stderr,
                "no result document",
                max_chars,
            ));
        }
    };
    match wire.refused.as_deref() {
        Some(REFUSED_PLAN_CHANGED) => {
            return ApplyOutcome::PlanChanged {
                current: wire.plan_id.as_deref().and_then(PlanId::parse),
            };
        }
        Some(other) => {
            let err = format!("refused: {}", clean(other, max_chars));
            return ApplyOutcome::Failed(failure_text(code, stderr, &err, max_chars));
        }
        None => {}
    }
    let list = |items: Vec<String>| -> Vec<String> {
        items.iter().map(|item| clean(item, max_chars)).collect()
    };
    ApplyOutcome::Finished(ApplyReport {
        ok: wire.ok && code == Some(0),
        steps: wire
            .steps
            .into_iter()
            .map(|step| ApplyStep {
                id: clean(&step.id, max_chars),
                state: step.state,
                exit_code: step.exit_code,
                duration_ms: step.duration_ms,
                detail: step
                    .detail
                    .map(|detail| clean(&detail, max_chars))
                    .unwrap_or_default(),
            })
            .collect(),
        rolled_back: list(wire.rolled_back),
        rollback_failed: list(wire.rollback_failed),
        not_rolled_back: list(wire.not_rolled_back),
    })
}

/// The command's error text (stderr), or `fallback` with the exit code when
/// it printed none; cleaned and clipped.
fn failure_text(code: Option<i32>, stderr: &str, fallback: &str, max_chars: usize) -> String {
    let exit = code.map_or_else(|| "a signal".to_owned(), |code| format!("exit code {code}"));
    if stderr.trim().is_empty() {
        clean(&format!("{fallback} ({exit})"), max_chars)
    } else {
        clean(&format!("{} ({exit})", stderr.trim()), max_chars)
    }
}

fn clean(text: &str, max_chars: usize) -> String {
    clip_display(&sanitize(text), max_chars)
}

/// The plan command as the owner would type it.
pub fn plan_command_line(cli: &Path) -> String {
    format!("{} {}", display_name(cli), PLAN_ARGS.join(" "))
}

fn apply_args(plan: &PlanId) -> [&str; 6] {
    [
        "setup",
        "apply",
        "--yes",
        "--expect-plan",
        plan.as_str(),
        "--json",
    ]
}

/// The apply command as the owner would type it.
pub fn apply_command_line(cli: &Path, plan: &PlanId) -> String {
    format!("{} {}", display_name(cli), apply_args(plan).join(" "))
}

fn display_name(cli: &Path) -> String {
    clean(&cli.display().to_string(), usize::MAX)
}

/// `setup plan --json`, bounded by `timeout`. It writes nothing.
pub fn kit_plan(cli: &Path, timeout: Duration, max_chars: usize) -> Result<KitPlan, String> {
    let captured = run(cli, &PLAN_ARGS, timeout).map_err(|err| clean(&err, max_chars))?;
    if !captured.success {
        return Err(failure_text(
            captured.code,
            &captured.stderr,
            "the plan command failed",
            max_chars,
        ));
    }
    parse_plan(&captured.stdout, max_chars)
}

/// `setup apply --yes --expect-plan <plan> --json`, one fixed argv, bounded
/// by `timeout`.
pub fn kit_apply(cli: &Path, plan: &PlanId, timeout: Duration, max_chars: usize) -> ApplyOutcome {
    let started = Instant::now();
    match run(cli, &apply_args(plan), timeout) {
        Ok(captured) => {
            interpret_apply(captured.code, &captured.stdout, &captured.stderr, max_chars)
        }
        // `run` fails after the deadline only by killing the process group.
        Err(err) if started.elapsed() >= timeout => ApplyOutcome::TimedOut(clean(&err, max_chars)),
        Err(err) => ApplyOutcome::Failed(clean(&err, max_chars)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "3f5a9c0e7b1d2468ace013579bdf2468ace013579bdf2468ace013579bdf2468";
    const MAX: usize = 400;

    fn plan_json(ready: bool, blocked: bool) -> String {
        let health = if blocked {
            r#"{"id":"health","state":"blocked","detail":"no service manager","commands":[]}"#
        } else {
            r#"{"id":"health","state":"todo","detail":"wait for the board","commands":[["curl","-s","http://127.0.0.1:1/"]]}"#
        };
        format!(
            r#"{{"schema":"setup-plan.v1","platform":"linux","plan_id":"{ID}","ready":{ready},"steps":[
                {{"id":"config","state":"done","detail":"host.toml exists","commands":[]}},
                {{"id":"source","state":"todo","detail":"fetch the pinned release","commands":[["git","clone","--depth","1","x"],["bun","install"]]}},
                {health}]}}"#
        )
    }

    #[test]
    fn a_ready_plan_parses_and_can_be_applied() {
        let plan = parse_plan(&plan_json(true, false), MAX).unwrap();
        assert_eq!(plan.plan_id.as_str(), ID);
        assert_eq!(plan.plan_id.short(), "3f5a9c0e7b1d");
        assert_eq!(plan.platform, "linux");
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(plan.steps[0].state, PlanStepState::Done);
        assert_eq!(
            plan.steps[1].commands,
            ["git clone --depth 1 x", "bun install"]
        );
        assert!(plan.can_apply());
    }

    #[test]
    fn a_blocked_step_keeps_run_disabled_even_when_ready_claims_otherwise() {
        let plan = parse_plan(&plan_json(false, true), MAX).unwrap();
        assert!(!plan.can_apply());
        assert_eq!(plan.steps[2].detail, "no service manager");
        assert!(!parse_plan(&plan_json(true, true), MAX).unwrap().can_apply());
        assert!(
            !parse_plan(&plan_json(false, false), MAX)
                .unwrap()
                .can_apply()
        );
    }

    #[test]
    fn foreign_or_malformed_plans_are_refused() {
        let other_schema = plan_json(true, false).replace("setup-plan.v1", "setup-plan.v2");
        assert!(
            parse_plan(&other_schema, MAX)
                .unwrap_err()
                .contains("setup-plan.v2")
        );
        for bad in [&ID[1..], &ID.to_uppercase(), "0; rm -rf ~"] {
            let json = plan_json(true, false).replace(ID, bad);
            assert!(parse_plan(&json, MAX).is_err(), "{bad}");
        }
        let unknown_state =
            plan_json(true, false).replace(r#""state":"todo""#, r#""state":"maybe""#);
        assert!(parse_plan(&unknown_state, MAX).is_err());
        assert!(parse_plan("not json", MAX).is_err());
    }

    #[test]
    fn step_text_is_cleaned_and_clipped() {
        let json = plan_json(true, false).replace(
            "fetch the pinned release",
            "fetch\\u001b[31m \\u202eevil\\nnext",
        );
        let plan = parse_plan(&json, MAX).unwrap();
        assert_eq!(plan.steps[1].detail, "fetch[31m evil next");
        let long = plan_json(true, false).replace("host.toml exists", &"x".repeat(50));
        let plan = parse_plan(&long, 10).unwrap();
        assert_eq!(plan.steps[0].detail.chars().count(), 10);
    }

    fn apply_line(ok: bool, failed: bool) -> String {
        let health = if failed {
            r#"{"id":"health","state":"failed","exit_code":1,"duration_ms":30000,"detail":"board did not answer"}"#
        } else {
            r#"{"id":"health","state":"done","duration_ms":800}"#
        };
        format!(
            r#"{{"schema":"setup-apply.v1","platform":"linux","ok":{ok},"steps":[{{"id":"config","state":"unchanged"}},{health}],"rolled_back":[],"rollback_failed":[],"not_rolled_back":["config"]}}"#
        )
    }

    #[test]
    fn apply_reads_the_final_document_after_progress_lines() {
        let progress =
            r#"{"schema":"setup-progress.v1","step":"health","event":"start","state":"running"}"#;
        let stdout = format!("{progress}\n{}\n\n", apply_line(true, false));
        let ApplyOutcome::Finished(report) = interpret_apply(Some(0), &stdout, "", MAX) else {
            panic!("expected a report");
        };
        assert!(report.ok);
        assert_eq!(report.steps[1].state, ApplyStepState::Done);
        assert_eq!(report.steps[1].duration_ms, Some(800));
        assert_eq!(report.not_rolled_back, ["config"]);

        let ApplyOutcome::Finished(report) =
            interpret_apply(Some(1), &apply_line(false, true), "", MAX)
        else {
            panic!("expected a report");
        };
        assert!(!report.ok);
        assert_eq!(report.steps[1].detail, "board did not answer");
        assert_eq!(report.steps[1].exit_code, Some(1));

        // A document that claims success with a failing exit is not a success.
        let ApplyOutcome::Finished(report) =
            interpret_apply(Some(1), &apply_line(true, false), "", MAX)
        else {
            panic!("expected a report");
        };
        assert!(!report.ok);
    }

    #[test]
    fn apply_refusals_are_reported_not_swallowed() {
        let other = "b".repeat(64);
        let refused = format!(
            r#"{{"schema":"setup-apply.v1","platform":"linux","ok":false,"refused":"plan_changed","expected_plan_id":"{ID}","plan_id":"{other}","steps":[],"rolled_back":[],"rollback_failed":[],"not_rolled_back":[]}}"#
        );
        assert_eq!(
            interpret_apply(Some(4), &refused, "", MAX),
            ApplyOutcome::PlanChanged {
                current: PlanId::parse(&other)
            }
        );

        let ApplyOutcome::Blocked(plan) =
            interpret_apply(Some(3), &plan_json(false, true), "", MAX)
        else {
            panic!("expected the blocked plan");
        };
        assert!(!plan.can_apply());

        let ApplyOutcome::Failed(text) =
            interpret_apply(Some(2), "", "error: --yes is required\n", MAX)
        else {
            panic!("expected a failure");
        };
        assert_eq!(text, "error: --yes is required (exit code 2)");

        let ApplyOutcome::Failed(text) = interpret_apply(None, "garbage", "", MAX) else {
            panic!("expected a failure");
        };
        assert!(text.starts_with("unexpected result output"), "{text}");
        assert!(text.ends_with("(a signal)"), "{text}");
    }
}
