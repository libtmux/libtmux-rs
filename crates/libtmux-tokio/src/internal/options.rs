//! Reading and writing tmux options and hooks.
//!
//! Most reads use `show-options -v`. tmux 3.4 and 3.5 escape bytes on
//! output, so text with backslashes on those releases needs the named
//! listing. Its inner quoting distinguishes actual bytes from literal
//! escape spellings. The named listing also carries the inheritance marker.
//!
//! Hooks live in the same option tables in supported tmux releases, so they
//! share this path. A hook is an array option, which is why its name carries
//! an index.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;

use crate::escape_format;
use crate::formats::TmuxText;
use crate::hooks::IndexedHooks;
use crate::hooks::ReplaceMode;
use crate::internal::core::Core;
use crate::{Command, CommandChain, Error};
use crate::{OptionKind, OptionScope, OptionValue, ResolvedOption, option_schema};
use libtmux_core::formats::TransportDialect;
use libtmux_core::options::wire::{decode_option_string, listed_option, split_slot};

/// Which option table an operation reads or writes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Scope<'target> {
    /// Server options, tmux's `-s`.
    Server,
    /// Global session options, tmux's `-g`.
    GlobalSession,
    /// Global window options, tmux's `-w -g`.
    GlobalWindow,
    /// One session's options.
    Session(&'target str),
    /// One window's options, tmux's `-w`.
    Window(&'target str),
    /// One pane's options, tmux's `-p`.
    Pane(&'target str),
}

impl Scope<'_> {
    /// Which of tmux's option tables this scope names.
    fn option_scope(self) -> OptionScope {
        match self {
            Self::Server => OptionScope::Server,
            Self::GlobalSession | Self::Session(_) => OptionScope::Session,
            Self::GlobalWindow | Self::Window(_) => OptionScope::Window,
            Self::Pane(_) => OptionScope::Pane,
        }
    }

    /// Apply this scope's flags to an option command.
    fn apply(self, command: Command) -> Command {
        match self {
            Self::Server => command.arg("-s"),
            Self::GlobalSession => command.arg("-g"),
            Self::GlobalWindow => command.arg("-w").arg("-g"),
            Self::Session(target) => command.arg("-t").arg(OsString::from(target)),
            Self::Window(target) => command.arg("-w").arg("-t").arg(OsString::from(target)),
            Self::Pane(target) => command.arg("-p").arg("-t").arg(OsString::from(target)),
        }
    }
}

/// Read one option without inheritance.
pub(crate) async fn get(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
) -> Result<Option<TmuxText>, Error> {
    let Some(result) = show(core, scope, name, Some("-v")).await? else {
        return Ok(None);
    };
    let stdout = result.stdout();
    let value = stdout.strip_suffix(b"\n").unwrap_or(stdout);
    // Some tmux releases also print LF for an unset array index.
    if stdout.is_empty() || (value.is_empty() && name.contains('[')) {
        return Ok(None);
    }

    if value.contains(&b'\\')
        && is_string_option(name)
        && TransportDialect::for_version(&core.format_version().await?) == TransportDialect::Vis
    {
        return legacy_text(core, scope, name).await;
    }
    Ok(Some(TmuxText::from_bytes(value)))
}

/// Read a scalar session option and its origin in one tmux invocation.
pub(crate) async fn effective(
    core: &Core,
    target: &str,
    name: &str,
) -> Result<Option<ResolvedOption>, Error> {
    let scope = Scope::Session(target);
    ensure_scope(core, scope, name).await?;
    if name.contains('[') {
        return Err(unreadable_option(name));
    }
    let Some(result) = show(core, scope, name, Some("-A")).await? else {
        return Ok(None);
    };
    let stdout = result.stdout();
    if stdout.is_empty() {
        return Ok(None);
    }
    let row = stdout
        .strip_suffix(b"\n")
        .ok_or_else(|| unreadable_option(name))?;
    let (effective_name, inherited, value) = listed_option(row, name)
        .filter(|(label, _, bytes)| !label.contains('[') && !bytes.contains(&b'\n'))
        .ok_or_else(|| unreadable_option(name))?;
    ensure_scope(core, scope, effective_name).await?;
    let value = if is_string_option(effective_name) {
        decode_option_string(value).ok_or_else(|| unreadable_option(name))?
    } else {
        if option_schema(effective_name).is_none() {
            return Err(unreadable_option(name));
        }
        TmuxText::from_bytes(value)
    };
    let value = OptionValue::decode(effective_name, value);
    Ok(Some(if inherited {
        ResolvedOption::Inherited(value)
    } else {
        ResolvedOption::Local(value)
    }))
}

async fn show(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
    flag: Option<&str>,
) -> Result<Option<crate::CommandResult>, Error> {
    let mut command = scope.apply(Command::new("show-options"));
    if let Some(flag) = flag {
        command = command.arg(flag);
    }
    let result = core
        .execute(command.arg("--").arg(escape_format(name)))
        .await?;
    if result.success() {
        return Ok(Some(result));
    }

    let failure = Error::from_refused_result("show-options", &result, None);
    // An unset user option is unknown to tmux. A failed target lookup still
    // reports its own error.
    if name.starts_with('@')
        && matches!(
            failure,
            Error::OptionRejected {
                kind: crate::OptionErrorKind::Unknown,
                ..
            }
        )
    {
        return Ok(None);
    }

    Err(failure)
}

fn is_string_option(name: &str) -> bool {
    name.starts_with('@')
        || option_schema(name).is_some_and(|schema| schema.kind() == OptionKind::Text)
}

/// Read the quoted spelling when the plain value cannot distinguish escapes.
async fn legacy_text(core: &Core, scope: Scope<'_>, name: &str) -> Result<Option<TmuxText>, Error> {
    let Some(result) = show(core, scope, name, None).await? else {
        return Ok(None);
    };
    if result.stdout().is_empty() {
        return Ok(None);
    }
    let rows = result
        .stdout()
        .strip_suffix(b"\n")
        .ok_or_else(|| unreadable_option(name))?;

    let decode_row = |row| {
        listed_option(row, name)
            .filter(|(_, _, value)| !value.contains(&b'\n'))
            .and_then(|(_, _, value)| decode_option_string(value))
            .ok_or_else(|| unreadable_option(name))
    };
    if name.starts_with('@') {
        return decode_row(rows).map(Some);
    }

    // An unindexed array can print multiple values. Preserve the line
    // separator of the usual value-only read.
    let mut bytes = Vec::new();
    for (index, row) in rows.split(|byte| *byte == b'\n').enumerate() {
        if index > 0 {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(decode_row(row)?.as_bytes());
    }
    Ok(Some(TmuxText::from(bytes)))
}

fn unreadable_option(name: &str) -> Error {
    Error::UnreadableOptionValue {
        option: name.to_owned(),
    }
}

/// Read one option, decoded by its declared kind.
pub(crate) async fn get_typed(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
) -> Result<Option<OptionValue>, Error> {
    Ok(get(core, scope, name)
        .await?
        .map(|value| OptionValue::decode(name, value)))
}

/// List the option names present at one scope.
///
/// Array options repeat once per index, so a name may carry an `[n]` suffix
/// exactly as tmux writes it.
pub(crate) async fn names(core: &Core, scope: Scope<'_>) -> Result<Vec<String>, Error> {
    let result = core
        .execute(scope.apply(Command::new("show-options")))
        .await?;
    if !result.success() {
        return Err(Error::from_refused_result("show-options", &result, None));
    }

    Ok(result
        .stdout_lossy()
        .lines()
        // Only the name is taken. The rest of the line is tmux's display form,
        // which this module deliberately never re-parses.
        .filter_map(|line| line.split_whitespace().next())
        .map(ToOwned::to_owned)
        .collect())
}

/// Set one option to an exact value.
pub(crate) async fn set(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
    value: impl Into<OsString>,
    append: bool,
) -> Result<(), Error> {
    let mut command = scope.apply(Command::new("set-option"));
    if append {
        command = command.arg("-a");
    }

    ensure_scope(core, scope, name).await?;

    run(
        core,
        "set-option",
        Some(name),
        command
            .arg("--")
            .arg(escape_format(name))
            .sensitive_arg(value.into()),
    )
    .await
}

/// Check a typed value against tmux's option table, then set it.
///
/// Checked before `set` runs `ensure_scope`, which may ask tmux for its
/// version, so a refused value costs no tmux command.
pub(crate) async fn set_typed(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
    value: OptionValue,
) -> Result<(), Error> {
    // A user option has no entry in the table, and neither has a name newer
    // than it; both go to tmux as written.
    if let Some(schema) = option_schema(name) {
        schema
            .check(&value)
            .map_err(|reason| Error::OptionValueRefused {
                option: schema.name(),
                reason,
            })?;
    }

    let text = TmuxText::from(value);
    set(
        core,
        scope,
        name,
        OsString::from_vec(text.as_bytes().to_vec()),
        false,
    )
    .await
}

/// Remove one option, restoring whatever it inherits.
pub(crate) async fn unset(core: &Core, scope: Scope<'_>, name: &str) -> Result<(), Error> {
    ensure_scope(core, scope, name).await?;

    run(
        core,
        "set-option",
        None,
        scope
            .apply(Command::new("set-option"))
            .arg("-u")
            .arg("--")
            .arg(escape_format(name)),
    )
    .await
}

/// Set one hook to a tmux command.
///
/// A hook is an array option, and tmux empties the whole array before storing
/// an unindexed write: setting `alert-bell` discards whatever `alert-bell[1]`
/// and up were running. Naming slot 0 explicitly takes the other branch of
/// `cmd_set_option_exec` and leaves its neighbours alone, which is what
/// setting one hook means. `set_hooks` already writes every slot by index for
/// the same reason.
///
/// A name that already claims index syntax is forwarded whole. Parsing it here
/// to check would have to decide what `alert-bell[x]` means, and tmux is the
/// one that gets to answer that.
pub(crate) async fn set_hook(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
    command_text: impl Into<OsString>,
) -> Result<(), Error> {
    ensure_scope(core, scope, name).await?;

    // Every valid hook name is `[a-z-]+`, so escaping is a no-op on one and
    // protection if tmux ever expands here as it does for an option name.
    let slot = if name.contains('[') {
        escape_format(name)
    } else {
        escape_format(format!("{name}[0]"))
    };

    run(
        core,
        "set-hook",
        None,
        scope
            .apply(Command::new("set-hook"))
            .arg("--")
            .arg(slot)
            .sensitive_arg(command_text.into()),
    )
    .await
}

/// Remove one hook.
pub(crate) async fn unset_hook(core: &Core, scope: Scope<'_>, name: &str) -> Result<(), Error> {
    ensure_scope(core, scope, name).await?;

    run(
        core,
        "set-hook",
        None,
        scope
            .apply(Command::new("set-hook"))
            .arg("-u")
            .arg("--")
            .arg(escape_format(name)),
    )
    .await
}

/// Refuse a write tmux would carry out somewhere other than the handle says.
///
/// tmux picks an option's table from its name, not from the flags the command
/// carried, so a mismatch is not refused: `mouse` sent with `-p` becomes the
/// session's `mouse`, tmux exits 0, and reading it back through the same
/// handle resolves the same way and agrees. Nothing downstream can tell.
async fn ensure_scope(core: &Core, scope: Scope<'_>, name: &str) -> Result<(), Error> {
    // A user option has no entry in tmux's table, and tmux honours the flags
    // literally for one. Nothing to check, and nothing to get wrong.
    if name.starts_with('@') {
        return Ok(());
    }

    // `option_schema` resolves the name the way tmux does: it drops an index,
    // maps the legacy spellings, and takes an unambiguous prefix.
    let Some(schema) = option_schema(name) else {
        // tmux will answer "unknown option" itself, and its message names what
        // it could not resolve better than a guess here would.
        return Ok(());
    };

    let requested = scope.option_scope();
    if !schema.accepts(requested) {
        return Err(Error::OptionScopeMismatch {
            option: schema.name().to_owned(),
            requested,
            declared: schema.scopes(),
        });
    }

    // The schema is built from one tmux. Where a scope arrived later than the
    // floor, the running server decides.
    if let Some(needs) = schema.required_version(requested) {
        let found = core.format_version().await?;
        if !found.has_behavior(&needs) {
            return Err(Error::UnsupportedCapability {
                capability: schema.name(),
                needs,
                found: found.clone(),
            });
        }
    }

    Ok(())
}

/// Run an option mutation, requiring tmux to accept it.
async fn run(
    core: &Core,
    command_name: &'static str,
    option_name: Option<&str>,
    command: Command,
) -> Result<(), Error> {
    let result = core.execute(command).await?;
    if result.success() {
        return Ok(());
    }

    Err(mutation_failure(command_name, option_name, &result))
}

fn mutation_failure(
    command_name: &'static str,
    option_name: Option<&str>,
    result: &crate::CommandResult,
) -> Error {
    let exit_code = result.exit_code();
    if result.command().sensitive_argument_count() == 0 {
        return Error::from_refused_result(command_name, result, None);
    }

    let failure = Error::refused(
        command_name,
        exit_code,
        result.stderr_lossy().into_owned(),
        None,
    );
    match (option_name, failure) {
        (Some(name), Error::OptionRejected { kind, .. }) => Error::OptionRejected {
            kind,
            detail: name.to_owned(),
        },
        (Some(name), Error::CommandFailed { .. }) => Error::OptionRejected {
            kind: crate::OptionErrorKind::BadValue,
            detail: name.to_owned(),
        },
        _ => Error::refused_withheld(command_name, exit_code),
    }
}

/// List the hook slots that are set at one scope, as `name[index]`.
///
/// `show-hooks` prints every hook tmux knows, most of them bare because they
/// hold nothing. A slot that holds something is the one carrying an index, so
/// that is the whole test: no value is read here, for the reason this module
/// gives above.
pub(crate) async fn hook_slots(core: &Core, scope: Scope<'_>) -> Result<Vec<String>, Error> {
    let result = core
        .execute(scope.apply(Command::new("show-hooks")))
        .await?;
    if !result.success() {
        return Err(Error::from_refused_result("show-hooks", &result, None));
    }

    Ok(result
        .stdout_lossy()
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|slot| slot.contains('['))
        .map(ToOwned::to_owned)
        .collect())
}

/// Read every hook that is set at one scope.
///
/// Names come from the listing and values from `show-options -v`, one slot at
/// a time, for the reason this module gives above: the listing renders a value
/// through `args_escape` and re-parsing that would be guesswork.
pub(crate) async fn hooks(
    core: &Core,
    scope: Scope<'_>,
) -> Result<BTreeMap<String, IndexedHooks>, Error> {
    let mut collected: BTreeMap<String, BTreeMap<u32, TmuxText>> = BTreeMap::new();
    for slot in hook_slots(core, scope).await? {
        let Some((name, index)) = split_slot(&slot) else {
            continue;
        };
        if let Some(value) = get(core, scope, &slot).await? {
            collected
                .entry(name.to_owned())
                .or_default()
                .insert(index, value);
        }
    }

    Ok(collected
        .into_iter()
        .map(|(name, entries)| (name, IndexedHooks::from(entries)))
        .collect())
}

/// Read every index one array option holds.
///
/// Values come back one slot at a time rather than from the listing, for the
/// reason this module gives above: the listing renders a value through
/// `args_escape`, and re-parsing that would be guesswork.
pub(crate) async fn indexed(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
) -> Result<BTreeMap<u32, TmuxText>, Error> {
    let mut entries = BTreeMap::new();
    for slot in slots_of(core, scope, name).await? {
        let Some((_, index)) = split_slot(&slot) else {
            continue;
        };
        if let Some(value) = get(core, scope, &slot).await? {
            entries.insert(index, value);
        }
    }

    Ok(entries)
}

/// List the slots one hook name holds, as `name[index]`.
///
/// Asked for by name rather than taken from the full listing, because tmux
/// answers the two differently: it will not enumerate the hooks set on a
/// window or a pane, but it will list the slots of a hook it is asked about
/// by name at any scope.
async fn slots_of(core: &Core, scope: Scope<'_>, name: &str) -> Result<Vec<String>, Error> {
    let result = core
        .execute(
            scope
                .apply(Command::new("show-options"))
                .arg("--")
                .arg(escape_format(name)),
        )
        .await?;
    if !result.success() {
        return Err(Error::from_refused_result("show-options", &result, None));
    }

    Ok(result
        .stdout_lossy()
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|slot| split_slot(slot).is_some_and(|(slot_name, _)| slot_name == name))
        .map(ToOwned::to_owned)
        .collect())
}

/// Read one hook's commands, or `None` when it holds nothing.
pub(crate) async fn hook(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
) -> Result<Option<IndexedHooks>, Error> {
    let mut entries = BTreeMap::new();
    for slot in slots_of(core, scope, name).await? {
        let Some((_, index)) = split_slot(&slot) else {
            continue;
        };
        if let Some(value) = get(core, scope, &slot).await? {
            entries.insert(index, value);
        }
    }

    if entries.is_empty() {
        return Ok(None);
    }
    Ok(Some(IndexedHooks::from(entries)))
}

/// Read every option set at one scope, decoded by its declared kind.
///
/// One command per option, because a value is read through `show-options -v`
/// for the reason this module gives above. That is the price of getting the
/// stored bytes rather than tmux's display form, and it is why the listing of
/// names is offered separately: a caller who only wants to know what is set
/// does not pay it.
///
/// An array option keeps the indexed name tmux lists it under, so
/// `command-alias[0]` and `command-alias[1]` are separate entries. Its kind is
/// looked up from the name without the index.
pub(crate) async fn typed_all(
    core: &Core,
    scope: Scope<'_>,
) -> Result<BTreeMap<String, OptionValue>, Error> {
    let mut decoded = BTreeMap::new();
    for name in names(core, scope).await? {
        if let Some(value) = get(core, scope, &name).await? {
            let kind_name = split_slot(&name).map_or(name.as_str(), |(base, _)| base);
            decoded.insert(name.clone(), OptionValue::decode(kind_name, value));
        }
    }

    Ok(decoded)
}

/// Write a whole hook with an exact replay boundary.
///
/// The first mutation is sent alone. A later failure follows an accepted
/// effect; a first-command failure remains its leaf error.
pub(crate) async fn set_hooks(
    core: &Core,
    scope: Scope<'_>,
    name: &str,
    hooks: &IndexedHooks,
    replace: ReplaceMode,
) -> Result<(), Error> {
    ensure_scope(core, scope, name).await?;

    let mut commands = Vec::with_capacity(hooks.len() + 1);
    if replace == ReplaceMode::Replace {
        // Clearing first is what makes this a replacement rather than a
        // merge: an index the caller did not name would otherwise survive.
        commands.push(
            scope
                .apply(Command::new("set-hook"))
                .arg("-u")
                .arg("--")
                .arg(escape_format(name)),
        );
    }
    for (index, value) in hooks {
        commands.push(
            scope
                .apply(Command::new("set-hook"))
                .arg("--")
                .arg(escape_format(format!("{name}[{index}]")))
                // A hook command is bytes, as everything tmux stores is. The
                // single-hook path forwards them; going through a `String`
                // here would replace whatever is not UTF-8 before tmux ever
                // sees it.
                .sensitive_arg(OsString::from_vec(value.as_bytes().to_vec())),
        );
    }

    let mut commands = commands.into_iter();
    let Some(first) = commands.next() else {
        return Ok(());
    };
    let Some(second) = commands.next() else {
        return run(core, "set-hook", None, first).await;
    };

    // Send the clear and the replacement entries in the same request so an
    // interruption between calls cannot leave the hook empty.
    // The cost is attribution, so `Merge`, whose first command is an entry
    // rather than a clear, still sends it alone and can name it when tmux
    // refuses it.
    let mut chain = if replace == ReplaceMode::Replace {
        CommandChain::new(first).then(second)
    } else {
        run(core, "set-hook", None, first).await?;
        CommandChain::new(second)
    };
    for command in commands {
        chain = chain.then(command);
    }
    let result = core
        .execute_chain(chain)
        .await
        .map_err(|error| error.after_effect("set-hooks"))?;
    if result.success() {
        return Ok(());
    }

    Err(mutation_failure("set-hook", None, &result).after_effect("set-hooks"))
}
