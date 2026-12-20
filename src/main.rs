#![forbid(unsafe_code)]

mod diagnostics;

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Seek};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};

use amplify::{Display, Error, From};
use clap::{Args, ColorChoice, Parser, Subcommand};
use qlex::{
    Config, ConfigError, DecodeStreamError, Decoder, LexFailure, Lexer, MAX_STRING_RULES,
    MAX_TOKEN_LEN, PostFailure, PostProcessor, StreamFormat, TokenBuf,
};

/// Convert between UTF-8 source files and binary .qlex or .plex files.
///
/// Existing regular output files are replaced only after a successful
/// conversion.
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
        /// Apply configured bracket and indentation rules and write .plex.
        #[arg(short, long)]
        post_process: bool,
        /// Stop after this many lexical errors (at least 1). Post-processing
        /// stops at the first error.
        #[arg(long, default_value = "20", value_name = "N")]
        max_errors: NonZeroU32,
    },
    /// Reconstruct source from a .qlex or .plex file using the configured
    /// whitespace rules.
    Decode {
        #[command(flatten)]
        files: Files,
    },
}

#[derive(Args)]
struct Files {
    /// TOML language configuration.
    #[arg(short, long, value_name = "CONFIG.toml")]
    config: PathBuf,
    /// File to convert.
    input: PathBuf,
    /// File to write. `lex` defaults to INPUT with .qlex appended (.plex with
    /// -p). `decode` defaults to INPUT without that extension and then
    /// refuses to replace an existing file.
    output: Option<PathBuf>,
}

#[derive(Debug, Display, Error, From)]
#[display(doc_comments)]
enum CliError {
    /// expected a .qlex or .plex file, got {0:?}
    InputExtension(PathBuf),
    /// expected a .{0} file, got {1:?}
    OutputExtension(StreamFormat, PathBuf),
    /// cannot overwrite the input or configuration file {0:?}
    OutputConflict(PathBuf),
    /// {0:?} already exists, name the output file to replace it
    OutputExists(PathBuf),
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
    /// post-processing failed
    PostReported,
    #[display(inner)]
    Stream(String),
}

fn path_format(path: &Path) -> Option<StreamFormat> {
    match path.extension()?.to_str()? {
        "qlex" => Some(StreamFormat::Qlex),
        "plex" => Some(StreamFormat::Plex),
        _ => None,
    }
}

fn remove_temp(temp: &Path) {
    if let Err(err) = fs::remove_file(temp) {
        diagnostics::message("qlex", format_args!("could not remove {temp:?} ({err})"));
    }
}

// Keep the same private file handle for both passes, even if the path changes.
fn stage_qlex(
    output: &Path,
    convert: impl FnOnce(File, &Path) -> Result<u64, CliError>,
) -> Result<u64, CliError> {
    let path = output.with_added_extension(format!("{}.qlex.tmp", process::id()));
    let mut options = File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(&path)
        .map_err(|e| CliError::File("create", path.clone(), e))?;
    let result = convert(file, &path);
    remove_temp(&path);
    result
}

impl Files {
    fn load_config(&self) -> Result<Config, CliError> {
        let text = fs::read_to_string(&self.config)
            .map_err(|e| CliError::File("read", self.config.clone(), e))?;
        let config: Config =
            toml::from_str(&text).map_err(|e| CliError::Toml(self.config.clone(), Box::new(e)))?;
        // Identify both conflicting names before the engine takes ownership of
        // the rules.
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
        // A rename would replace a symlink or device itself. Only replace
        // ordinary files.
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
        output: &Path,
        stream: impl FnOnce(File, File, &mut TokenBuf) -> Result<u64, CliError>,
    ) -> Result<(), CliError> {
        let input =
            File::open(&self.input).map_err(|e| CliError::File("open", self.input.clone(), e))?;

        // Publish only a complete, flushed stream. Keep any previous output on
        // failure.
        let temp = output.with_added_extension(format!("{}.tmp", process::id()));
        let file = self.create_temp(output, &temp)?;
        let mut buf: Box<TokenBuf> = vec![0; MAX_TOKEN_LEN]
            .into_boxed_slice()
            .try_into()
            .expect("allocated exactly MAX_TOKEN_LEN bytes");
        let result = stream(input, file, &mut buf).and_then(|_| {
            fs::rename(&temp, output).map_err(|e| CliError::File("write", output.to_owned(), e))
        });
        if result.is_err() {
            remove_temp(&temp);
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
            post_process,
            max_errors,
        } => {
            let format = if post_process {
                StreamFormat::Plex
            } else {
                StreamFormat::Qlex
            };
            let output = match &files.output {
                Some(output) if path_format(output) != Some(format) => {
                    return Err(CliError::OutputExtension(format, output.clone()));
                }
                Some(output) => output.clone(),
                None => files.input.with_added_extension(format.to_string()),
            };
            let lexer = Lexer::new(files.load_config()?)?;
            files.convert(&output, |input, dest, buf| {
                let input = BufReader::new(input);
                if !post_process {
                    let report = diagnostics::reporter(&files.input, lexer.config());
                    return lexer
                        .lex_file(input, &dest, buf, max_errors, report)
                        .map_err(Into::into);
                }
                stage_qlex(&output, |mut stage, path| {
                    let report = diagnostics::reporter(&files.input, lexer.config());
                    lexer.lex_file(input, &stage, buf, max_errors, report)?;
                    stage
                        .rewind()
                        .map_err(|e| CliError::File("rewind", path.to_owned(), e))?;
                    let post = PostProcessor::<{ u16::MAX }>::with_max_depth(lexer.into_config())?;
                    post.process_file(&stage, &dest, buf)
                        .map_err(|err| match err {
                            PostFailure::Diagnostic(diagnostic) => {
                                diagnostics::post(&files.input, post.config(), diagnostic);
                                CliError::PostReported
                            }
                            other => CliError::Stream(other.to_string()),
                        })
                })
            })
        }
        Command::Decode { files } => {
            let format = path_format(&files.input)
                .ok_or_else(|| CliError::InputExtension(files.input.clone()))?;
            let output = match &files.output {
                Some(output) => output.clone(),
                None => {
                    // The default is the path of the original source. Don't
                    // replace it with normalized text unless asked to.
                    let output = files.input.with_extension("");
                    if output.exists() {
                        return Err(CliError::OutputExists(output));
                    }
                    output
                }
            };
            let decoder = Decoder::new(files.load_config()?)?;
            files.convert(&output, |input, output, buf| {
                let failed = |err: DecodeStreamError| {
                    CliError::Stream(err.display_with(decoder.config()).to_string())
                };
                // Check the extension before decoding anything.
                format.expect_magic(&input).map_err(failed)?;
                let (input, output) = (BufReader::new(input), BufWriter::new(output));
                decoder
                    .decode_format_std(format, input, output, buf)
                    .map_err(failed)
            })
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliError::PostReported) => ExitCode::FAILURE,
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
