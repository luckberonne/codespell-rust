//! Options from `setup.cfg`, `.codespellrc`, `--config` and `[tool.codespell]` of TOML files.

use crate::args::{self, Stop};
use crate::ini::{Ini, IniError};
use crate::options::Options;
use crate::{Fatal, text};

pub enum Error {
    Stop(Stop),
    /// `ERROR: ill-formed config file: ...`
    Config(String),
    /// A file named on the command line that is not there.
    Missing(String),
}

impl From<Stop> for Error {
    fn from(stop: Stop) -> Self {
        Self::Stop(stop)
    }
}

impl From<IniError> for Error {
    fn from(error: IniError) -> Self {
        match error {
            IniError::Format(message) => Self::Config(message),
            IniError::Fatal(fatal) => Self::Stop(Stop::Fatal(fatal)),
        }
    }
}

fn is_file(path: &str) -> bool {
    std::fs::metadata(text::to_os(path)).is_ok_and(|m| m.is_file())
}

fn fatal(message: String) -> Error {
    Error::Stop(Stop::Fatal(Fatal(message)))
}

/// The name Python gives the type of a TOML value.
fn type_name(value: &toml::Value) -> &'static str {
    match value {
        toml::Value::String(_) => "str",
        toml::Value::Integer(_) => "int",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "bool",
        toml::Value::Array(_) => "list",
        toml::Value::Table(_) => "dict",
        toml::Value::Datetime(when) => match (when.date, when.time) {
            (Some(_), Some(_)) => "datetime.datetime",
            (Some(_), None) => "datetime.date",
            _ => "datetime.time",
        },
    }
}

/// `repr(float)`: an exponent below 1e-4 and from 1e16 up.
fn python_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    let scientific = format!("{f:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if f == 0.0 || (-4..16).contains(&exponent) {
        let plain = f.to_string();
        if plain.contains('.') {
            plain
        } else {
            format!("{plain}.0")
        }
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{mantissa}e{sign}{:02}", exponent.unsigned_abs())
    }
}

/// `str(value)` of a TOML value, as `read_dict` stores it.
fn python_str(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => s.clone(),
        toml::Value::Datetime(when) => when.to_string().replacen('T', " ", 1),
        other => python_repr(other),
    }
}

/// `repr(value)`, which is how a value shows inside a list or a table.
fn python_repr(value: &toml::Value) -> String {
    match value {
        toml::Value::String(s) => text::repr(s),
        toml::Value::Boolean(b) => if *b { "True" } else { "False" }.to_string(),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(f) => python_float(*f),
        toml::Value::Array(items) => {
            let items: Vec<String> = items.iter().map(python_repr).collect();
            format!("[{}]", items.join(", "))
        }
        toml::Value::Table(table) => {
            let entries: Vec<String> = table
                .iter()
                .map(|(key, value)| format!("{}: {}", text::repr(key), python_repr(value)))
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
        // A date inside a list or a table: Python writes its constructor, which this does not.
        toml::Value::Datetime(when) => when.to_string(),
    }
}

fn read_toml(path: &str, config: &mut Ini, used: &mut Vec<String>) -> Result<(), Error> {
    let bytes =
        std::fs::read(text::to_os(path)).map_err(|e| fatal(crate::os_error_line(&e, path)))?;
    let content = String::from_utf8(bytes)
        .map_err(|e| fatal(crate::unicode_error(e.as_bytes(), e.utf8_error())))?;
    // `tomllib` has no allowance for a byte order mark, which the crate skips.
    if content.starts_with('\u{feff}') {
        return Err(fatal(
            "tomllib.TOMLDecodeError: Invalid statement (at line 1, column 1)".into(),
        ));
    }
    let table: toml::Table = content
        .parse()
        .map_err(|e: toml::de::Error| fatal(format!("tomllib.TOMLDecodeError: {}", e.message())))?;
    let Some(tool) = table.get("tool") else {
        return Ok(());
    };
    let Some(tool) = tool.as_table() else {
        return Err(fatal(format!(
            "AttributeError: '{}' object has no attribute 'get'",
            type_name(tool)
        )));
    };
    let Some(data) = tool.get("codespell") else {
        return Ok(());
    };
    let Some(data) = data.as_table() else {
        return Err(Error::Config(format!(
            "{path}: [tool.codespell] must be a table"
        )));
    };
    let mut entries = Vec::new();
    for (key, value) in data {
        let value = match value {
            toml::Value::Boolean(false) => continue,
            toml::Value::Boolean(true) => String::new(),
            toml::Value::Array(items) => {
                let mut strings = Vec::new();
                for (number, item) in items.iter().enumerate() {
                    let Some(item) = item.as_str() else {
                        return Err(fatal(format!(
                            "TypeError: sequence item {number}: expected str instance, {} found",
                            type_name(item)
                        )));
                    };
                    strings.push(item);
                }
                strings.join(",")
            }
            other => python_str(other),
        };
        entries.push((key.clone(), value));
    }
    config.read_dict("codespell", entries)?;
    if !used.iter().any(|u| u == path) {
        used.push(path.to_string());
    }
    Ok(())
}

/// Reads the command line, then the config files, then the command line again over them.
/// Returns the options and the config files used.
pub fn load(arguments: &[String], colors: bool) -> Result<(Options, Vec<String>), Error> {
    let mut options = Options::new(colors);
    args::parse(arguments, &mut options)?;

    let mut ini_files = vec!["setup.cfg".to_string(), ".codespellrc".to_string()];
    if let Some(path) = options.config.clone().filter(|p| !p.is_empty()) {
        if !is_file(&path) {
            return Err(Error::Missing(format!(
                "ERROR: cannot find config file: {path}"
            )));
        }
        ini_files.push(path);
    }
    let mut config = Ini::default();
    let mut toml_files = Vec::new();
    let mut used = Vec::new();
    if is_file("pyproject.toml") {
        toml_files.push("pyproject.toml".to_string());
    }
    if let Some(path) = options.toml.clone().filter(|p| !p.is_empty()) {
        if !is_file(&path) {
            return Err(Error::Missing(format!(
                "ERROR: cannot find toml file: {path}"
            )));
        }
        toml_files.push(path);
    }
    for path in &toml_files {
        read_toml(path, &mut config, &mut used)?;
    }
    let mut used_ini = Vec::new();
    for path in ini_files {
        let mut one = Ini::default();
        one.read(&path)?;
        if one.has_section("codespell") {
            used_ini.push(path);
        }
    }
    for path in &used_ini {
        config.read(path)?;
    }
    used.extend(used_ini);
    if config.has_section("codespell") {
        let mut from_files = Vec::new();
        for (key, value) in config.items("codespell") {
            from_files.push(format!("--{key}"));
            if !value.is_empty() {
                from_files.push(value);
            }
        }
        options = Options::new(colors);
        args::parse(&from_files, &mut options)?;
        args::parse(arguments, &mut options)?;
    }
    if options.files.is_empty() {
        options.files.push(".".into());
    }
    Ok((options, used))
}
