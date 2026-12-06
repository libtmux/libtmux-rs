//! Portable plan representation of a detached session request.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::pane_program::PaneCommand;
use crate::{NewSession, PaneProgram, TmuxArg};

use crate::wire_arg::Argument;

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct Format {
    format: Argument,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
enum Name {
    Literal(Argument),
    Expression(Format),
}

impl Name {
    fn from_arg(arg: &TmuxArg) -> Result<Self, &'static str> {
        match arg.literal_value() {
            Some(text) => Ok(Self::Literal(Argument::from_os(text)?)),
            None => Ok(Self::Expression(Format {
                format: Argument::from_os(arg.as_os_str())?,
            })),
        }
    }

    fn into_arg(self) -> Result<TmuxArg, &'static str> {
        match self {
            Self::Literal(value) => Ok(TmuxArg::literal(value.into_os()?)),
            Self::Expression(expression) => Ok(TmuxArg::format(expression.format.into_os()?)),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct SessionRequest {
    name: Name,
    start_directory: Option<Name>,
    window_name: Option<Name>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<PaneCommand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    environment: Vec<(Argument, Argument)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<(u32, u32)>,
}

impl Serialize for NewSession {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn encode(request: &NewSession) -> Result<SessionRequest, &'static str> {
            Ok(SessionRequest {
                name: Name::from_arg(&request.name)?,
                start_directory: request
                    .start_directory
                    .as_ref()
                    .map(Name::from_arg)
                    .transpose()?,
                window_name: request
                    .window_name
                    .as_ref()
                    .map(Name::from_arg)
                    .transpose()?,
                command: request.command.clone(),
                environment: request
                    .environment
                    .iter()
                    .map(|(key, value)| Ok((Argument::from_os(key)?, Argument::from_os(value)?)))
                    .collect::<Result<_, &'static str>>()?,
                size: request.width.zip(request.height),
            })
        }
        encode(self)
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for NewSession {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        fn decode(request: SessionRequest) -> Result<NewSession, &'static str> {
            let (width, height) = request.size.unzip();
            Ok(NewSession {
                name: request.name.into_arg()?,
                start_directory: request.start_directory.map(Name::into_arg).transpose()?,
                window_name: request.window_name.map(Name::into_arg).transpose()?,
                command: request.command,
                environment: request
                    .environment
                    .into_iter()
                    .map(|(key, value)| Ok((key.into_os()?, value.into_os()?)))
                    .collect::<Result<_, &'static str>>()?,
                width,
                height,
            })
        }
        decode(SessionRequest::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for NewSession {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "NewSession".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        SessionRequest::json_schema(generator)
    }
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct ProgramRequest {
    executable: Argument,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    args: Vec<Argument>,
}

/// Shell commands retain the string or byte-array form of earlier plans.
#[derive(Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
enum CommandRequest {
    Shell(Argument),
    Program(ProgramRequest),
}

impl Serialize for PaneCommand {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn encode(command: &PaneCommand) -> Result<CommandRequest, &'static str> {
            Ok(match command {
                PaneCommand::Shell(shell) => CommandRequest::Shell(Argument::from_os(shell)?),
                PaneCommand::Program(program) => CommandRequest::Program(ProgramRequest {
                    executable: Argument::from_os(&program.executable)?,
                    args: program
                        .arguments
                        .iter()
                        .map(|value| Argument::from_os(value))
                        .collect::<Result<_, _>>()?,
                }),
            })
        }
        encode(self)
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PaneCommand {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        match CommandRequest::deserialize(deserializer)? {
            CommandRequest::Shell(command) => {
                Ok(Self::Shell(command.into_os().map_err(D::Error::custom)?))
            }
            CommandRequest::Program(program) => {
                let executable = program.executable.into_os().map_err(D::Error::custom)?;
                let mut request = PaneProgram::new(executable).map_err(D::Error::custom)?;
                request.arguments = program
                    .args
                    .into_iter()
                    .map(Argument::into_os)
                    .collect::<Result<_, _>>()
                    .map_err(D::Error::custom)?;
                Ok(Self::Program(request))
            }
        }
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for PaneCommand {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PaneCommand".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        CommandRequest::json_schema(generator)
    }
}

#[cfg(all(test, feature = "plan", unix))]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;

    use serde_json::json;

    use crate::PaneProgram;
    use crate::plan::{NewSession, NewWindow, Plan, SplitWindow};

    #[test]
    fn plans_store_literal_argv_and_read_legacy_shell_commands()
    -> Result<(), Box<dyn std::error::Error>> {
        let program = PaneProgram::new("printf")?
            .args(["", "two words", "#{pane_id}"])
            .arg(OsString::from_vec(vec![255]));
        let mut plan = Plan::new();
        let session = plan.add(NewSession::new("work").program(program.clone()));
        let window = plan.add(NewWindow::new(session).program(program.clone()));
        plan.add(SplitWindow::new(window).program(program));
        let mut wire = serde_json::to_value(&plan)?;
        let expected =
            json!({"executable": "printf", "args": ["", "two words", "#{pane_id}", [255]]});
        for (i, operation) in ["NewSession", "NewWindow", "SplitWindow"]
            .iter()
            .enumerate()
        {
            assert_eq!(wire[i][operation]["command"], expected);
        }
        let restored: Plan = serde_json::from_value(wire.clone())?;
        assert_eq!(serde_json::to_value(restored)?, wire);

        wire[0]["NewSession"]["command"] = json!("printf '%s' \"$HOME\"");
        wire[1]["NewWindow"]["command"] = json!([255, 35]);
        wire[2]["SplitWindow"]["command"] = json!(null);
        let legacy: Plan = serde_json::from_value(wire.clone())?;
        assert_eq!(serde_json::to_value(legacy)?, wire);

        wire[0]["NewSession"]["command"] = json!({"executable": "-l"});
        assert!(serde_json::from_value::<Plan>(wire).is_err());
        Ok(())
    }
}
