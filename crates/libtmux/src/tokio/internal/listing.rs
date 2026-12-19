//! The shared path from a list command to hydrated snapshots.
//!
//! Every public listing follows the same four steps: build a format plan for
//! the detected tmux version, render its template into a list command, parse
//! the transport bytes, and hydrate rows. Keeping that here means the public
//! handles differ only in the target they scope to.

use std::ffi::{OsStr, OsString};

use crate::tokio::error::ListingDecodeError;
use crate::tokio::formats::{FormatCodecError, FormatPlan, ListProfile};
use crate::tokio::internal::core::Core;
use crate::tokio::snapshot::{
    ClientInfo, PaneProjection, PaneWindowPlan, SessionInfo, WindowProjection,
    hydrate_client_infos_from_stdout, hydrate_pane_projections_from_stdout,
    hydrate_session_infos_from_stdout, hydrate_window_projections_from_stdout,
    pane_projection_plan, window_projection_plan,
};
use crate::tokio::{Command, Error};

/// How a listing is scoped.
///
/// tmux spells "everything on the server" and "everything under this object"
/// with different flags, so the two are distinguished here rather than by
/// passing an optional target that callers could forget.
#[derive(Clone, Copy, Debug)]
pub(in crate::tokio) enum Scope<'target> {
    /// Every object on the server, using tmux's `-a` flag.
    Server,
    /// Only objects under one target, using tmux's `-t` flag.
    ///
    /// For `list-panes` the target is a window; tmux resolves a session target
    /// to that session's current window, which is rarely what a caller means.
    Target(&'target str),
    /// Every pane in one session, using tmux's `-s -t` flags.
    ///
    /// `list-panes` needs `-s` to widen a session target from the current
    /// window to the whole session.
    SessionTarget(&'target str),
    /// No scoping flag, for commands that are already server-wide.
    ///
    /// `list-sessions` and `list-clients` cover the whole server and reject
    /// `-a`, so they take neither flag.
    Unscoped,
}

impl<'target> Scope<'target> {
    /// Return the target this scope names, if it names one.
    const fn target(self) -> Option<&'target str> {
        match self {
            Self::Target(target) | Self::SessionTarget(target) => Some(target),
            Self::Server | Self::Unscoped => None,
        }
    }

    /// Apply this scope's flags to a list command.
    fn apply(self, command: Command) -> Command {
        match self {
            Self::Server => command.arg("-a"),
            Self::Target(target) => command.arg("-t").arg(OsString::from(target)),
            Self::SessionTarget(target) => command.arg("-s").arg("-t").arg(OsString::from(target)),
            Self::Unscoped => command,
        }
    }
}

/// A value that may be interpolated into a tmux `-f` predicate.
///
/// tmux documents no escaping for a predicate, so a value that could contain
/// `#`, `}`, or a comma would change what the predicate means. Only values
/// drawn from a validated domain implement this: an id is a sigil followed by
/// digits, and an index is an integer. A name is user-chosen text and is
/// deliberately absent, which is what keeps the rule enforced by the compiler
/// rather than by remembering it.
pub(in crate::tokio) trait Pushdown {
    /// Render this value as a tmux predicate comparing one format field.
    fn predicate(&self, field: &str) -> String;
}

macro_rules! pushdown_via_display {
    ($($type:ty),+ $(,)?) => {
        $(impl Pushdown for $type {
            fn predicate(&self, field: &str) -> String {
                format!("#{{==:#{{{field}}},{self}}}")
            }
        })+
    };
}

pushdown_via_display!(
    crate::tokio::SessionId,
    crate::tokio::WindowId,
    crate::tokio::PaneId,
    i32,
    u32,
);

/// A window or pane lookup. Keep the typed value until the reply has
/// been checked, even when tmux evaluated the predicate server-side.
#[derive(Clone, Copy)]
pub(in crate::tokio) enum By<Id, Index> {
    Id(Id),
    Index(Index),
}

impl<Id: Pushdown, Index: Pushdown> By<&Id, Index> {
    fn predicate(&self, id_field: &str, index_field: &str) -> String {
        match self {
            Self::Id(id) => id.predicate(id_field),
            Self::Index(index) => index.predicate(index_field),
        }
    }
}

/// A linked object can appear several times. Every row must match.
fn check_rows<Row>(
    command: &'static str,
    rows: &[Row],
    field: &'static str,
    matches: impl Fn(&Row) -> bool,
) -> Result<(), Error> {
    if let Some(row) = rows.iter().position(|row| !matches(row)) {
        return Err(decode_error(command)(FormatCodecError::row_mismatch(
            row,
            None,
            Some(field),
            None,
        )));
    }
    Ok(())
}

pub(super) struct Listing(Command);

impl Listing {
    pub(super) fn into_command(self) -> Command {
        self.0
    }
}

/// Run one list command and return its raw stdout.
async fn list(
    core: &Core,
    list_command: &'static str,
    scope: Scope<'_>,
    filter: Option<&str>,
    template: &str,
) -> Result<Vec<u8>, Error> {
    let mut command = scope.apply(Command::new(list_command));
    // tmux evaluates the predicate per row, so a filtered listing returns only
    // matching rows rather than every row for the caller to scan.
    if let Some(filter) = filter {
        command = command.arg("-f").arg(OsString::from(filter));
    }
    let result = core
        .execute_listing(Listing(command.arg("-F").arg(OsString::from(template))))
        .await?;
    if !result.success() {
        let stderr = result.stderr_lossy().into_owned();
        // A server holding no sessions has no current target, and tmux says
        // so even for `-a`, which asks for everything. A server-wide listing
        // has nothing to list; a listing under a target could not resolve it,
        // which the classifier reports as the target being gone.
        if scope.target().is_none() && stderr.trim_end() == crate::tokio::error::NO_CURRENT_TARGET {
            return Ok(Vec::new());
        }

        // Anything else is not an empty listing. The lenient accessors turn
        // this back into an empty Vec; the loud forms exist so a caller who
        // must not guess gets the reason instead.
        return Err(Error::from_refused_result(
            list_command,
            &result,
            scope.target().map(OsStr::new),
        ));
    }

    Ok(result.stdout().to_vec())
}

/// Convert a private codec failure into the public listing error.
fn decode_error(list_command: &'static str) -> impl Fn(FormatCodecError) -> Error {
    move |error| Error::from_decode_listing(list_command, ListingDecodeError::new(error))
}

/// List sessions.
pub(in crate::tokio) async fn sessions(
    core: &Core,
    id: Option<&crate::tokio::SessionId>,
) -> Result<Vec<SessionInfo>, Error> {
    const LIST_COMMAND: &str = "list-sessions";

    let version = core.format_version().await?;
    let plan = FormatPlan::for_profile(ListProfile::Sessions, &version);
    let filter = id.map(|id| id.predicate("session_id"));
    let stdout = list(
        core,
        LIST_COMMAND,
        Scope::Unscoped,
        filter.as_deref(),
        plan.template(),
    )
    .await?;
    let rows =
        hydrate_session_infos_from_stdout(&plan, &stdout).map_err(decode_error(LIST_COMMAND))?;
    if let Some(id) = id {
        check_rows(LIST_COMMAND, &rows, "session_id", |row| {
            row.session_id() == id
        })?;
    }
    Ok(rows)
}

/// List windows, either server-wide or under one target.
pub(in crate::tokio) async fn windows(
    core: &Core,
    scope: Scope<'_>,
    filter: Option<By<&crate::tokio::WindowId, i32>>,
) -> Result<Vec<WindowProjection>, Error> {
    const LIST_COMMAND: &str = "list-windows";

    let version = core.format_version().await?;
    let plan = window_projection_plan(&version).map_err(decode_error(LIST_COMMAND))?;
    let predicate = filter
        .as_ref()
        .map(|by| by.predicate("window_id", "window_index"));
    let stdout = list(
        core,
        LIST_COMMAND,
        scope,
        predicate.as_deref(),
        plan.template(),
    )
    .await?;

    let rows =
        hydrate_window_projections_from_stdout(core.configuration().identity(), &plan, &stdout)
            .map_err(decode_error(LIST_COMMAND))?;
    match filter {
        Some(By::Id(id)) => check_rows(LIST_COMMAND, &rows, "window_id", |row| {
            row.window().window_id() == id
        })?,
        Some(By::Index(index)) => check_rows(LIST_COMMAND, &rows, "window_index", |row| {
            row.link().identity().window_index() == index
        })?,
        None => {}
    }
    Ok(rows)
}

/// Prefer the observed placement while it exists, then another in that
/// session. Among equivalent links prefer an active one and the lowest index.
pub(in crate::tokio) async fn window_by_id(
    core: &Core,
    id: &crate::tokio::WindowId,
    previous: Option<&crate::tokio::snapshot::WindowLinkIdentity>,
) -> Result<Option<WindowProjection>, Error> {
    let rows = windows(core, Scope::Server, Some(By::Id(id))).await?;
    Ok(rows.into_iter().min_by_key(|row| {
        let link = row.link();
        let identity = link.identity();
        let placement = match previous {
            Some(old) if old == identity => 0,
            Some(old) if old.session_id() == identity.session_id() => 1,
            _ => 2,
        };
        (placement, !link.is_active(), identity.window_index())
    }))
}

/// Resolve one pane and hydrate its containing window from the same tmux row.
pub(in crate::tokio) async fn window_for_pane(
    core: &Core,
    pane: &crate::tokio::PaneId,
) -> Result<Option<WindowProjection>, Error> {
    const LIST_COMMAND: &str = "list-panes";

    let version = core.format_version().await?;
    let plan = PaneWindowPlan::new(&version, pane).map_err(decode_error(LIST_COMMAND))?;
    let target = pane.to_string();
    let filter = pane.predicate("pane_id");
    let stdout = match list(
        core,
        LIST_COMMAND,
        Scope::Target(&target),
        Some(&filter),
        &plan.template(),
    )
    .await
    {
        Err(error) if error.is_object_gone() => return Ok(None),
        result => result?,
    };

    plan.decode(core.configuration().identity(), &stdout)
        .map_err(decode_error(LIST_COMMAND))
}

/// List panes, either server-wide or under one target.
pub(in crate::tokio) async fn panes(
    core: &Core,
    scope: Scope<'_>,
    filter: Option<By<&crate::tokio::PaneId, u32>>,
) -> Result<Vec<PaneProjection>, Error> {
    const LIST_COMMAND: &str = "list-panes";

    let version = core.format_version().await?;
    let plan = pane_projection_plan(&version).map_err(decode_error(LIST_COMMAND))?;
    let predicate = filter
        .as_ref()
        .map(|by| by.predicate("pane_id", "pane_index"));
    let stdout = list(
        core,
        LIST_COMMAND,
        scope,
        predicate.as_deref(),
        plan.template(),
    )
    .await?;

    let rows =
        hydrate_pane_projections_from_stdout(core.configuration().identity(), &plan, &stdout)
            .map_err(decode_error(LIST_COMMAND))?;
    match filter {
        Some(By::Id(id)) => check_rows(LIST_COMMAND, &rows, "pane_id", |row| {
            row.pane().pane_id() == id
        })?,
        Some(By::Index(index)) => check_rows(LIST_COMMAND, &rows, "pane_index", |row| {
            *row.pane().pane_index() == index
        })?,
        None => {}
    }
    Ok(rows)
}

/// List attached clients.
pub(in crate::tokio) async fn clients(
    core: &Core,
    filter: Option<&str>,
) -> Result<Vec<ClientInfo>, Error> {
    const LIST_COMMAND: &str = "list-clients";

    let version = core.format_version().await?;
    let plan = FormatPlan::for_profile(ListProfile::Clients, &version);
    let stdout = list(core, LIST_COMMAND, Scope::Unscoped, filter, plan.template()).await?;

    hydrate_client_infos_from_stdout(&plan, &stdout).map_err(decode_error(LIST_COMMAND))
}

/// The command that renders a format in one client's context.
const IN_CLIENT: &str = "display-message";

/// Render a listing template in one client's context and hydrate one row.
///
/// tmux runs `display-message` through the same format machinery as a list
/// command, and fills in what the client implies: `format_defaults` takes the
/// session from the client, the window from that session's current window, and
/// the pane from that window's active pane. So one round trip returns the whole
/// snapshot, where asking for an id and then listing the object that owns it
/// costs two. The row is byte-identical to the matching `list-sessions -f` row,
/// `#{q:}` escaping included.
///
/// `None` when the client is attached to nothing, which is an ordinary state.
/// The template is wrapped in `#{?session_id,...,}` so tmux expands it to
/// nothing in that case: a format plan asks for fields that are `Required`, and
/// hydrating a row of empty ones would report a decode failure for a client
/// that is simply not attached yet. Nesting is safe because a plan's template
/// is `#{q:<name>}=` repeated and a tmux format name carries no comma.
///
/// This is the one route where a plan's `FIELD_SEPARATOR` must not be `%`.
/// `display-message` expands through `format_expand_time`
/// (`cmd-display-message.c:141`), which runs the template through `strftime`
/// before tmux reads a single `#{`; a list command calls `format_expand`
/// (`cmd-list-clients.c:99`) and never time-expands. Apple's libc drops the
/// `%` of a conversion it does not define and keeps the character alone, so a
/// `%`-separated template would arrive here with its separators eaten and the
/// row would fail to decode on macOS and nowhere else. The separator is
/// chosen in `formats/row.rs` to keep this template free of `%` entirely.
///
/// Targeted with `-t` rather than `-c`, and that is not a preference.
/// `display-message`'s option string is `acd:INpt:F:v` on 3.2a, where `c`
/// carries no colon and so takes no argument: a client name after it becomes a
/// positional argument, the command exceeds its one-argument maximum, and tmux
/// answers with a usage error while every format expands empty. `-c` gained its
/// argument in 3.5a. The usage line on 3.2a advertises `[-c target-client]`
/// anyway, on the line after the option string that refuses it, so the error
/// quotes the flag it just rejected and reads as a typo rather than as a
/// disagreement between tmux's help and its parser.
///
/// `-t` resolves a client on every supported release. Verified to report the
/// target rather than the caller, which the obvious probe cannot show: the
/// asking process and the client usually share a `TERM`, so a wrong answer is
/// byte-identical to a right one. With the client attached as
/// `screen-256color` and the caller at `vt100`, 3.2a and 3.7c both answer
/// `screen-256color`.
async fn in_client_context<T>(
    core: &Core,
    client: &OsStr,
    plan: &FormatPlan,
    hydrate: impl FnOnce(&FormatPlan, &[u8]) -> Result<Vec<T>, FormatCodecError>,
) -> Result<Option<T>, Error> {
    let guarded = format!("#{{?session_id,{},}}", plan.template());
    let result = core
        .execute(
            Command::new(IN_CLIENT)
                .arg("-p")
                .arg("-t")
                .arg(client.to_os_string())
                .arg(OsString::from(guarded)),
        )
        .await?;

    if !result.success() {
        let stderr = result.stderr_lossy();
        if stderr.trim_end() == crate::tokio::error::NO_CURRENT_CLIENT {
            return Ok(None);
        }
        return Err(Error::from_refused_result(IN_CLIENT, &result, None));
    }

    let stdout = result.stdout();
    if stdout.strip_suffix(b"\n").unwrap_or(stdout).is_empty() {
        return Ok(None);
    }

    Ok(hydrate(plan, stdout)
        .map_err(decode_error(IN_CLIENT))?
        .into_iter()
        .next())
}

/// The session one client is attached to, in one round trip.
pub(in crate::tokio) async fn client_session(
    core: &Core,
    client: &OsStr,
) -> Result<Option<SessionInfo>, Error> {
    let version = core.format_version().await?;
    let plan = FormatPlan::for_profile(ListProfile::Sessions, &version);

    in_client_context(core, client, &plan, hydrate_session_infos_from_stdout).await
}

/// The current window of the session one client is attached to.
pub(in crate::tokio) async fn client_window(
    core: &Core,
    client: &OsStr,
) -> Result<Option<WindowProjection>, Error> {
    let version = core.format_version().await?;
    let plan = window_projection_plan(&version).map_err(decode_error(IN_CLIENT))?;

    in_client_context(core, client, &plan, |plan, stdout| {
        hydrate_window_projections_from_stdout(core.configuration().identity(), plan, stdout)
    })
    .await
}

/// The active pane of that window.
pub(in crate::tokio) async fn client_pane(
    core: &Core,
    client: &OsStr,
) -> Result<Option<PaneProjection>, Error> {
    let version = core.format_version().await?;
    let plan = pane_projection_plan(&version).map_err(decode_error(IN_CLIENT))?;

    in_client_context(core, client, &plan, |plan, stdout| {
        hydrate_pane_projections_from_stdout(core.configuration().identity(), plan, stdout)
    })
    .await
}

/// Run a mutation that returns nothing, requiring tmux to accept it.
pub(in crate::tokio) async fn mutate(
    core: &Core,
    command_name: &'static str,
    command: Command,
) -> Result<(), Error> {
    let target = command.target().map(OsStr::to_os_string);
    let result = core.execute(command).await?;
    if result.success() {
        return Ok(());
    }

    Err(mutation_failure(command_name, &result, target.as_deref()))
}

/// Run an ASCII-only generation-guarded mutation, diagnosing a replacement daemon.
pub(in crate::tokio) async fn mutate_guarded(
    core: &Core,
    command_name: &'static str,
    command: Command,
) -> Result<(), Error> {
    let target = command.target().map(OsStr::to_os_string);
    let result = core.execute_guarded(command).await?;
    if result.success() {
        return Ok(());
    }

    Err(mutation_failure(command_name, &result, target.as_deref()))
}

pub(in crate::tokio) fn mutation_failure(
    command_name: &'static str,
    result: &crate::tokio::CommandResult,
    target: Option<&OsStr>,
) -> Error {
    Error::from_refused_result(command_name, result, target)
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;
    use std::sync::Arc;

    use super::{client_session, mutation_failure};
    use crate::tokio::command::{CommandRequest, CommandResult, ProcessStatus, RequestId};
    use crate::tokio::formats::{FIELD_SEPARATOR, FormatPlan, ListProfile};
    use crate::tokio::internal::core::Core;
    use crate::tokio::internal::executor::{DispatchFuture, Executor, ShutdownFuture};
    use crate::tokio::{Command, Error};

    /// Records the commands a lookup dispatches, answering the version probe.
    struct CapturingExecutor {
        commands: std::sync::Mutex<Vec<String>>,
    }

    impl Executor for CapturingExecutor {
        fn execute(&self, request: CommandRequest) -> DispatchFuture {
            // `CommandSummary` truncates each argument at `MAX_DIAGNOSTIC_BYTES`
            // for safe display; a sessions template has nine fields and runs
            // past that, so the diagnostic view would hide most separators.
            // `argv()` is the untruncated argv tmux actually receives.
            let summary = format!("{:?}", request.argv());
            let probe = summary.contains("display-message") || summary.contains("list-");
            self.commands
                .lock()
                .expect("the capture lock")
                .push(summary);
            let stdout = if probe {
                Vec::new()
            } else {
                b"tmux 3.7b\n".to_vec()
            };
            DispatchFuture::new(async move {
                Ok(CommandResult::new(
                    request.request_id(),
                    request.summary().clone(),
                    ProcessStatus::from_exit_status(ExitStatus::from_raw(0)),
                    stdout,
                    Vec::new(),
                ))
            })
        }

        fn shutdown(&self) -> ShutdownFuture {
            ShutdownFuture::new(async { Ok(()) })
        }
    }

    /// Apple's `strftime` rule for a conversion it does not define.
    ///
    /// `stdtime/FreeBSD/strftime.c` reaches `default: break;` and then writes
    /// `*pt++ = *format`, which is the conversion character alone: the `%` was
    /// consumed to detect the conversion and is never emitted. glibc writes
    /// both characters, which is exactly why this cannot be observed on Linux
    /// -- and macOS tests do not run on a pull request, so a live test could
    /// not catch it either. `%%` is defined, and yields one `%`.
    fn darwin_strftime(template: &str) -> String {
        let mut out = String::new();
        let mut rest = template.chars();
        while let Some(character) = rest.next() {
            if character != '%' {
                out.push(character);
                continue;
            }
            match rest.next() {
                // `%%` is the one conversion this template means to use.
                Some('%') => out.push('%'),
                // Undefined: the conversion character survives, the `%` does not.
                Some(undefined) => out.push(undefined),
                None => {}
            }
        }
        out
    }

    /// A client lookup's template must reach tmux's format parser intact.
    ///
    /// `display-message` expands through `strftime` first -- tmux calls
    /// `format_expand_time` where every listing calls `format_expand` -- and a
    /// format plan separates its fields with `%`. So the separators are
    /// conversions as far as `strftime` is concerned, and on Apple's libc they
    /// are deleted, leaving one unparseable field and a `DecodeListing` for
    /// every attached client.
    #[tokio::test]
    async fn a_client_lookup_template_survives_darwin_strftime() {
        let executor = Arc::new(CapturingExecutor {
            commands: std::sync::Mutex::new(Vec::new()),
        });
        let core = Core::from_executor_for_test(executor.clone());

        // An empty answer is "attached to nothing", which is a clean `None`
        // and leaves the dispatched template to inspect.
        let _ = client_session(&core, std::ffi::OsStr::new("/dev/pts/0")).await;

        let commands = executor.commands.lock().expect("the capture lock").clone();
        let dispatched = commands
            .iter()
            .find(|command| command.contains("#{"))
            .expect("a lookup dispatches a format template");

        // What tmux time-expands is only a problem for a command that time
        // expands. A lookup that avoids one has nothing to preserve.
        if !dispatched.contains("display-message") {
            return;
        }

        let field_separator = FIELD_SEPARATOR as char;
        let expected = FormatPlan::for_profile(
            ListProfile::Sessions,
            core.capabilities().await.expect("a version").tmux_version(),
        );
        let wanted = expected.template().matches(field_separator).count();
        assert!(wanted > 0, "a sessions template separates its fields");

        // The strftime pass is skipped whenever the template holds no `%`
        // (`format.c`'s `strchr(fmt, '%') != NULL` guard), on every libc.
        assert!(
            !dispatched.contains('%'),
            "a lookup template must contain no `%`; sent {dispatched}",
        );

        let survived = darwin_strftime(dispatched).matches(field_separator).count();
        assert_eq!(
            survived, wanted,
            "every field separator has to survive strftime; sent {dispatched}",
        );
    }

    #[test]
    fn sensitive_mutation_failure_withholds_tmux_output() {
        let secret = "sentinel-mutation-secret";
        let command = Command::new("set-option")
            .arg("--")
            .arg("mouse")
            .sensitive_arg(secret);
        let result = CommandResult::new(
            RequestId::new(1),
            command.summary(),
            ProcessStatus::from_exit_status(ExitStatus::from_raw(1 << 8)),
            Vec::new(),
            format!("bad value: {secret}\n").into_bytes(),
        );

        let error = mutation_failure("set-option", &result, None);
        assert!(matches!(&error, Error::CommandFailed { .. }));
        let diagnostic = format!("{error:?} {error}");
        assert!(!diagnostic.contains(secret), "{diagnostic}");
    }
}
