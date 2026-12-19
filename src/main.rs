#![forbid(unsafe_code)]

mod diagnostics;

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};

use amplify::{Display, Error, From};
use clap::{Args, ColorChoice, Parser, Subcommand};
use qlex::{
    Config, ConfigError, Decoder, LexFailure, Lexer, MAX_STRING_RULES, MAX_TOKEN_LEN, TokenBuf,
};

/// Convert between UTF-8 source files and binary .qlex token streams.
///
/// Existing regular output files are replaced only after a successful conversion.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// When to color diagnostics on stderr.
    #[arg(long, global = true, value_enum, default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Tokenize a source file.
    Lex {
        #[command(flatten)]
        files: Files,
        /// Write tokens here (defaults to appending .qlex to the input name).
        #[arg(short, long, value_name = "FILE.qlex")]
        output: Option<PathBuf>,
        /// Stop after reporting this many source errors (at least 1).
        #[arg(long, default_value = "20", value_name = "N")]
        max_errors: NonZeroU32,
    },
    /// Reconstruct source from a .qlex file using the configured whitespace rules.
    Decode {
        #[command(flatten)]
        files: Files,
        /// Write reconstructed source here.
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
    },
}

#[derive(Args)]
struct Files {
    /// TOML language configuration.
    #[arg(short, long, value_name = "CONFIG.toml")]
    config: PathBuf,
    /// File to convert.
    input: PathBuf,
}

#[derive(Debug, Display, Error, From)]
#[display(doc_comments)]
enum CliError {
    /// expected a .qlex file, got {0:?}
    Extension(PathBuf),
    /// cannot overwrite the input or configuration file {0:?}
    OutputConflict(PathBuf),
    /// cannot replace {0:?}, expected a writable regular file
    InvalidOutput(PathBuf),
    /// cannot {0} {1:?} ({2})
    File(&'static str, PathBuf, io::Error),
    /// invalid TOML configuration in {0:?} ({1})
    Toml(PathBuf, Box<toml::de::Error>),
    /// invalid language configuration ({0})
    #[from]
    Config(ConfigError),
    /// string rules `{0}` and `{1}` must have different IDs
    DuplicateStringId(String, String),
    #[display(inner)]
    #[from]
    Lex(LexFailure),
    #[display(inner)]
    Decode(String),
}

fn require_qlex(path: &Path) -> Result<(), CliError> {
    if path.extension().is_some_and(|ext| ext == "qlex") {
        Ok(())
    } else {
        Err(CliError::Extension(path.to_owned()))
    }
}

impl Files {
    fn load_config(&self) -> Result<Config, CliError> {
        let text = fs::read_to_string(&self.config)
            .map_err(|e| CliError::File("read", self.config.clone(), e))?;
        let config: Config =
            toml::from_str(&text).map_err(|e| CliError::Toml(self.config.clone(), Box::new(e)))?;
        // Identify both conflicting names before the engine takes ownership of the rules.
        let mut names = [None; MAX_STRING_RULES];
        for (name, rule) in &config.strings {
            if let Some(other) = names[usize::from(rule.id.to_u8())].replace(name.as_str()) {
                return Err(CliError::DuplicateStringId(other.to_owned(), name.to_string()));
            }
        }
        Ok(config)
    }

    fn create_temp(&self, output: &Path, temp: &Path) -> Result<File, CliError> {
        let mut options = File::options();
        options.write(true).create_new(true);
        // A rename would replace a symlink or device itself. Only replace ordinary files.
        match output.symlink_metadata() {
            Ok(meta) => {
                if !meta.is_file() || meta.permissions().readonly() {
                    return Err(CliError::InvalidOutput(output.to_owned()));
                }
                let resolve = |path: &Path| {
                    path.canonicalize()
                        .map_err(|e| CliError::File("resolve", path.to_owned(), e))
                };
                let dest = resolve(output)?;
                if dest == resolve(&self.input)? || dest == resolve(&self.config)? {
                    return Err(CliError::OutputConflict(output.to_owned()));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
                    // Do not make a private destination more widely readable.
                    options.mode(meta.permissions().mode() & 0o666);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(CliError::File("inspect", output.to_owned(), e)),
        }
        options
            .open(temp)
            .map_err(|e| CliError::File("create output for", output.to_owned(), e))
    }

    fn convert(
        &self,
        output: PathBuf,
        stream: impl FnOnce(BufReader<File>, BufWriter<File>, &mut TokenBuf) -> Result<u64, CliError>,
    ) -> Result<(), CliError> {
        let input =
            File::open(&self.input).map_err(|e| CliError::File("open", self.input.clone(), e))?;

        // Publish only a complete, flushed stream. Keep any previous output on failure.
        let temp = output.with_added_extension(format!("{}.tmp", process::id()));
        let file = self.create_temp(&output, &temp)?;
        let mut buf: Box<TokenBuf> = vec![0; MAX_TOKEN_LEN]
            .into_boxed_slice()
            .try_into()
            .expect("allocated exactly MAX_TOKEN_LEN bytes");
        let result = stream(BufReader::new(input), BufWriter::new(file), &mut buf).and_then(|_| {
            fs::rename(&temp, &output).map_err(|e| CliError::File("write", output, e))
        });
        if result.is_err()
            && let Err(err) = fs::remove_file(&temp)
        {
            diagnostics::message("qlex", format_args!("could not remove {temp:?} ({err})"));
        }
        result
    }
}

fn run(cli: Cli) -> Result<(), CliError> {
    match cli.color {
        ColorChoice::Auto => anstream::ColorChoice::Auto,
        ColorChoice::Always => anstream::ColorChoice::Always,
        ColorChoice::Never => anstream::ColorChoice::Never,
    }
    .write_global();
    match cli.command {
        Command::Lex {
            files,
            output,
            max_errors,
        } => {
            let output = output.unwrap_or_else(|| files.input.with_added_extension("qlex"));
            require_qlex(&output)?;
            let lexer = Lexer::new(files.load_config()?)?;
            files.convert(output, |input, output, buf| {
                let report = diagnostics::reporter(&files.input, lexer.config());
                lexer
                    .lex_std(input, output, buf, max_errors, report)
                    .map_err(Into::into)
            })
        }
        Command::Decode { files, output } => {
            require_qlex(&files.input)?;
            let decoder = Decoder::new(files.load_config()?)?;
            files.convert(output, |input, output, buf| {
                decoder
                    .decode_std(input, output, buf)
                    .map_err(|err| CliError::Decode(err.display_with(decoder.config()).to_string()))
            })
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::Lex(LexFailure::Reported {
            count,
            limit_reached,
        })) => {
            let plural = if count == 1 { "" } else { "s" };
            if limit_reached {
                diagnostics::message(
                    "qlex",
                    format_args!("aborting after {count} error{plural} (error limit reached)"),
                );
            } else {
                diagnostics::message(
                    "qlex",
                    format_args!("scan complete, {count} error{plural} found"),
                );
            }
            ExitCode::FAILURE
        }
        Err(err) => {
            diagnostics::message("qlex", err);
            ExitCode::FAILURE
        }
    }
}
