//! The Manager kit panel: finds the board's command line, shows its
//! read-only install plan on the first click, and runs `setup apply` for
//! exactly that plan on Run. Nothing that changes the machine runs without a
//! click on Show plan and then on Run.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pohunek_companion_core::{
    ApplyOutcome, ApplyReport, ApplyStepState, Config, KitPlan, PlanStepState, SetupConfig,
    apply_command_line, kit_apply, kit_plan, locate_kit, plan_command_line,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use tracing::{info, warn};

use crate::{AppWindow, KitStepData, KitTone};

#[derive(Default)]
struct Inner {
    open: bool,
    /// The command lookup; `None` until the first lookup finished.
    cli: Option<Result<PathBuf, String>>,
    locating: bool,
    /// A plan read or an apply run is in progress.
    busy: bool,
    /// The plan the owner is looking at; Run applies exactly this one.
    plan: Option<KitPlan>,
    report: Option<ApplyReport>,
    progress: String,
    error: String,
}

/// Shared between the UI thread and the worker threads.
pub struct Kit {
    setup: SetupConfig,
    bin: String,
    login_shell_timeout: Duration,
    window: slint::Weak<AppWindow>,
    inner: Mutex<Inner>,
}

impl Kit {
    pub fn new(window: &AppWindow, config: &Config) -> Arc<Self> {
        let kit = Arc::new(Self {
            setup: config.setup.clone(),
            bin: config.kit.bin.clone(),
            login_shell_timeout: Duration::from_millis(config.login_shell_timeout_ms),
            window: window.as_weak(),
            inner: Mutex::default(),
        });
        {
            let kit = kit.clone();
            window.on_kit_show(move || kit.show());
        }
        {
            let kit = kit.clone();
            window.on_kit_close(move || kit.update(|inner| inner.open = false));
        }
        {
            let kit = kit.clone();
            window.on_kit_recheck(move || kit.locate());
        }
        {
            let kit = kit.clone();
            window.on_kit_plan(move || kit.read_plan());
        }
        {
            let kit = kit.clone();
            window.on_kit_cancel(move || {
                kit.update(|inner| {
                    if !inner.busy {
                        inner.plan = None;
                    }
                });
            });
        }
        {
            let kit = kit.clone();
            window.on_kit_run(move || kit.run_confirmed());
        }
        kit
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Mutates the state and redraws.
    fn update(&self, change: impl FnOnce(&mut Inner)) {
        let view = {
            let mut inner = self.lock();
            change(&mut inner);
            View::of(&inner)
        };
        if let Err(err) = self
            .window
            .upgrade_in_event_loop(move |window| view.apply(&window))
        {
            warn!(error = %err, "deliver the kit panel to the UI");
        }
    }

    /// Opens the panel. A run in progress keeps its state; otherwise the
    /// panel starts over from the lookup.
    fn show(self: &Arc<Self>) {
        info!("kit panel opened");
        self.update(|inner| {
            inner.open = true;
            // The last result and error stay until the next Show plan, so a
            // run that finished while the panel was closed is still shown.
            if !inner.busy {
                inner.plan = None;
            }
        });
        self.locate();
    }

    /// Looks for the board command on a worker thread; nothing is run.
    fn locate(self: &Arc<Self>) {
        {
            let mut inner = self.lock();
            if inner.locating || inner.busy {
                return;
            }
            inner.locating = true;
        }
        let kit = self.clone();
        std::thread::spawn(move || {
            let cli = locate_kit(&kit.bin, kit.login_shell_timeout);
            match &cli {
                Ok(path) => info!(path = %path.display(), "board command found"),
                Err(_) => info!(bin = %kit.bin, "board command not found"),
            }
            kit.update(|inner| {
                inner.locating = false;
                if inner.cli.as_ref().and_then(|c| c.as_ref().ok()) != cli.as_ref().ok() {
                    inner.plan = None;
                }
                inner.cli = Some(cli);
            });
        });
    }

    /// First click: the read-only plan.
    fn read_plan(self: &Arc<Self>) {
        let cli = {
            let mut inner = self.lock();
            let Some(Ok(cli)) = inner.cli.clone() else {
                return;
            };
            if inner.busy {
                return;
            }
            inner.busy = true;
            inner.plan = None;
            inner.report = None;
            inner.error.clear();
            inner.progress = format!("Running {}", plan_command_line(&cli));
            cli
        };
        self.update(|_| {});
        let kit = self.clone();
        std::thread::spawn(move || {
            let outcome = kit_plan(
                &cli,
                kit.setup.action_timeout(),
                kit.setup.message_max_chars,
            );
            match &outcome {
                Ok(plan) => info!(
                    plan_id = plan.plan_id.as_str(),
                    ready = plan.ready,
                    can_apply = plan.can_apply(),
                    "kit plan read"
                ),
                Err(err) => warn!(error = %err, "kit plan failed"),
            }
            kit.update(|inner| {
                inner.busy = false;
                inner.progress.clear();
                match outcome {
                    Ok(plan) => inner.plan = Some(plan),
                    Err(err) => inner.error = err,
                }
            });
        });
    }

    /// Second click: applies the plan on screen, by its id.
    fn run_confirmed(self: &Arc<Self>) {
        let (cli, plan_id) = {
            let mut inner = self.lock();
            if inner.busy {
                return;
            }
            let Some(Ok(cli)) = inner.cli.clone() else {
                return;
            };
            let Some(plan) = inner.plan.as_ref().filter(|plan| plan.can_apply()) else {
                return;
            };
            let plan_id = plan.plan_id.clone();
            inner.busy = true;
            inner.error.clear();
            inner.progress = format!(
                "Running {}. This can take several minutes.",
                apply_command_line(&cli, &plan_id)
            );
            (cli, plan_id)
        };
        self.update(|_| {});
        info!(
            plan_id = plan_id.as_str(),
            "running the confirmed kit install"
        );
        let kit = self.clone();
        std::thread::spawn(move || {
            let outcome = kit_apply(
                &cli,
                &plan_id,
                kit.setup.install_timeout(),
                kit.setup.message_max_chars,
            );
            match &outcome {
                ApplyOutcome::Finished(report) => {
                    info!(ok = report.ok, "kit install finished");
                }
                ApplyOutcome::PlanChanged { .. } => warn!("kit install refused: plan changed"),
                ApplyOutcome::Blocked(_) => warn!("kit install refused: a step is blocked"),
                ApplyOutcome::Failed(err) => warn!(error = %err, "kit install failed"),
                ApplyOutcome::TimedOut(err) => warn!(error = %err, "kit install timed out"),
            }
            kit.update(|inner| {
                inner.busy = false;
                inner.progress.clear();
                match outcome {
                    ApplyOutcome::Finished(report) => {
                        inner.plan = None;
                        inner.report = Some(report);
                    }
                    ApplyOutcome::PlanChanged { current } => {
                        inner.plan = None;
                        inner.error = format!(
                            "Refused: the plan changed since it was shown{}. Nothing ran. Press \
                             Show plan to see the current one.",
                            current
                                .map(|id| format!(" (it is now {})", id.short()))
                                .unwrap_or_default()
                        );
                    }
                    ApplyOutcome::Blocked(plan) => {
                        inner.plan = Some(plan);
                        inner.error =
                            "Refused: a step is blocked now. Nothing ran; the current plan is \
                             shown."
                                .to_owned();
                    }
                    ApplyOutcome::Failed(err) => {
                        inner.plan = None;
                        inner.error = err;
                    }
                    ApplyOutcome::TimedOut(err) => {
                        inner.plan = None;
                        inner.error = format!(
                            "{err}. It was stopped: some steps may have run, and nothing was \
                             rolled back. Press Show plan to see what is still to do."
                        );
                    }
                }
            });
        });
    }
}

/// Everything the panel shows, derived from [`Inner`].
#[derive(Default)]
struct View {
    open: bool,
    body: String,
    detail: String,
    found: bool,
    confirming: bool,
    plan_note: String,
    command: String,
    steps: Vec<KitStepData>,
    can_run: bool,
    busy: bool,
    progress: String,
    result: String,
    result_ok: bool,
    result_detail: String,
    result_steps: Vec<KitStepData>,
    error: String,
}

impl View {
    fn of(inner: &Inner) -> Self {
        let mut view = Self {
            open: inner.open,
            busy: inner.busy || inner.locating,
            progress: inner.progress.clone(),
            error: inner.error.clone(),
            ..Self::default()
        };
        match &inner.cli {
            None => view.body = "Looking for the board command...".to_owned(),
            Some(Err(program)) => {
                view.body = if program.contains('/') {
                    format!(
                        "The board command `{program}` (the `kit.bin` setting) does not exist or \
                         is not executable."
                    )
                } else {
                    format!("No `{program}` command was found on PATH or in ~/.local/bin.")
                };
                view.detail = "The manager kit is installed by the board's command line. \
                               Install it, then press Check again."
                    .to_owned();
            }
            Some(Ok(cli)) => {
                view.found = true;
                view.body = format!(
                    "The manager kit is installed by the board command at `{}`. Show plan runs \
                     its `setup plan --json`, which only reads this machine.",
                    cli.display()
                );
                view.detail = "The kit is the release this board command pins. Nothing is \
                               installed until you press Run."
                    .to_owned();
                if let Some(plan) = &inner.plan {
                    view.confirming = true;
                    view.can_run = plan.can_apply();
                    view.plan_note = plan_note(plan);
                    view.command = format!("$ {}", apply_command_line(cli, &plan.plan_id));
                    view.steps = plan.steps.iter().map(plan_row).collect();
                }
            }
        }
        if let Some(report) = &inner.report {
            view.result_ok = report.ok;
            view.result = if report.ok {
                "The manager kit is installed.".to_owned()
            } else {
                "The install did not finish: a step failed.".to_owned()
            };
            view.result_detail = rollback_text(report);
            view.result_steps = report
                .steps
                .iter()
                .map(|step| {
                    let mut state = step.state.label().to_owned();
                    if let Some(code) = step.exit_code {
                        state.push_str(&format!(", exit {code}"));
                    }
                    match step.duration_ms {
                        Some(ms) if ms < 1000 => state.push_str(&format!(", {ms} ms")),
                        Some(ms) => state.push_str(&format!(", {:.1} s", ms as f64 / 1000.0)),
                        None => {}
                    }
                    KitStepData {
                        id: step.id.clone().into(),
                        state: state.into(),
                        detail: step.detail.clone().into(),
                        commands: "".into(),
                        tone: match step.state {
                            ApplyStepState::Done => KitTone::Good,
                            ApplyStepState::Failed => KitTone::Bad,
                            ApplyStepState::Unchanged | ApplyStepState::Skipped => KitTone::Neutral,
                        },
                    }
                })
                .collect();
        }
        view
    }

    fn apply(self, window: &AppWindow) {
        window.set_kit_open(self.open);
        window.set_kit_body(self.body.into());
        window.set_kit_detail(self.detail.into());
        window.set_kit_found(self.found);
        window.set_kit_confirming(self.confirming);
        window.set_kit_plan_note(self.plan_note.into());
        window.set_kit_command(self.command.into());
        window.set_kit_steps(ModelRc::new(VecModel::from(self.steps)));
        window.set_kit_can_run(self.can_run);
        window.set_kit_busy(self.busy);
        window.set_kit_progress(self.progress.into());
        window.set_kit_result(self.result.into());
        window.set_kit_result_ok(self.result_ok);
        window.set_kit_result_detail(self.result_detail.into());
        window.set_kit_result_steps(ModelRc::new(VecModel::from(self.result_steps)));
        window.set_kit_error(self.error.into());
    }
}

fn plan_note(plan: &KitPlan) -> String {
    let head = format!("Plan {} for {}", plan.plan_id.short(), plan.platform);
    if plan.can_apply() {
        format!("{head}: ready. Run applies exactly this plan.")
    } else if plan.ready {
        format!("{head}: a step is blocked, so Run stays disabled.")
    } else {
        format!("{head}: not ready, so Run stays disabled. A blocked step says why.")
    }
}

fn plan_row(step: &pohunek_companion_core::PlanStep) -> KitStepData {
    KitStepData {
        id: step.id.clone().into(),
        state: step.state.label().into(),
        detail: step.detail.clone().into(),
        commands: step.commands.join("\n").into(),
        tone: match step.state {
            PlanStepState::Todo => KitTone::Neutral,
            PlanStepState::Done => KitTone::Good,
            PlanStepState::Blocked => KitTone::Bad,
        },
    }
}

fn rollback_text(report: &ApplyReport) -> String {
    let mut lines = Vec::new();
    if !report.rolled_back.is_empty() {
        lines.push(format!("Rolled back: {}.", report.rolled_back.join(", ")));
    }
    if !report.rollback_failed.is_empty() {
        lines.push(format!(
            "Could not roll back: {}.",
            report.rollback_failed.join("; ")
        ));
    }
    if !report.ok && !report.not_rolled_back.is_empty() {
        lines.push(format!(
            "Kept, never undone: {}.",
            report.not_rolled_back.join(", ")
        ));
    }
    lines.join("\n")
}
