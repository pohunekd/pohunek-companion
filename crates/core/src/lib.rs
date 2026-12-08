//! Daemon connection and session model for Pohunek Companion. No UI
//! dependency: the app crate maps these values to its views.

mod assistant;
mod attach;
mod attach_macos;
mod attach_path;
mod attention_isolation;
mod badge;
mod board_answer;
mod board_client;
mod board_keyring;
mod board_needs;
mod board_token;
mod board_view;
mod config;
mod connect;
mod detail;
mod discovery;
mod error;
mod filter;
mod group_key;
mod group_write;
mod install;
mod layout;
mod lifecycle;
mod live;
mod model;
mod needs_you;
mod new_session;
mod open;
mod owner_state;
mod profile_options;
mod remembered;
mod rename;
mod resume;
mod routes;
mod session;
mod setup;
mod socket;
mod sort_key;
mod status_lines;
mod sub_sessions;
mod tray_summary;
mod view;

pub use assistant::{
    AssistantForm, AssistantFormError, INTENTS, Intent, assistant_blocker, is_remote_host,
    launch_assistant,
};
pub use attach::{AttachConfig, AttachError, AttachRefusal, AttachTemplate, attach};
pub use attach_macos::AttachTerminal;
pub use attention_isolation::IsolationSupport;
pub use badge::{WorkBadge, WorkFacts, clip_display, clip_middle};
pub use board_answer::{
    ChoiceOption, FieldInput, FormField, FormFieldKind, QuestionForm, ValuesError, build_values,
    parse_question,
};
pub use board_client::{BoardClient, BoardError, NeedsRead};
pub use board_keyring::KeyringError;
pub use board_needs::{
    BoardNeed, FieldKind, NeedKind, NeedsList, OWNER_API_VERSION, VersionRange, inert_line,
    is_question_id,
};
pub use board_token::{
    DeviceToken, TokenError, TokenFileError, TokenLocation, TokenStatus, TokenStoreError,
};
pub use board_view::{
    BoardProblem, BoardRowView, BoardSectionView, board_status_line, is_request_id, open_target,
    question_target,
};
pub use config::{
    BoardConfig, Config, ConfigError, DaemonConfig, HostConfig, LayoutConfig, NewSessionConfig,
    PlacementRule, SetupConfig, TokenStoreKind, TrayConfig, ViewConfig,
};
pub use connect::host_naming_this_machine;
pub use detail::{DetailField, DetailSection, SessionDetails};
pub use discovery::{
    DialogHost, DialogHostsError, DiscoveredHost, DiscoveryPlan, IncompatibleHost,
    decode_dialog_hosts, dialog_hosts, discover_dialog_hosts, discover_records,
    encode_dialog_hosts, plan as plan_discovery, register_dialog_routes,
};
pub use error::CoreError;
pub use filter::{
    HostConnection, HostEntry, HostOption, ProjectOption, ProjectSelection, SessionFilter,
    StateChip, StateSelection, StoredFilter, filter_sections, fuzzy_matches, host_options,
    pinned_project_options, project_options, state_chips, state_from_key, state_key,
};
pub use group_key::{
    GROUP_KEY, GroupNameProblem, GroupValue, INBOX_VALUE, check_group_name, parse_group_value,
};
pub use group_write::{
    GroupWriteError, WriteOutcome, WriteSummary, WriteTarget, set_group, write_all, write_group,
};
pub use install::{
    Attestation, CLIENT_TAG, InstallPlan, Prepared, Release, Step, StepError, plan_for_host,
    prepare_release, run_brew_install, run_release_install,
};
pub use layout::{
    CreateAndMoveError, GroupError, GroupOrigin, GroupPlacement, GroupSection, GroupSync, INBOX_ID,
    LayoutError, LayoutStore, MigrationPlan, MoveError, Placement, Reconciled, RulePlacement,
    layout_path, new_session_group_value, state_dir,
};
pub use lifecycle::{
    LifecycleAction, LifecycleError, LifecycleOutcome, Resumed, run_lifecycle_action,
};
pub use live::{LiveHost, LiveUpdate, run_live};
pub use model::{Applied, IgnoreReason, ReconcileReport, SessionStore};
pub use needs_you::{NEEDS_YOU_ID, with_needs_you};
pub use new_session::{
    Activity, AgentChoice, Choices, CreateError, FormError, Generation, NewSessionForm,
    ProjectChoice, Recipe, TemplateError, UNCONFIRMED_MESSAGE, build_params, create_session,
    load_choices, load_choices_staged, load_recipe, load_templates, recipe_from_action,
    submit_blocker, template_names,
};
pub use open::{
    OpenConfig, OpenKind, OpenTargets, OpenTemplate, default_open_template, is_openable_url, open,
    open_board_page,
};
pub use owner_state::{OwnerState, derive};
pub use pohunek_client::LOCAL_HOST;
pub use pohunek_client::protocol::SessionNewParams;
pub use profile_options::{
    Audience, BlockedChoice, ChoiceField, OptionField, OptionForm, ReconciledChoices,
    held_back_agents, listed_agents, outgoing_options, reconcile,
};
pub use remembered::{Remembered, RememberedChoices, load_remembered, remember, remembered_path};
pub use rename::{RenameError, name_from_input, rename_session};
pub use resume::{PROFILE_CHANGED_CODE, ResumeOffer, refusal_sentence};
pub use routes::set_route;
pub use session::{ProjectRef, SessionKey, SessionRow};
pub use setup::{
    CLIENT_VERSION, CallError, Probe, ServiceCheck, ServiceStatus, SetupAction, SetupState,
    companion_protocols, derive as derive_setup, locate_cli, run_action, service_check,
    service_status, supports_service_start,
};
pub use socket::{SocketError, local_socket_path};
pub use status_lines::{StatusLine, StatusLines, host_status_line};
pub use sub_sessions::{Lineage, SubSessionTree, TreePosition, fold_sections};
pub use tray_summary::{BoardCounts, TrayEntry, TraySummary};
pub use view::{NO_PROJECT_ID, NO_WORK_ID, View, by_project, by_state, by_work_item};
